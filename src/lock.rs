//! Locking files so only Projord can read them, and locking small things on this computer.
//!
//! Sealed to Projord (`seal`, `Sealer`): an ephemeral X25519 key meets Projord's public key
//! (built in below, with an id so it can be replaced), HKDF-SHA256 turns the shared secret into an
//! AES-256-GCM key, and the content is encrypted in 64 KiB chunks, so a clip of any size streams
//! through without being held in memory. Nothing on this computer can open the result: the private
//! half is a secret of Projord's services only (cloud/shared/lock.js opens it there).
//!
//! Locked with a local key (`Sealer::local`, `Opener::local`): the same chunks, under a 32-byte key
//! the caller keeps, such as a key held only in memory while a clip is recorded.
//!
//! The format (version 1):
//!
//! ```text
//! "PLK1" | kind (1 = Projord's key, 2 = a local key) | id length | id | 32 bytes | chunk size (u32 BE)
//! ```
//!
//! The 32 bytes are the ephemeral public key (kind 1) or a random salt (kind 2). The AES key is
//! HKDF(salt = those 32 bytes, plus Projord's public key for kind 1; info = "panoram-lock-v1" and the
//! whole header). Each chunk is up to `CHUNK` bytes of ciphertext and its 16-byte tag, with the
//! nonce `0 x 7 | chunk number (u32 BE) | 1 on the last chunk, else 0`. The last chunk is always
//! shorter than a full one (empty if need be), so a file cut short, chunks swapped, dropped or
//! changed, or a changed header, fails to open.
//!
//! A file locked with a local key may hold several such streams one after another
//! ([`Sealer::restart`]): a clip being recorded ends one at each checkpoint, so the file cut at
//! the last checkpoint still opens whole. Files sealed for Projord are always one stream.

use anyhow::{anyhow, bail, Result};
use base64::Engine as _;
use ring::aead::{Aad, LessSafeKey, Nonce, UnboundKey, AES_256_GCM};
use ring::agreement::{agree_ephemeral, EphemeralPrivateKey, UnparsedPublicKey, X25519};
use ring::hkdf::{Salt, HKDF_SHA256};
use ring::rand::{SecureRandom, SystemRandom};
use std::io::{self, Read, Write};

/// The id of Projord's current public key, written into every sealed file. Raise it with a new key:
/// the services keep the old private key while copies that use it are still around.
///
/// A debug build made by the local test (scripts/local-test.ps1) with `PANORAM_LOCAL_LOCK_KEY` set
/// seals to that test key instead, under the id "t1"; a release build never does.
pub const KEY_ID: &str = match LOCAL_TEST_KEY {
    Some(_) => "t1",
    None => "p1",
};

/// Projord's public keys by id (X25519, base64). The private halves are secrets of the tester and
/// agreement services (`LOCK_KEY_<ID>`), never in this repository. Made with
/// cloud/shared/make-lock-key.mjs.
const KEYS: &[(&str, &str)] = &[("p1", "FAcp1mgwxPNgGTgWqjKDgiIpxtxBWU1feRpN++VseVk=")];

const LOCAL_TEST_KEY: Option<&str> = if cfg!(debug_assertions) { option_env!("PANORAM_LOCAL_LOCK_KEY") } else { None };

const MAGIC: &[u8; 4] = b"PLK1";
const KIND_PROJORD: u8 = 1;
const KIND_LOCAL: u8 = 2;
/// Plaintext bytes per chunk.
pub const CHUNK: usize = 64 * 1024;
const TAG: usize = 16;
const INFO: &[u8] = b"panoram-lock-v1";

fn rng() -> &'static SystemRandom {
    static RNG: std::sync::OnceLock<SystemRandom> = std::sync::OnceLock::new();
    RNG.get_or_init(SystemRandom::new)
}

/// 32 random bytes: a new local key.
pub fn new_key() -> Result<[u8; 32]> {
    let mut k = [0u8; 32];
    rng().fill(&mut k).map_err(|_| anyhow!("no randomness"))?;
    Ok(k)
}

/// Projord's public key with this id.
pub fn public_key(id: &str) -> Result<[u8; 32]> {
    let b64 = match (id, LOCAL_TEST_KEY) {
        ("t1", Some(k)) => k,
        _ => KEYS.iter().find(|(k, _)| *k == id).map(|(_, v)| *v).ok_or_else(|| anyhow!("no lock key {id}"))?,
    };
    if b64.is_empty() {
        bail!("Projord's lock key {id} isn't set in this build");
    }
    let raw = base64::engine::general_purpose::STANDARD.decode(b64)?;
    raw.try_into().map_err(|_| anyhow!("lock key {id} isn't 32 bytes"))
}

/// Whether sealing to Projord works in this build (its public key is set).
pub fn ready() -> bool {
    public_key(KEY_ID).is_ok()
}

/// Whether these first bytes start a locked file (either kind).
pub fn is_locked(first: &[u8]) -> bool {
    first.starts_with(MAGIC)
}

/// Whether the file at `path` is sealed to Projord (kind 1): nothing here can read it any more.
pub fn sealed_for_projord(path: &std::path::Path) -> bool {
    let mut head = [0u8; 5];
    std::fs::File::open(path).and_then(|mut f| f.read_exact(&mut head)).is_ok() && head[..4] == MAGIC[..] && head[4] == KIND_PROJORD
}

fn header(kind: u8, id: &str, bytes32: &[u8; 32]) -> Result<Vec<u8>> {
    if id.len() > 32 || !id.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit()) {
        bail!("bad lock key id");
    }
    let mut h = MAGIC.to_vec();
    h.push(kind);
    h.push(id.len() as u8);
    h.extend_from_slice(id.as_bytes());
    h.extend_from_slice(bytes32);
    h.extend_from_slice(&(CHUNK as u32).to_be_bytes());
    Ok(h)
}

fn derive(ikm: &[u8], salt: &[u8], header: &[u8]) -> Result<LessSafeKey> {
    let prk = Salt::new(HKDF_SHA256, salt).extract(ikm);
    let info = [INFO, header];
    let okm = prk.expand(&info, &AES_256_GCM).map_err(|_| anyhow!("key derivation failed"))?;
    Ok(LessSafeKey::new(UnboundKey::from(okm)))
}

fn nonce(counter: u32, last: bool) -> Nonce {
    let mut n = [0u8; 12];
    n[7..11].copy_from_slice(&counter.to_be_bytes());
    n[11] = last as u8;
    Nonce::assume_unique_for_key(n)
}

// ---------------------------------------------------------------------------------------------
// Sealing

/// Writes a locked stream to `out` as it's written to. Call [`Sealer::finish`] at the end: without
/// it the last chunk is missing and the file doesn't open.
pub struct Sealer<W: Write> {
    out: W,
    key: LessSafeKey,
    buf: Vec<u8>,
    counter: u32,
    written: u64,
    /// The local key, for starting another stream after this one ([`Sealer::restart`]).
    local: Option<[u8; 32]>,
}

impl<W: Write> Sealer<W> {
    /// Sealed to Projord's public key `key_id` (normally [`KEY_ID`]).
    #[allow(dead_code)] // the shared API: the agreement recording uses it
    pub fn new(key_id: &str, out: W) -> Result<Sealer<W>> {
        Sealer::to(key_id, &public_key(key_id)?, out)
    }

    /// Sealed to this public key, written under `key_id` (tests and the local test copy).
    pub fn to(key_id: &str, recipient: &[u8; 32], out: W) -> Result<Sealer<W>> {
        let eph = EphemeralPrivateKey::generate(&X25519, rng()).map_err(|_| anyhow!("no randomness"))?;
        let eph_pub: [u8; 32] = eph.compute_public_key().map_err(|_| anyhow!("key"))?.as_ref().try_into()?;
        let h = header(KIND_PROJORD, key_id, &eph_pub)?;
        let mut salt = eph_pub.to_vec();
        salt.extend_from_slice(recipient);
        let key = agree_ephemeral(eph, &UnparsedPublicKey::new(&X25519, recipient), |shared| derive(shared, &salt, &h))
            .map_err(|_| anyhow!("bad lock key"))??;
        Sealer::start(out, key, h)
    }

    /// Locked with a key kept by the caller.
    pub fn local(key: &[u8; 32], out: W) -> Result<Sealer<W>> {
        let salt = new_key()?;
        let h = header(KIND_LOCAL, "", &salt)?;
        let k = derive(key, &salt, &h)?;
        let mut s = Sealer::start(out, k, h)?;
        s.local = Some(*key);
        Ok(s)
    }

    fn start(mut out: W, key: LessSafeKey, h: Vec<u8>) -> Result<Sealer<W>> {
        out.write_all(&h)?;
        Ok(Sealer { out, key, buf: Vec::with_capacity(CHUNK + TAG), counter: 0, written: h.len() as u64, local: None })
    }

    /// Ends the stream so far, as [`Sealer::finish`] does, and starts a new one after it in the
    /// same output, under the same local key with a new salt. Returns where the new one starts:
    /// the output cut there is whole streams that open (with [`open_file`]). Local keys only: a
    /// clip being recorded marks its last whole point this way, so a sudden end loses only what
    /// came after it.
    pub fn restart(&mut self) -> Result<u64> {
        let key = self.local.ok_or_else(|| anyhow!("only a stream locked with a local key starts again"))?;
        if self.buf.len() == CHUNK {
            self.emit(false)?;
        }
        self.emit(true)?;
        let at = self.written;
        let salt = new_key()?;
        let h = header(KIND_LOCAL, "", &salt)?;
        self.key = derive(&key, &salt, &h)?;
        self.out.write_all(&h)?;
        self.written += h.len() as u64;
        self.counter = 0;
        Ok(at)
    }

    pub fn get_ref(&self) -> &W {
        &self.out
    }

    fn emit(&mut self, last: bool) -> io::Result<()> {
        let n = nonce(self.counter, last);
        self.key.seal_in_place_append_tag(n, Aad::empty(), &mut self.buf).map_err(|_| io::Error::other("encrypting failed"))?;
        self.out.write_all(&self.buf)?;
        self.written += self.buf.len() as u64;
        self.buf.clear();
        self.counter = self.counter.checked_add(1).ok_or_else(|| io::Error::other("too long to lock"))?;
        Ok(())
    }

    /// Writes the last chunk and returns the writer (not flushed) and the bytes written in all.
    pub fn finish(mut self) -> Result<(W, u64)> {
        // A full chunk is never the last: an empty one follows it.
        if self.buf.len() == CHUNK {
            self.emit(false)?;
        }
        self.emit(true)?;
        Ok((self.out, self.written))
    }
}

impl<W: Write> Write for Sealer<W> {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        let mut rest = data;
        while !rest.is_empty() {
            // A chunk is sealed only once more follows, so the last one is always short.
            if self.buf.len() == CHUNK {
                self.emit(false)?;
            }
            let take = (CHUNK - self.buf.len()).min(rest.len());
            self.buf.extend_from_slice(&rest[..take]);
            rest = &rest[take..];
        }
        Ok(data.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        self.out.flush()
    }
}

/// Seals everything `plain` gives to Projord's public key `public_key_id`, into `out`, a chunk at
/// a time. Returns the bytes written.
#[allow(dead_code)] // the shared API: the agreement recording uses it
pub fn seal<R: Read, W: Write>(public_key_id: &str, mut plain: R, out: W) -> Result<u64> {
    let mut s = Sealer::new(public_key_id, out)?;
    io::copy(&mut plain, &mut s)?;
    let (mut out, n) = s.finish()?;
    out.flush()?;
    Ok(n)
}

/// [`seal`] into memory, for small things.
#[allow(dead_code)] // the shared API: the agreement recording uses it
pub fn seal_to_vec<R: Read>(public_key_id: &str, plain: R) -> Result<Vec<u8>> {
    let mut out = vec![];
    seal(public_key_id, plain, &mut out)?;
    Ok(out)
}

/// Locks `plain` with a local key, in memory (small things such as the voice print).
pub fn lock_bytes(key: &[u8; 32], plain: &[u8]) -> Result<Vec<u8>> {
    let mut s = Sealer::local(key, vec![])?;
    s.write_all(plain)?;
    Ok(s.finish()?.0)
}

/// Opens what [`lock_bytes`] locked. Fails on the wrong key or any change.
pub fn unlock_bytes(key: &[u8; 32], locked: &[u8]) -> Result<Vec<u8>> {
    let mut out = vec![];
    Opener::local(key, locked)?.read_to_end(&mut out).map_err(|e| anyhow!("{e}"))?;
    Ok(out)
}

// ---------------------------------------------------------------------------------------------
// Opening

/// The key to open with.
pub enum Unlock {
    /// A local key.
    Local([u8; 32]),
    /// The private half of a Projord key, with its public half (tests only: on the computer
    /// nothing has Projord's private key). Single use, as ring's X25519 keys are.
    #[cfg_attr(not(test), allow(dead_code))]
    Private(EphemeralPrivateKey, [u8; 32]),
}

/// Reads a locked stream back, a chunk at a time, checking each.
pub struct Opener<R: Read> {
    inner: R,
    key: LessSafeKey,
    counter: u32,
    out: Vec<u8>,
    pos: usize,
    done: bool,
    /// A local key's file can be several streams one after another ([`Sealer::restart`]): the
    /// key, to open the next one.
    local: Option<[u8; 32]>,
    /// Bytes read past the end of one stream, the start of the next.
    back: Vec<u8>,
}

fn bad(what: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, what.to_string())
}

impl<R: Read> Opener<R> {
    /// Opens a stream locked with a local key.
    pub fn local(key: &[u8; 32], inner: R) -> Result<Opener<R>> {
        Opener::new(Unlock::Local(*key), inner)
    }

    pub fn new(with: Unlock, mut inner: R) -> Result<Opener<R>> {
        let mut head = [0u8; 6];
        inner.read_exact(&mut head).map_err(|_| anyhow!("not a locked file"))?;
        if head[..4] != MAGIC[..] {
            bail!("not a locked file");
        }
        let (kind, id_len) = (head[4], head[5] as usize);
        let mut rest = vec![0u8; id_len + 32 + 4];
        inner.read_exact(&mut rest).map_err(|_| anyhow!("locked file cut short"))?;
        let chunk = u32::from_be_bytes(rest[id_len + 32..].try_into()?) as usize;
        if chunk != CHUNK {
            bail!("unknown chunk size");
        }
        let b32 = &rest[id_len..id_len + 32];
        let mut h = head.to_vec();
        h.extend_from_slice(&rest);
        let mut local = None;
        let key = match (kind, with) {
            (KIND_LOCAL, Unlock::Local(k)) => {
                local = Some(k);
                derive(&k, b32, &h)?
            }
            (KIND_PROJORD, Unlock::Private(private, public)) => {
                let mut salt = b32.to_vec();
                salt.extend_from_slice(&public);
                agree_ephemeral(private, &UnparsedPublicKey::new(&X25519, b32), |shared| derive(shared, &salt, &h)).map_err(|_| anyhow!("bad key"))??
            }
            (KIND_PROJORD, Unlock::Local(_)) => bail!("sealed for Projord: it can't be opened here"),
            _ => bail!("wrong kind of key"),
        };
        Ok(Opener { inner, key, counter: 0, out: vec![], pos: 0, done: false, local, back: vec![] })
    }

    /// Reads until `buf` is full or the input ends, bytes put back first.
    fn fill(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let mut got = self.back.len().min(buf.len());
        buf[..got].copy_from_slice(&self.back[..got]);
        self.back.drain(..got);
        while got < buf.len() {
            match self.inner.read(&mut buf[got..]) {
                Ok(0) => break,
                Ok(n) => got += n,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => return Err(e),
            }
        }
        Ok(got)
    }

    /// The next stream of a local key's file: its header, and the key it gives.
    fn next_stream(&mut self) -> io::Result<()> {
        let key = self.local.ok_or_else(|| bad("locked file has extra bytes"))?;
        let mut h = [0u8; 6 + 32 + 4];
        if self.fill(&mut h)? < h.len() || h[..4] != MAGIC[..] || h[4] != KIND_LOCAL || h[5] != 0 {
            return Err(bad("locked file has extra bytes"));
        }
        if u32::from_be_bytes(h[38..42].try_into().unwrap_or_default()) as usize != CHUNK {
            return Err(bad("unknown chunk size"));
        }
        self.key = derive(&key, &h[6..38], &h).map_err(|e| bad(&e.to_string()))?;
        self.counter = 0;
        Ok(())
    }

    fn next_chunk(&mut self) -> io::Result<()> {
        let mut buf = vec![0u8; CHUNK + TAG];
        let got = self.fill(&mut buf)?;
        // A full chunk is never the last; a short one always is.
        let last = got < CHUNK + TAG;
        if got < TAG {
            return Err(bad("locked file cut short"));
        }
        buf.truncate(got);
        // Kept for a local key's file, where another stream may start inside what was read.
        let read = self.local.map(|_| buf.clone());
        let n = nonce(self.counter, last);
        let plain = match self.key.open_in_place(n, Aad::empty(), &mut buf) {
            Ok(p) => p,
            Err(_) => match read {
                Some(read) => return self.stream_ends_in(read),
                None => return Err(bad("locked file changed, cut short or the wrong key")),
            },
        };
        let len = plain.len();
        buf.truncate(len);
        self.out = buf;
        self.pos = 0;
        self.counter = self.counter.checked_add(1).ok_or_else(|| bad("too long"))?;
        if last {
            let mut extra = [0u8; 1];
            if self.fill(&mut extra)? != 0 {
                return Err(bad("locked file has extra bytes"));
            }
            self.done = true;
        }
        Ok(())
    }

    /// `read` didn't open as this stream's next chunk: in a local key's file, it may hold this
    /// stream's last chunk and the start of the next stream. Where that one's header starts, the
    /// chunk before it must open as a last one; the rest is put back and the next stream starts.
    fn stream_ends_in(&mut self, read: Vec<u8>) -> io::Result<()> {
        for at in TAG..read.len().saturating_sub(MAGIC.len() - 1) {
            if !read[at..].starts_with(MAGIC) {
                continue;
            }
            let mut chunk = read[..at].to_vec();
            let Ok(plain) = self.key.open_in_place(nonce(self.counter, true), Aad::empty(), &mut chunk) else { continue };
            let len = plain.len();
            chunk.truncate(len);
            let mut rest = read[at..].to_vec();
            rest.append(&mut self.back);
            self.back = rest;
            self.out = chunk;
            self.pos = 0;
            return self.next_stream();
        }
        Err(bad("locked file changed, cut short or the wrong key"))
    }
}

impl<R: Read> Read for Opener<R> {
    fn read(&mut self, dst: &mut [u8]) -> io::Result<usize> {
        while self.pos >= self.out.len() {
            if self.done {
                return Ok(0);
            }
            self.next_chunk()?;
        }
        let n = (self.out.len() - self.pos).min(dst.len());
        dst[..n].copy_from_slice(&self.out[self.pos..self.pos + n]);
        self.pos += n;
        Ok(n)
    }
}

/// Reads a file that may be locked with `key`, or plain (from before locking), as a stream. A
/// file sealed for Projord fails.
pub fn open_file(path: &std::path::Path, key: Option<&[u8; 32]>) -> Result<Box<dyn Read + Send>> {
    let mut f = io::BufReader::new(std::fs::File::open(path)?);
    let mut head = [0u8; 4];
    let mut n = 0;
    while n < 4 {
        match f.read(&mut head[n..])? {
            0 => break,
            k => n += k,
        }
    }
    let whole = io::Read::chain(io::Cursor::new(head[..n].to_vec()), f);
    if n == 4 && is_locked(&head) {
        let k = key.ok_or_else(|| anyhow!("{} is locked", path.display()))?;
        return Ok(Box::new(Opener::local(k, whole)?));
    }
    Ok(Box::new(whole))
}

/// [`open_file`], read whole.
pub fn read_file(path: &std::path::Path, key: Option<&[u8; 32]>) -> Result<Vec<u8>> {
    let mut out = vec![];
    open_file(path, key)?.read_to_end(&mut out)?;
    Ok(out)
}

/// How a file is written.
#[derive(Clone)]
pub enum To {
    /// In the open (tests, and the training recorder you start yourself, which stays here).
    Plain,
    /// Locked with a key the caller keeps (a clip while it's recorded: the key is in memory only).
    Local([u8; 32]),
    /// Sealed to a Projord public key: its id and the key.
    Key(String, [u8; 32]),
}

impl To {
    /// Sealed to Projord's current key; fails if this build has none.
    pub fn projord() -> Result<To> {
        Ok(To::Key(KEY_ID.to_string(), public_key(KEY_ID)?))
    }

    pub fn local_key(&self) -> Option<&[u8; 32]> {
        match self {
            To::Local(k) => Some(k),
            _ => None,
        }
    }
}

/// A file being written plain or locked. [`FileOut::finish`] ends it (a locked file without it
/// doesn't open).
pub enum FileOut {
    Plain(io::BufWriter<std::fs::File>),
    Locked(Sealer<io::BufWriter<std::fs::File>>),
}

impl FileOut {
    pub fn create(path: &std::path::Path, to: &To) -> Result<FileOut> {
        let f = io::BufWriter::new(std::fs::File::create(path)?);
        Ok(match to {
            To::Plain => FileOut::Plain(f),
            To::Local(k) => FileOut::Locked(Sealer::local(k, f)?),
            To::Key(id, k) => FileOut::Locked(Sealer::to(id, k, f)?),
        })
    }

    pub fn finish(self) -> Result<()> {
        let mut f = match self {
            FileOut::Plain(f) => f,
            FileOut::Locked(s) => s.finish()?.0,
        };
        f.flush()?;
        Ok(())
    }

    /// Makes everything written so far whole on the disk and returns the file's length at that
    /// point: cut there, the file opens with all of it (a locked file ends its stream and starts
    /// another, [`Sealer::restart`]). Written through to the disk, so a power cut keeps it too.
    pub fn checkpoint(&mut self) -> Result<u64> {
        let at = match self {
            FileOut::Plain(f) => {
                f.flush()?;
                use std::io::Seek;
                f.get_mut().stream_position()?
            }
            FileOut::Locked(s) => s.restart()?,
        };
        self.flush()?;
        let file = match self {
            FileOut::Plain(f) => f.get_ref(),
            FileOut::Locked(s) => s.get_ref().get_ref(),
        };
        file.sync_data()?;
        Ok(at)
    }
}

impl Write for FileOut {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        match self {
            FileOut::Plain(f) => f.write(data),
            FileOut::Locked(s) => s.write(data),
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        match self {
            FileOut::Plain(f) => f.flush(),
            FileOut::Locked(s) => s.flush(),
        }
    }
}

/// Writes `data` to `path` as `to` says, in one go.
pub fn write_file(path: &std::path::Path, to: &To, data: &[u8]) -> Result<()> {
    let mut f = FileOut::create(path, to)?;
    f.write_all(data)?;
    f.finish()
}

/// Overwrites a file with zeros, then deletes it, so what was in it doesn't linger on the disk
/// where the file was (on most disks; solid-state drives may keep old copies of blocks).
pub fn shred(path: &std::path::Path) {
    if let Ok(len) = std::fs::metadata(path).map(|m| m.len()) {
        if let Ok(mut f) = std::fs::OpenOptions::new().write(true).open(path) {
            let zeros = vec![0u8; CHUNK];
            let mut left = len;
            while left > 0 {
                let n = left.min(CHUNK as u64) as usize;
                if f.write_all(&zeros[..n]).is_err() {
                    break;
                }
                left -= n as u64;
            }
            let _ = f.sync_all();
        }
    }
    let _ = std::fs::remove_file(path);
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// A recipient key pair, as Projord's would be (ring makes single-use private keys).
    pub fn recipient() -> (EphemeralPrivateKey, [u8; 32]) {
        let k = EphemeralPrivateKey::generate(&X25519, rng()).unwrap();
        let p: [u8; 32] = k.compute_public_key().unwrap().as_ref().try_into().unwrap();
        (k, p)
    }

    /// Plain bytes that aren't all the same, so a swapped chunk would show.
    fn sample(n: usize) -> Vec<u8> {
        (0..n).map(|i| (i.wrapping_mul(2654435761) >> 13) as u8).collect()
    }

    fn sealed(plain: &[u8]) -> (Vec<u8>, EphemeralPrivateKey, [u8; 32]) {
        let (k, p) = recipient();
        let mut s = Sealer::to("t9", &p, vec![]).unwrap();
        // Written in odd-sized pieces, as the recorder writes.
        for piece in plain.chunks(7919) {
            s.write_all(piece).unwrap();
        }
        (s.finish().unwrap().0, k, p)
    }

    fn open(data: &[u8], k: EphemeralPrivateKey, p: [u8; 32]) -> io::Result<Vec<u8>> {
        let mut out = vec![];
        Opener::new(Unlock::Private(k, p), data).map_err(|e| bad(&e.to_string()))?.read_to_end(&mut out)?;
        Ok(out)
    }

    /// A large stream round-trips, a chunk at a time; sizes on and around chunk edges too.
    #[test]
    fn streams_round_trip() {
        for n in [0, 1, CHUNK - 1, CHUNK, CHUNK + 1, 3 * CHUNK, 20 * 1024 * 1024 + 17] {
            let plain = sample(n);
            let (data, k, p) = sealed(&plain);
            let chunks = n / CHUNK + 1;
            assert_eq!(data.len(), header(1, "t9", &[0; 32]).unwrap().len() + n + chunks * TAG, "size for {n}");
            assert!(sealed_bytes_hide(&data, &plain));
            assert_eq!(open(&data, k, p).unwrap(), plain, "round trip of {n} bytes");
        }
    }

    /// No plaintext run of 32 bytes shows in the output.
    fn sealed_bytes_hide(data: &[u8], plain: &[u8]) -> bool {
        plain.len() < 32 || !data.windows(32).any(|w| w == &plain[..32])
    }

    /// A changed byte, a dropped or swapped chunk, a cut-off end, a changed header or the wrong key:
    /// each fails to open.
    #[test]
    fn tampering_is_rejected() {
        let plain = sample(3 * CHUNK + 100);
        let h = header(1, "t9", &[0; 32]).unwrap().len();
        let full = CHUNK + TAG;
        let cases: Vec<(&str, Box<dyn Fn(&mut Vec<u8>)>)> = vec![
            ("a flipped bit in chunk 2", Box::new(move |d: &mut Vec<u8>| d[h + full + 10] ^= 1)),
            ("a flipped bit in a tag", Box::new(move |d: &mut Vec<u8>| d[h + full - 1] ^= 0x80)),
            ("chunk 2 dropped", Box::new(move |d: &mut Vec<u8>| drop(d.drain(h + full..h + 2 * full)))),
            ("chunks 1 and 2 swapped", Box::new(move |d: &mut Vec<u8>| {
                let second: Vec<u8> = d[h + full..h + 2 * full].to_vec();
                let first: Vec<u8> = d[h..h + full].to_vec();
                d[h..h + full].copy_from_slice(&second);
                d[h + full..h + 2 * full].copy_from_slice(&first);
            })),
            ("the last chunk cut off", Box::new(move |d: &mut Vec<u8>| d.truncate(h + 3 * full))),
            ("cut mid-chunk", Box::new(move |d: &mut Vec<u8>| d.truncate(h + full + 500))),
            ("a byte added", Box::new(|d: &mut Vec<u8>| d.push(0))),
            ("the header's id changed", Box::new(|d: &mut Vec<u8>| d[6] = b'8')),
            ("the ephemeral key changed", Box::new(|d: &mut Vec<u8>| d[10] ^= 1)),
        ];
        for (what, change) in cases {
            let (mut data, k, p) = sealed(&plain);
            change(&mut data);
            assert!(open(&data, k, p).is_err(), "{what} was accepted");
        }
        // Another recipient's key.
        let (data, _, p) = sealed(&plain);
        let (other, _) = recipient();
        assert!(open(&data, other, p).is_err(), "the wrong key was accepted");
    }

    /// Local locking: round trip, wrong key, and a sealed-for-Projord file can't be read with one.
    #[test]
    fn local_keys() {
        let key = new_key().unwrap();
        let plain = sample(2 * CHUNK + 3);
        let locked = lock_bytes(&key, &plain).unwrap();
        assert_ne!(locked, lock_bytes(&key, &plain).unwrap(), "a new salt each time");
        assert_eq!(unlock_bytes(&key, &locked).unwrap(), plain);
        assert!(unlock_bytes(&new_key().unwrap(), &locked).is_err(), "wrong key");
        let (data, _, _) = sealed(&plain);
        assert!(unlock_bytes(&key, &data).is_err(), "Projord's files don't open locally");
    }

    /// A local key's file of several streams opens whole, and cut where any stream ends it
    /// opens with everything before; cut anywhere else, it doesn't. Projord's files stay one
    /// stream each.
    #[test]
    fn restarted_streams() {
        let key = new_key().unwrap();
        let plain = sample(5 * CHUNK + 333);
        // Where streams end: mid-chunk, right on a chunk's end, twice in a row, at the very start.
        let cuts = [0, 1000, CHUNK, CHUNK, 2 * CHUNK + 17, 4 * CHUNK - 1];
        let mut s = Sealer::local(&key, vec![]).unwrap();
        let mut marks = vec![];
        let mut done = 0;
        for &c in &cuts {
            for piece in plain[done..c].chunks(7919) {
                s.write_all(piece).unwrap();
            }
            done = c;
            marks.push((s.restart().unwrap() as usize, c));
        }
        s.write_all(&plain[done..]).unwrap();
        let (data, _) = s.finish().unwrap();
        let open_local = |d: &[u8]| -> io::Result<Vec<u8>> {
            let mut out = vec![];
            Opener::local(&key, d).map_err(|e| bad(&e.to_string()))?.read_to_end(&mut out)?;
            Ok(out)
        };
        assert_eq!(open_local(&data).unwrap(), plain, "the whole file");
        for (at, upto) in marks {
            assert_eq!(open_local(&data[..at]).unwrap(), &plain[..upto], "cut at the stream ending at {upto}");
            // A stream's header alone after it, or a cut inside its chunk, doesn't open.
            assert!(open_local(&data[..at + 20]).is_err(), "cut inside the next header, after {upto}");
        }
        assert!(open_local(&data[..data.len() - 5]).is_err(), "cut inside the last chunk");
        // The wrong key opens none of it.
        assert!(Opener::local(&new_key().unwrap(), &data[..]).map(|mut o| o.read_to_end(&mut vec![])).map_or(true, |r| r.is_err()));
        // Two streams sealed for Projord, one after the other, don't open as one file.
        let (a, k, p) = sealed(&plain[..100]);
        let mut two = a.clone();
        two.extend_from_slice(&a);
        assert!(open(&two, k, p).is_err());
        // A Projord stream can't be restarted.
        let (_, p2) = recipient();
        assert!(Sealer::to("t9", &p2, vec![]).unwrap().restart().is_err());
    }

    /// A file being written: its checkpoint is where it's whole, on disk.
    #[test]
    fn file_checkpoints() {
        let dir = crate::user_dirs::fresh("lock-checkpoint");
        let key = new_key().unwrap();
        let path = dir.join("v.bin");
        let mut f = FileOut::create(&path, &To::Local(key)).unwrap();
        f.write_all(&sample(100_000)).unwrap();
        let at = f.checkpoint().unwrap();
        f.write_all(&sample(5_000)).unwrap();
        // Ended suddenly: the file as it is on disk, cut at the checkpoint, opens.
        let on_disk = std::fs::read(&path).unwrap();
        assert!(on_disk.len() as u64 >= at);
        let file = std::fs::OpenOptions::new().write(true).open(&path).unwrap();
        file.set_len(at).unwrap();
        drop(file);
        assert_eq!(read_file(&path, Some(&key)).unwrap(), sample(100_000));
        drop(f);
        // Plain files too.
        let mut p = FileOut::create(&dir.join("p.txt"), &To::Plain).unwrap();
        p.write_all(b"abc").unwrap();
        assert_eq!(p.checkpoint().unwrap(), 3);
    }

    /// The production key slot exists and its id is the one written; a build without the key set
    /// refuses to seal rather than write anything readable.
    #[test]
    fn key_ids() {
        assert!(KEYS.iter().any(|(id, _)| *id == "p1"));
        if LOCAL_TEST_KEY.is_none() {
            assert_eq!(KEY_ID, "p1");
            if KEYS.iter().any(|(id, k)| *id == "p1" && k.is_empty()) {
                assert!(seal_to_vec(KEY_ID, &b"x"[..]).is_err());
                assert!(!ready());
            }
        }
    }

    /// Writes a sample sealed to the key in PANORAM_LOCK_TEST_PUB, for cloud/shared/lock.test.mjs:
    /// `PANORAM_LOCK_TEST_PUB=<b64> PANORAM_LOCK_TEST_OUT=<file> cargo test --profile quick lock::tests::write_js_sample -- --ignored`
    #[test]
    #[ignore]
    fn write_js_sample() {
        let pub_b64 = std::env::var("PANORAM_LOCK_TEST_PUB").unwrap();
        let out = std::env::var("PANORAM_LOCK_TEST_OUT").unwrap();
        let p: [u8; 32] = base64::engine::general_purpose::STANDARD.decode(pub_b64).unwrap().try_into().unwrap();
        let mut s = Sealer::to("t9", &p, std::fs::File::create(&out).unwrap()).unwrap();
        s.write_all(&sample(CHUNK + 100)).unwrap();
        s.finish().unwrap();
    }
}

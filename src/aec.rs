//! Echo cancellation: takes what the speakers play (playback.rs) out of what the microphone
//! hears, before the ears look for speech. Pano's own voice, a video or music on a loud speaker
//! then stays out of what it transcribes, while the person's voice comes through. It runs on
//! this computer only: the cleaned sound goes where the microphone's sound went before.
//!
//! The work is done by `sonora`, a Rust port of WebRTC's echo canceller (AEC3), the one browsers
//! use for calls. It finds the delay between the speakers and the microphone itself (up to about
//! 600 ms: 5 correlators of 24 blocks plus a 32-block window, 4 ms each, sonora-aec3 common.rs),
//! which covers Bluetooth speakers.
//!
//! Where the speakers' sound can't be recorded (macOS before 14.6, Linux without a monitor input),
//! Panoram's own sound is the reference instead (playback.rs `own`): its voice, chimes, clips and
//! metronome are taken out, other apps' sound isn't.

use crossbeam_channel::{Receiver, Sender};
use sonora::config::EchoCanceller;
use sonora::{AudioProcessing, Config, StreamConfig};
use std::collections::VecDeque;
use std::time::{Duration, Instant};

/// The rate the cleaned sound comes out at: what the speech model takes (whisper.rs), so the
/// canceller also does its work at this rate, the cheapest it offers.
pub const OUT_RATE: usize = 16_000;

/// Takes the speakers' sound out of the microphone's. Both arrive as mono chunks stamped with
/// when they arrived; each is cut into the 10 ms frames the canceller works on.
pub struct Canceller {
    apm: AudioProcessing,
    mic: StreamConfig,
    out: StreamConfig,
    reference: StreamConfig,
    ref_rate: usize,
    mic_pending: Vec<f32>,
    ref_pending: VecDeque<f32>,
    /// When the last speaker sample given to the canceller (or waiting for it) was played.
    ref_until: Option<Instant>,
    /// The latest speaker chunk's length: a gap shorter than this is the stream's timing jitter.
    ref_chunk: Duration,
    /// The latest microphone chunk's length.
    mic_chunk: Duration,
    frame_out: Vec<f32>,
    frame_ref_out: Vec<f32>,
    /// The speakers' loudness (RMS) in each of the last [`ECHO_SPAN`] frames given.
    ref_levels: VecDeque<f32>,
    /// How loud what's left of the speakers is after cancelling, for each unit of their
    /// loudness, at its highest lately: it rises over about a second (too slowly for a voice's
    /// start to raise it) and falls over several, so the loudest parts of a repeating sound
    /// such as a ring stay covered.
    coupling: f32,
}

/// How many 10 ms frames of the speakers' sound the echo left over can come from: the delay
/// from speaker to microphone, and the room's tail.
const ECHO_SPAN: usize = 25;

/// How loud the speakers' sound left in the cleaned sound probably is now (RMS), for the voice
/// detection to look past (ears.rs): the latest canceller's.
static ECHO_LEFT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

pub fn echo_left() -> f32 {
    f32::from_bits(ECHO_LEFT.load(std::sync::atomic::Ordering::Relaxed))
}

fn rms(s: &[f32]) -> f32 {
    (s.iter().map(|x| x * x).sum::<f32>() / s.len().max(1) as f32).sqrt()
}

impl Canceller {
    pub fn new(mic_rate: usize, ref_rate: usize) -> Canceller {
        let config = Config {
            echo_canceller: Some(EchoCanceller::default()),
            ..Default::default()
        };
        let mic = StreamConfig::new(mic_rate as u32, 1);
        let reference = StreamConfig::new(ref_rate as u32, 1);
        let apm = AudioProcessing::builder()
            .config(config)
            .capture_config(mic)
            .render_config(reference)
            .build();
        Canceller {
            apm,
            mic,
            out: StreamConfig::new(OUT_RATE as u32, 1),
            reference,
            ref_rate,
            mic_pending: Vec::new(),
            ref_pending: VecDeque::new(),
            ref_until: None,
            ref_chunk: Duration::ZERO,
            mic_chunk: Duration::ZERO,
            frame_out: vec![0.0; OUT_RATE / 100],
            frame_ref_out: vec![0.0; ref_rate / 100],
            ref_levels: VecDeque::with_capacity(ECHO_SPAN + 1),
            coupling: 2.0,
        }
    }

    /// What the speakers played, as it arrived at `at`.
    pub fn reference(&mut self, at: Instant, samples: &[f32]) {
        if samples.is_empty() {
            return;
        }
        let len = Duration::from_secs_f64(samples.len() as f64 / self.ref_rate as f64);
        self.ref_chunk = len;
        let start = at.checked_sub(len).unwrap_or(at);
        let mut samples = samples;
        match self.ref_until {
            None => {}
            // A whole chunk or more is missing: the speakers were silent (Windows sends nothing
            // then). The silence goes in, so what follows stays lined up with the microphone.
            Some(until) if start > until + len => self.push_silence(start - until),
            // Arrived after its time was filled with silence (`capture`): the late part is dropped.
            Some(until) if until > start + len => {
                let late = ((until - start).as_secs_f64() * self.ref_rate as f64) as usize;
                samples = &samples[late.min(samples.len())..];
            }
            // Otherwise it follows on; the difference is when the callback ran.
            Some(_) => {}
        }
        self.ref_pending.extend(samples.iter().copied());
        self.ref_until = Some(at.max(self.ref_until.unwrap_or(at)));
        self.feed_reference();
    }

    /// What the microphone heard, as it arrived at `at`. Returns the cleaned sound at `OUT_RATE`.
    pub fn capture(&mut self, at: Instant, samples: &[f32]) -> Vec<f32> {
        self.mic_chunk = Duration::from_secs_f64(samples.len() as f64 / self.mic.sample_rate_hz() as f64);
        // A speaker chunk can arrive up to one of its periods after the microphone chunk for the
        // same moment (each stream delivers once per period, the two not in step). Later than
        // that, nothing played: silence is given in its place, so the canceller keeps pace.
        let due = at.checked_sub(self.ref_chunk + self.mic_chunk).unwrap_or(at);
        match self.ref_until {
            Some(until) if until < due => {
                self.push_silence(due - until);
                self.feed_reference();
            }
            None => self.ref_until = Some(due),
            _ => {}
        }
        self.mic_pending.extend_from_slice(samples);
        let frame = self.mic.num_frames();
        let mut out = Vec::with_capacity(self.mic_pending.len() / frame * self.frame_out.len());
        let mut used = 0;
        while self.mic_pending.len() - used >= frame {
            let src = &self.mic_pending[used..used + frame];
            let ok = self
                .apm
                .process_capture_f32_with_config(&[src], &self.mic, &self.out, &mut [&mut self.frame_out])
                .is_ok();
            if ok {
                out.extend_from_slice(&self.frame_out);
                self.note_echo_left();
            } else {
                out.extend(crate::ears::resample_to_16k(src, self.mic.sample_rate_hz() as usize));
            }
            used += frame;
        }
        self.mic_pending.drain(..used);
        out
    }

    /// After each cleaned frame: how loud the speakers' sound left in it probably is: the
    /// loudest speaker frame within reach times the coupling.
    fn note_echo_left(&mut self) {
        let loudest = self.ref_levels.iter().copied().fold(0.0f32, f32::max);
        let left = if loudest < 1e-4 {
            0.0
        } else {
            let ratio = rms(&self.frame_out) / loudest;
            self.coupling = if ratio > self.coupling { self.coupling + (ratio - self.coupling) * 0.01 } else { self.coupling * 0.999 };
            self.coupling * loudest
        };
        ECHO_LEFT.store(left.to_bits(), std::sync::atomic::Ordering::Relaxed);
    }

    fn push_silence(&mut self, d: Duration) {
        let n = (d.as_secs_f64() * self.ref_rate as f64) as usize;
        self.ref_pending.extend(std::iter::repeat_n(0.0, n));
        if let Some(until) = &mut self.ref_until {
            *until += d;
        }
    }

    fn feed_reference(&mut self) {
        let frame = self.reference.num_frames();
        while self.ref_pending.len() >= frame {
            let src: Vec<f32> = self.ref_pending.drain(..frame).collect();
            self.ref_levels.push_back(rms(&src));
            if self.ref_levels.len() > ECHO_SPAN {
                self.ref_levels.pop_front();
            }
            let _ = self.apm.process_render_f32_with_config(
                &[&src],
                &self.reference,
                &self.reference,
                &mut [&mut self.frame_ref_out],
            );
        }
    }
}

/// Runs the canceller on its own thread: microphone chunks from `mic`, the speakers' from
/// `played`, cleaned sound (at `OUT_RATE`) to `out`. Ends when the microphone stops or nobody
/// reads `out` any more.
pub fn spawn(
    mic: Receiver<(Instant, Vec<f32>)>,
    mic_rate: usize,
    played: Receiver<(Instant, Vec<f32>)>,
    ref_rate: usize,
    out: Sender<Vec<f32>>,
) {
    let _ = std::thread::Builder::new().name("echo canceller".into()).spawn(move || {
        let mut c = Canceller::new(mic_rate, ref_rate);
        let mut played = Some(played);
        loop {
            // Speaker sound first when both are waiting, so it's in before the echo it explains.
            if let Some(p) = &played {
                loop {
                    match p.try_recv() {
                        Ok((at, s)) => c.reference(at, &s),
                        Err(crossbeam_channel::TryRecvError::Empty) => break,
                        Err(crossbeam_channel::TryRecvError::Disconnected) => {
                            played = None;
                            break;
                        }
                    }
                }
            }
            let got = match &played {
                Some(p) => crossbeam_channel::select! {
                    recv(mic) -> m => m.map(Some),
                    recv(p) -> r => {
                        match r {
                            Ok((at, s)) => c.reference(at, &s),
                            Err(_) => played = None,
                        }
                        Ok(None)
                    }
                },
                None => mic.recv().map(Some),
            };
            match got {
                Ok(Some((at, s))) => {
                    let clean = c.capture(at, &s);
                    if !clean.is_empty() && out.send(clean).is_err() {
                        break;
                    }
                }
                Ok(None) => {}
                Err(_) => break,
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A plain deterministic noise source, so the test gives the same numbers every run.
    struct Lcg(u64);
    impl Lcg {
        fn next(&mut self) -> f32 {
            self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            ((self.0 >> 33) as f32 / (1u64 << 31) as f32) * 2.0 - 1.0
        }
    }

    /// A voice-like sound: a pitched pulse train through two vowel resonances, in syllables with
    /// pauses. `f0` is the speaker's pitch; `seed` changes the vowels and timing.
    fn voice(rate: usize, secs: f32, f0: f32, seed: u64) -> Vec<f32> {
        let n = (rate as f32 * secs) as usize;
        let mut rng = Lcg(seed);
        let vowels = [(730.0, 1090.0), (270.0, 2290.0), (300.0, 870.0), (530.0, 1840.0), (660.0, 1720.0)];
        let mut out = vec![0.0f32; n];
        let mut phase = 0.0f32;
        let (mut y1a, mut y2a, mut y1b, mut y2b) = (0.0f32, 0.0f32, 0.0f32, 0.0f32);
        let syllable = rate / 4;
        let mut v = vowels[0];
        for i in 0..n {
            if i % syllable == 0 {
                v = vowels[((rng.next() + 1.0) * 2.49) as usize % vowels.len()];
            }
            let s_pos = (i % syllable) as f32 / syllable as f32;
            // Every fourth syllable is a pause; the others rise and fall.
            let env = if (i / syllable) % 4 == 3 { 0.0 } else { (s_pos * std::f32::consts::PI).sin() };
            let pitch = f0 * (1.0 + 0.1 * (i as f32 / rate as f32 * 1.3).sin());
            phase += pitch / rate as f32;
            let excite = if phase >= 1.0 {
                phase -= 1.0;
                1.0
            } else {
                0.0
            } + 0.02 * rng.next();
            let res = |f: f32, bw: f32, x: f32, y1: &mut f32, y2: &mut f32| {
                let r = (-std::f32::consts::PI * bw / rate as f32).exp();
                let c = 2.0 * r * (2.0 * std::f32::consts::PI * f / rate as f32).cos();
                let y = x + c * *y1 - r * r * *y2;
                *y2 = *y1;
                *y1 = y;
                y
            };
            let a = res(v.0, 90.0, excite, &mut y1a, &mut y2a);
            let b = res(v.1, 110.0, excite, &mut y1b, &mut y2b);
            out[i] = env * (a + 0.5 * b);
        }
        let peak = out.iter().fold(0.0f32, |m, s| m.max(s.abs()));
        out.iter().map(|s| s / peak * 0.3).collect()
    }

    /// Linear resampling, to make the speakers' sound at the microphone's rate.
    fn resample(x: &[f32], from: usize, to: usize) -> Vec<f32> {
        let n = x.len() * to / from;
        (0..n)
            .map(|i| {
                let p = i as f64 * from as f64 / to as f64;
                let j = p as usize;
                let f = (p - j as f64) as f32;
                let a = x[j.min(x.len() - 1)];
                let b = x[(j + 1).min(x.len() - 1)];
                a + (b - a) * f
            })
            .collect()
    }

    fn power(x: &[f32]) -> f64 {
        x.iter().map(|&s| (s as f64) * (s as f64)).sum::<f64>() / x.len().max(1) as f64
    }

    fn db(a: f64, b: f64) -> f64 {
        10.0 * (a / b).log10()
    }

    /// `x` (at 16 kHz) through the canceller's own low cut alone (on whenever the canceller is,
    /// for rumble). Measured by itself it leaves the voice 13.7 dB "clean" by `kept_db`, only
    /// because its phase shift is longer than `kept_db`'s filter; comparing against this instead
    /// measures what the canceller does beyond it.
    fn low_cut(x: &[f32]) -> Vec<f32> {
        let c = StreamConfig::new(16_000, 1);
        let config = Config { high_pass_filter: Some(Default::default()), ..Default::default() };
        let mut apm = AudioProcessing::builder().config(config).capture_config(c).render_config(c).build();
        let mut out = Vec::with_capacity(x.len());
        let mut f = [0.0f32; 160];
        for chunk in x.chunks_exact(160) {
            apm.process_capture_f32(&[chunk], &mut [&mut f]).unwrap();
            out.extend_from_slice(&f);
        }
        out
    }

    /// How much of `got` is `want`, in dB: `want` through the best short filter (which absorbs
    /// plain filtering such as the canceller's low cut and the resampler's delay, which the
    /// speech model doesn't mind), against what's left over (echo, cut-off syllables, noise).
    fn kept_db(want: &[f32], got: &[f32]) -> f64 {
        // The canceller's own delay: the lag with the strongest match.
        let n = want.len().min(got.len()).saturating_sub(320);
        let lag = (0..160)
            .max_by(|&x, &y| {
                let c = |l: usize| want[..n].iter().zip(&got[l..l + n]).map(|(&a, &b)| a as f64 * b as f64).sum::<f64>().abs();
                c(x).total_cmp(&c(y))
            })
            .unwrap();
        // A 33-tap least-squares filter around it (2 ms either side at 16 kHz).
        const T: usize = 33;
        let tap = |i: usize, t: usize| -> f64 {
            // want delayed by (lag - 16 + t) lines up with got[i].
            let d = lag as isize - 16 + t as isize;
            let j = i as isize - d;
            if j >= 0 && (j as usize) < want.len() { want[j as usize] as f64 } else { 0.0 }
        };
        let range = 160..n;
        let mut ata = vec![[0.0f64; T]; T];
        let mut atb = [0.0f64; T];
        for i in range.clone() {
            let x: Vec<f64> = (0..T).map(|t| tap(i, t)).collect();
            for r in 0..T {
                atb[r] += x[r] * got[i] as f64;
                for c in 0..T {
                    ata[r][c] += x[r] * x[c];
                }
            }
        }
        // Solve by Gaussian elimination.
        let mut h = atb;
        for k in 0..T {
            let p = ata[k][k] + 1e-9;
            for c in k..T {
                ata[k][c] /= p;
            }
            h[k] /= p;
            for r in 0..T {
                if r != k {
                    let f = ata[r][k];
                    for c in k..T {
                        ata[r][c] -= f * ata[k][c];
                    }
                    h[r] -= f * h[k];
                }
            }
        }
        let (mut sig, mut err) = (0.0, 0.0);
        for i in range {
            let y: f64 = (0..T).map(|t| h[t] * tap(i, t)).sum();
            sig += y * y;
            err += (got[i] as f64 - y).powi(2);
        }
        10.0 * (sig / err).log10()
    }

    /// What the microphone hears: `near` (the person) plus the speaker playing `far`, heard
    /// `delay_ms` later through a small room (the direct sound at half level, then reflections
    /// dying away over 60 ms), and a little hiss.
    fn microphone(far: &[f32], near: &[f32], mic_rate: usize, ref_rate: usize, delay_ms: usize) -> Vec<f32> {
        let mut rng = Lcg(7);
        let room: Vec<f32> = (0..mic_rate * 60 / 1000)
            .map(|i| if i == 0 { 0.5 } else { 0.08 * rng.next() * (-(i as f32) / (mic_rate as f32 * 0.015)).exp() })
            .collect();
        let far_mic = resample(far, ref_rate, mic_rate);
        let delay = mic_rate * delay_ms / 1000;
        let mut mic = near.to_vec();
        for (i, m) in mic.iter_mut().enumerate() {
            for (k, h) in room.iter().enumerate() {
                if let Some(j) = i.checked_sub(delay + k) {
                    *m += h * far_mic.get(j).copied().unwrap_or(0.0);
                }
            }
            *m += 0.0005 * rng.next();
        }
        mic
    }

    /// Runs the canceller over `mic` with the speaker playing `far`, both in 10 ms chunks.
    /// Returns the cleaned sound at 16 kHz and the time each 10 ms of microphone sound took.
    fn cancel(far: &[f32], mic: &[f32], mic_rate: usize, ref_rate: usize) -> (Vec<f32>, Vec<Duration>) {
        let mut c = Canceller::new(mic_rate, ref_rate);
        let base = Instant::now();
        let (mf, rf) = (mic_rate / 100, ref_rate / 100);
        let mut out = Vec::new();
        let mut times = Vec::new();
        for k in 0..mic.len() / mf {
            let at = base + Duration::from_millis(10 * (k as u64 + 1));
            let r = &far[(k * rf).min(far.len())..((k + 1) * rf).min(far.len())];
            // Like Windows: nothing arrives from the speakers while they're silent.
            if r.iter().any(|&s| s != 0.0) {
                let t = Instant::now();
                c.reference(at, r);
                times.push(t.elapsed());
            } else {
                times.push(Duration::ZERO);
            }
            let t = Instant::now();
            out.extend(c.capture(at, &mic[k * mf..(k + 1) * mf]));
            *times.last_mut().unwrap() += t.elapsed();
        }
        (out, times)
    }

    #[test]
    fn takes_the_speakers_out_and_keeps_the_voice() {
        // 0-8 s: only the speaker (another voice); 8-11 s: only the person; 11-16 s: both. The
        // microphone at 44.1 kHz and the speakers at 48 kHz, 150 ms apart (a Bluetooth speaker).
        let (mic_rate, ref_rate) = (44_100, 48_000);
        let mut far = voice(ref_rate, 16.0, 120.0, 1);
        far[ref_rate * 8..ref_rate * 11].fill(0.0);
        // The person's voice is made at 16 kHz, the rate it's compared at, so the comparison
        // isn't thrown off by sound above what 16 kHz holds.
        let mut near16 = vec![0.0; 16_000 * 8];
        near16.extend(voice(16_000, 8.0, 220.0, 2));
        let near = resample(&near16, 16_000, mic_rate);
        let mic = microphone(&far, &near, mic_rate, ref_rate, 150);
        let near16 = low_cut(&near16);
        let (out, times) = cancel(&far, &mic, mic_rate, ref_rate);

        let at = |x: &[f32], a: f32, b: f32| x[(a * 16_000.0) as usize..(b * 16_000.0) as usize].to_vec();
        let mic16 = resample(&mic, mic_rate, 16_000);
        // Echo removed while only the speaker plays, once settled (after 3 s), and in the first second.
        let erle = db(power(&at(&mic16, 3.0, 8.0)), power(&at(&out, 3.0, 8.0)));
        let first = db(power(&at(&mic16, 0.0, 1.0)), power(&at(&out, 0.0, 1.0)));
        // The person alone: how much of the cleaned sound is their voice, and its level.
        let alone = kept_db(&at(&near16, 8.1, 10.9), &at(&out, 8.1, 10.9));
        let alone_level = db(power(&at(&out, 8.1, 10.9)), power(&at(&near16, 8.1, 10.9)));
        // Both at once: the same measure, before and after.
        let both = kept_db(&at(&near16, 12.0, 15.9), &at(&out, 12.0, 15.9));
        let both_raw = kept_db(&at(&near16, 12.0, 15.9), &at(&mic16, 12.0, 15.9));
        let mut sorted = times.clone();
        sorted.sort();
        let mean = times.iter().sum::<Duration>() / times.len() as u32;
        let p99 = sorted[sorted.len() * 99 / 100];
        println!(
            "echo removed: {erle:.1} dB (first second {first:.1} dB); voice alone: {alone:.1} dB clean, level {alone_level:+.1} dB; \
             voice over the speaker: {both:.1} dB clean (microphone: {both_raw:.1} dB); \
             per 10 ms: mean {:.0} us, p99 {:.0} us",
            mean.as_secs_f64() * 1e6,
            p99.as_secs_f64() * 1e6
        );
        // Measured Dec 23, 2026: 45.9 dB removed, voice alone 51.7 dB clean, nothing playing
        // 50.3 dB. The limits sit about 10 dB below, to catch a breakage rather than a nudge.
        assert!(erle > 35.0, "echo removed only {erle:.1} dB");
        assert!(alone > 40.0, "voice alone only {alone:.1} dB clean");
        // Here the speaker is nearly as loud as the person at the microphone, the hardest case;
        // the canceller still leaves their voice cleaner than the microphone heard it.
        assert!(both > both_raw, "voice over the speaker {both:.1} dB clean, before {both_raw:.1} dB");
    }

    #[test]
    fn passes_the_voice_when_nothing_plays() {
        let rate = 48_000;
        let near16 = voice(16_000, 4.0, 200.0, 3);
        let near = resample(&near16, 16_000, rate);
        let far = vec![0.0; rate * 4];
        let (out, _) = cancel(&far, &microphone(&far, &near, rate, rate, 0), rate, rate);
        let near16 = low_cut(&near16);
        let kept = kept_db(&near16[16_000..63_000], &out[16_000..64_000]);
        println!("nothing playing: voice {kept:.1} dB clean");
        assert!(kept > 40.0, "voice only {kept:.1} dB clean");
    }
}

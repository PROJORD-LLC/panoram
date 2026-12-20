//! Keeps a graphics card awake while someone is speaking.
//!
//! An idle card lowers its clock within a fraction of a second, and the first work after that runs
//! slowly: on an RTX 2080 SUPER a spoken command took 46–65 ms to transcribe after 300 ms of quiet,
//! against 17 ms back to back. Speech nearly always follows quiet, so every command paid that.
//! While someone speaks, [`Awake::poke`] keeps a pulse of work going (one every ~5 ms, never more
//! than one waiting on the card); the moment the transcription starts, [`Awake::rest`] stops it so
//! the real work has the card to itself (the clock stays up for a while on its own). The cost
//! lands while they are still talking, not after. Measured (RTX 2080 SUPER, 300 ms of quiet and
//! 300 ms of speech before each clip): 19.1 ms a clip, against 46–65 without.
//!
//! Pulse size: what works keeps the *idle* card busy for about the whole gap; at full speed the same
//! pulse takes a fraction of it. So the pulse is sized once, on the idle card, to take ~5 ms.
//!
//! What didn't work: pulses every 20 ms (37–40 ms a clip); pulses every 1 ms without waiting for
//! the last (they queued up: 211 ms); pulses going on during the transcription (55–81 ms);
//! pulses of ~0.2 ms (41–48 ms, too light to raise the clock) or ~3 ms (61–66 ms).

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};

/// Games Panoram is playing right now (learned model or fast player).
static PLAYING: AtomicUsize = AtomicUsize::new(0);

/// Held while Panoram plays a game: the game keeps the card awake, so pulses would only cost it
/// frames.
pub struct Playing(());

impl Playing {
    pub fn start() -> Playing {
        PLAYING.fetch_add(1, Ordering::Relaxed);
        Playing(())
    }
}

impl Drop for Playing {
    fn drop(&mut self) {
        PLAYING.fetch_sub(1, Ordering::Relaxed);
    }
}

/// Whether Panoram is playing a game right now.
pub fn playing() -> bool {
    PLAYING.load(Ordering::Relaxed) > 0
}

/// How long the pulses go on after the last poke.
const KEEP_MS: u64 = 300;
/// Gap between pulses.
const GAP_MS: u64 = 5;
/// Card time one pulse should take on the idle card, in microseconds: about the whole gap, so the
/// idle card sees itself busy and raises its clock; at full speed the same pulse takes a fraction
/// of that (16384 groups: 5.1–5.8 ms idle on an RTX 2080 SUPER).
const PULSE_US: f64 = 5000.0;
/// Workgroups in the pulse that is timed at the start.
const PROBE_GROUPS: u32 = 16384;

const SHADER: &str = r#"
@group(0) @binding(0) var<storage, read_write> out: array<f32>;

@compute @workgroup_size(256)
fn main(@builtin(global_invocation_id) g: vec3<u32>) {
    var x = f32(g.x & 1023u) * 1e-6;
    for (var i = 0u; i < 1024u; i++) {
        x = fma(x, 0.999, 0.001);
    }
    // Written only for a value no thread reaches, so the loop isn't optimised away and the
    // buffer stays tiny.
    if (x > 1e30) {
        out[g.x & 255u] = x;
    }
}
"#;

struct Inner {
    device: wgpu::Device,
    queue: wgpu::Queue,
    pipeline: wgpu::ComputePipeline,
    group: wgpu::BindGroup,
    start: Instant,
    /// Milliseconds since `start` until which pulses go on.
    until: AtomicU64,
    /// A pulse is on the card.
    busy: Arc<AtomicBool>,
    /// Workgroups in one pulse, sized for this card at the start (0 until then).
    groups: AtomicU32,
}

impl Inner {
    fn submit(&self, groups: u32) {
        let mut enc = self.device.create_command_encoder(&Default::default());
        {
            let mut pass = enc.begin_compute_pass(&Default::default());
            pass.set_pipeline(&self.pipeline);
            pass.set_bind_group(0, &self.group, &[]);
            pass.dispatch_workgroups(groups, 1, 1);
        }
        self.queue.submit([enc.finish()]);
    }

    /// Times the probe pulse on the card as it is (idle: the pulse thread starts with the
    /// listener, before anyone speaks; a few short probes don't wake it) and sizes the pulse to
    /// take [`PULSE_US`].
    fn size_pulse(&self) {
        let mut best = f64::MAX;
        for _ in 0..5 {
            let t = Instant::now();
            self.submit(PROBE_GROUPS);
            if self.device.poll(wgpu::PollType::wait_indefinitely()).is_err() {
                return;
            }
            best = best.min(t.elapsed().as_secs_f64() * 1e6);
        }
        let fit = PROBE_GROUPS as f64 * PULSE_US / best.max(1.0);
        if fit < 1024.0 {
            // Even the smallest pulse would take longer than the gap: too slow a card to keep
            // busy without getting in the way. No pulses.
            crate::logs::append("speech", &format!("not keeping the card awake: probe {best:.0} µs"));
            return;
        }
        let groups = fit.min(65536.0) as u32;
        let groups = std::env::var("PANORAM_AWAKE_GROUPS").ok().and_then(|v| v.parse().ok()).unwrap_or(groups);
        crate::logs::append("speech", &format!("keeping the card awake: probe {best:.0} µs, pulses of {groups} groups"));
        self.groups.store(groups, Ordering::Relaxed);
    }
}

/// A handle to poke from any thread. Cheap to clone; the pulse thread ends when the last one goes.
#[derive(Clone)]
pub struct Awake(Arc<Inner>, std::thread::Thread);

impl Awake {
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue) -> Awake {
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("awake"),
            source: wgpu::ShaderSource::Wgsl(SHADER.into()),
        });
        let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("awake"),
            layout: None,
            module: &module,
            entry_point: Some("main"),
            compilation_options: Default::default(),
            cache: None,
        });
        let buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("awake"),
            size: 1024,
            usage: wgpu::BufferUsages::STORAGE,
            mapped_at_creation: false,
        });
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("awake"),
            layout: &pipeline.get_bind_group_layout(0),
            entries: &[wgpu::BindGroupEntry { binding: 0, resource: buf.as_entire_binding() }],
        });
        let inner = Arc::new(Inner {
            device: device.clone(),
            queue: queue.clone(),
            pipeline,
            group,
            start: Instant::now(),
            until: AtomicU64::new(0),
            busy: Arc::new(AtomicBool::new(false)),
            groups: AtomicU32::new(0),
        });
        let weak = Arc::downgrade(&inner);
        let thread = std::thread::Builder::new()
            .name("card-awake".into())
            .spawn(move || pulses(weak))
            .expect("start the card-awake thread")
            .thread()
            .clone();
        Awake(inner, thread)
    }

    /// Someone is speaking: keep the card awake for the next [`KEEP_MS`].
    pub fn poke(&self) {
        let now = self.0.start.elapsed().as_millis() as u64;
        let was = self.0.until.swap(now + KEEP_MS, Ordering::Relaxed);
        if was <= now {
            self.1.unpark();
        }
    }

    /// The real work is starting: stop the pulses, so it has the card to itself (the clock stays
    /// up for a while on its own).
    pub fn rest(&self) {
        self.0.until.store(0, Ordering::Relaxed);
    }
}

fn pulses(weak: Weak<Inner>) {
    // Sized once, when first needed (the pulse thread starts with the listener, before anyone
    // speaks, so this doesn't delay anything).
    if let Some(a) = weak.upgrade() {
        a.size_pulse();
    }
    loop {
        let Some(a) = weak.upgrade() else { return };
        let groups = a.groups.load(Ordering::Relaxed);
        let now = a.start.elapsed().as_millis() as u64;
        if groups == 0 || now >= a.until.load(Ordering::Relaxed) {
            // (groups == 0: not sized yet, or too slow a card; pokes are then ignored.)
            drop(a);
            // Woken by a poke; the timeout only lets the thread notice it is no longer needed.
            std::thread::park_timeout(Duration::from_secs(2));
            continue;
        }
        if !a.busy.swap(true, Ordering::AcqRel) {
            a.submit(groups);
            let busy = a.busy.clone();
            a.queue.on_submitted_work_done(move || busy.store(false, Ordering::Release));
        }
        let _ = a.device.poll(wgpu::PollType::Poll);
        drop(a);
        std::thread::sleep(Duration::from_millis(GAP_MS));
    }
}

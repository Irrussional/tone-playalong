//! A fake guitarist: Karplus-Strong plucked strings playing the chart, with optional timing
//! errors, skipped notes and wrong notes. Used by the offline tests and by `--simulate`
//! so the whole pipeline can be exercised without a guitar.
use crate::song::{midi_to_hz, Song};

pub struct Rng(u64);
impl Rng {
    pub fn new(seed: u64) -> Self {
        Rng(seed.max(1))
    }
    pub fn next_f32(&mut self) -> f32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 40) as f32 / (1u64 << 24) as f32
    }
    /// Uniform in [-1, 1).
    pub fn bipolar(&mut self) -> f32 {
        self.next_f32() * 2.0 - 1.0
    }
}

#[derive(Clone, Default)]
pub struct PerfOpts {
    /// Constant timing offset (ms, positive = late).
    pub offset_ms: f64,
    /// Uniform random timing error (± ms).
    pub jitter_ms: f64,
    /// Chart note indices not played.
    pub skip: Vec<usize>,
    /// Chart note indices played one semitone sharp.
    pub wrong: Vec<usize>,
    pub seed: u64,
}

/// (sample index from transport start, midi) for each played note.
pub fn perform(song: &Song, sr: f32, speed: f64, o: &PerfOpts) -> Vec<(u64, u8)> {
    let spb = song.sec_per_beat(speed);
    let mut rng = Rng::new(o.seed);
    let mut v = Vec::new();
    for (i, n) in song.notes.iter().enumerate() {
        let jitter = rng.bipolar() as f64 * o.jitter_ms;
        if o.skip.contains(&i) {
            continue;
        }
        let midi = song.midi(n) + if o.wrong.contains(&i) { 1 } else { 0 };
        let t = (n.beat + song.count_in_beats) * spb + (o.offset_ms + jitter) / 1000.0;
        v.push(((t * sr as f64).max(0.0) as u64, midi));
    }
    v
}

pub struct Pluck {
    buf: Vec<f32>,
    len: usize,
    pos: usize,
    rng: Rng,
    decay: f32,
    amp: f32,
}

impl Pluck {
    pub fn new(sr: f32) -> Self {
        Pluck { buf: vec![0.0; (sr / 30.0) as usize], len: 1, pos: 0, rng: Rng::new(7), decay: 0.996, amp: 0.0 }
    }
    pub fn trigger(&mut self, midi: u8, sr: f32, velocity: f32) {
        self.len = ((sr / midi_to_hz(midi as f32)).round() as usize).clamp(2, self.buf.len());
        for i in 0..self.len {
            self.buf[i] = self.rng.bipolar() * velocity;
        }
        self.pos = 0;
        self.amp = 1.0;
    }
    #[inline]
    pub fn next(&mut self) -> f32 {
        let i = self.pos;
        let j = (i + 1) % self.len;
        let y = self.buf[i];
        self.buf[i] = 0.5 * (self.buf[i] + self.buf[j]) * self.decay;
        self.pos = j;
        y * self.amp
    }
}

pub struct SimGuitar {
    events: Vec<(u64, u8)>,
    next: usize,
    pluck: Pluck,
    sr: f32,
    rng: Rng,
}

impl SimGuitar {
    pub fn new(events: Vec<(u64, u8)>, sr: f32) -> Self {
        SimGuitar { events, next: 0, pluck: Pluck::new(sr), sr, rng: Rng::new(99) }
    }
    /// Fill `out` with the guitar for transport samples `start..start+out.len()`.
    pub fn render(&mut self, start: u64, out: &mut [f32]) {
        for (k, o) in out.iter_mut().enumerate() {
            let t = start + k as u64;
            while self.next < self.events.len() && self.events[self.next].0 <= t {
                let v = 0.25 + 0.1 * self.rng.next_f32();
                self.pluck.trigger(self.events[self.next].1, self.sr, v);
                self.next += 1;
            }
            // Tiny hiss so the noise gate and detector see a realistic floor.
            *o = self.pluck.next() + 0.0005 * self.rng.bipolar();
        }
    }
}

/// The demo player used by `--simulate`, `--no-audio` and `--render`: decent but human
/// (±35 ms timing, two skipped notes, two wrong notes).
pub fn demo_player(song: &Song, sr: f32) -> Vec<(u64, u8)> {
    perform(song, sr, 1.0, &PerfOpts { jitter_ms: 35.0, skip: vec![12, 47], wrong: vec![30, 88], seed: 11, ..Default::default() })
}

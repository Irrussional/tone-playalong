//! The real-time part: tone switching by song position, metronome click, transport clock.
//! `Processor::process` is called from the audio output callback (or offline in tests).
use crate::song::Song;
use crate::synth::SimGuitar;
use crate::tone::ToneSwitcher;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU32, AtomicU64, AtomicUsize, Ordering::Relaxed};
use std::sync::Arc;
use std::time::Instant;

pub struct AF32(AtomicU32);
impl AF32 {
    pub fn new(v: f32) -> Self {
        AF32(AtomicU32::new(v.to_bits()))
    }
    pub fn get(&self) -> f32 {
        f32::from_bits(self.0.load(Relaxed))
    }
    pub fn set(&self, v: f32) {
        self.0.store(v.to_bits(), Relaxed)
    }
}

/// State shared between the audio thread, the analysis thread and the UI. Lock-free.
pub struct Shared {
    pub sr: f32,
    pub epoch: Instant,
    pub out_frames: AtomicU64,
    pub out_stamp_us: AtomicU64,
    pub in_frames: AtomicU64,
    pub playing: AtomicBool,
    pub play_req: AtomicBool,
    pub stop_req: AtomicBool,
    pub start_out: AtomicU64,
    pub start_in: AtomicU64,
    pub speed: AF32,
    pub play_speed: AF32,
    pub click_vol: AF32,
    pub monitor_vol: AF32,
    pub input_gain: AF32,
    /// -1 = follow the song; otherwise force this tone (auditioning).
    pub tone_override: AtomicI32,
    pub active_tone: AtomicUsize,
    pub in_peak: AF32,
    /// Driver-reported latencies (µs), measured from cpal callback timestamps.
    pub in_lat_us: AtomicU64,
    pub out_lat_us: AtomicU64,
    pub block: AtomicU64,
    /// User latency compensation for scoring (ms).
    pub latency_comp_ms: AF32,
}

impl Shared {
    pub fn new(sr: f32) -> Arc<Self> {
        Arc::new(Shared {
            sr,
            epoch: Instant::now(),
            out_frames: AtomicU64::new(0),
            out_stamp_us: AtomicU64::new(0),
            in_frames: AtomicU64::new(0),
            playing: AtomicBool::new(false),
            play_req: AtomicBool::new(false),
            stop_req: AtomicBool::new(false),
            start_out: AtomicU64::new(0),
            start_in: AtomicU64::new(0),
            speed: AF32::new(1.0),
            play_speed: AF32::new(1.0),
            click_vol: AF32::new(0.5),
            monitor_vol: AF32::new(0.8),
            input_gain: AF32::new(1.0),
            tone_override: AtomicI32::new(-1),
            active_tone: AtomicUsize::new(0),
            in_peak: AF32::new(0.0),
            in_lat_us: AtomicU64::new(0),
            out_lat_us: AtomicU64::new(0),
            block: AtomicU64::new(0),
            latency_comp_ms: AF32::new(0.0),
        })
    }

    /// Song beat at output frame `frames` (negative during count-in). None when stopped.
    pub fn beat_at_frame(&self, song: &Song, frames: f64) -> Option<f64> {
        if !self.playing.load(Relaxed) {
            return None;
        }
        let rel = frames - self.start_out.load(Relaxed) as f64;
        Some(rel / self.sr as f64 / song.sec_per_beat(self.play_speed.get() as f64) - song.count_in_beats)
    }

    /// Output frame position extrapolated to "now" for smooth scrolling.
    pub fn smooth_out_frames(&self) -> f64 {
        let f = self.out_frames.load(Relaxed) as f64;
        let stamp = self.out_stamp_us.load(Relaxed) as f64;
        let now = self.epoch.elapsed().as_micros() as f64;
        let ahead = ((now - stamp) * 1e-6).clamp(0.0, 0.05);
        f + ahead * self.sr as f64
    }
}

pub struct Processor {
    pub song: Arc<Song>,
    pub shared: Arc<Shared>,
    pub switcher: ToneSwitcher,
    pub sim: Option<SimGuitar>,
    sim_events: Option<Vec<(u64, u8)>>,
    sr: f32,
    last_click: i64,
    click_env: f32,
    click_phase: f32,
    click_freq: f32,
    click_decay: f32,
}

impl Processor {
    pub fn new(song: Arc<Song>, shared: Arc<Shared>, sim_events: Option<Vec<(u64, u8)>>) -> Self {
        let sr = shared.sr;
        Processor {
            switcher: ToneSwitcher::new(&song.tones, sr, 25.0),
            sim: None,
            sim_events,
            song,
            shared,
            sr,
            last_click: i64::MIN,
            click_env: 0.0,
            click_phase: 0.0,
            click_freq: 1000.0,
            click_decay: (-1.0 / (0.012 * sr)).exp(),
        }
    }

    pub fn is_simulated(&self) -> bool {
        self.sim_events.is_some()
    }

    /// `input`: dry mono guitar (overwritten with the simulated guitar in simulate mode).
    /// `output`: mono monitor signal (amp-simmed guitar + click).
    pub fn process(&mut self, input: &mut [f32], output: &mut [f32]) {
        let sh = &*self.shared;
        let frames0 = sh.out_frames.load(Relaxed);
        if sh.stop_req.swap(false, Relaxed) {
            sh.playing.store(false, Relaxed);
        }
        if sh.play_req.swap(false, Relaxed) && !sh.playing.load(Relaxed) {
            sh.start_out.store(frames0, Relaxed);
            sh.start_in.store(sh.in_frames.load(Relaxed), Relaxed);
            sh.play_speed.set(sh.speed.get());
            sh.playing.store(true, Relaxed);
            self.last_click = i64::MIN;
            if let Some(ev) = &self.sim_events {
                // Re-time the simulated player for the chosen practice speed.
                let scale = 1.0 / sh.play_speed.get() as f64;
                let ev = ev.iter().map(|&(s, m)| ((s as f64 * scale) as u64, m)).collect();
                self.sim = Some(SimGuitar::new(ev, self.sr));
            }
        }
        let playing = sh.playing.load(Relaxed);
        let start = sh.start_out.load(Relaxed);
        let spb = self.song.sec_per_beat(sh.play_speed.get() as f64);
        let beat_of = |f: u64| (f.saturating_sub(start)) as f64 / self.sr as f64 / spb - self.song.count_in_beats;

        if self.sim_events.is_some() {
            match (&mut self.sim, playing) {
                (Some(sim), true) => sim.render(frames0 - start, input),
                _ => input.iter_mut().for_each(|x| *x = 0.0),
            }
        }

        let ov = sh.tone_override.load(Relaxed);
        let tone = if ov >= 0 {
            ov as usize
        } else if playing {
            self.song.tone_at(beat_of(frames0))
        } else {
            0
        };
        self.switcher.select(tone);
        sh.active_tone.store(self.switcher.active(), Relaxed);

        let (gain, mon, cvol) = (sh.input_gain.get(), sh.monitor_vol.get(), sh.click_vol.get());
        let mut peak = 0f32;
        let per_bar = (self.song.beats_per_bar / self.song.click_every).round() as i64;
        for (i, (x, y)) in input.iter().zip(output.iter_mut()).enumerate() {
            peak = peak.max(x.abs());
            let mut out = self.switcher.process(*x * gain) * mon;
            if playing {
                let b = beat_of(frames0 + i as u64) + self.song.count_in_beats;
                let idx = (b / self.song.click_every).floor() as i64;
                if idx != self.last_click {
                    self.last_click = idx;
                    self.click_env = 1.0;
                    self.click_phase = 0.0;
                    self.click_freq = if idx.rem_euclid(per_bar) == 0 { 1760.0 } else { 1100.0 };
                }
            }
            if self.click_env > 1e-4 {
                out += (self.click_phase * std::f32::consts::TAU).sin() * self.click_env * cvol;
                self.click_phase = (self.click_phase + self.click_freq / self.sr).fract();
                self.click_env *= self.click_decay;
            }
            *y = out.clamp(-1.0, 1.0);
        }
        sh.in_peak.set(peak.max(sh.in_peak.get() * 0.9));

        let frames1 = frames0 + output.len() as u64;
        if playing && beat_of(frames1) > self.song.end_beat() + self.song.beats_per_bar {
            sh.playing.store(false, Relaxed);
        }
        sh.out_frames.store(frames1, Relaxed);
        sh.out_stamp_us.store(sh.epoch.elapsed().as_micros() as u64, Relaxed);
    }
}

/// Converts an input-sample onset to song seconds (0 = beat 0), minus the user's latency offset.
pub fn input_sample_to_song_sec(song: &Song, sh: &Shared, sample: u64, latency_ms: f64) -> f64 {
    let rel = sample as f64 - sh.start_in.load(Relaxed) as f64;
    rel / sh.sr as f64 - song.count_in_beats * song.sec_per_beat(sh.play_speed.get() as f64) - latency_ms / 1000.0
}

/// Chart notes as (song seconds, midi) at a practice speed, for the scorer.
pub fn chart_times(song: &Song, speed: f64) -> Vec<(f64, u8)> {
    let spb = song.sec_per_beat(speed);
    song.notes.iter().map(|n| (n.beat * spb, song.midi(n))).collect()
}

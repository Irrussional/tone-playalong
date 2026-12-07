//! Note detection on the dry guitar signal: energy-rise onsets + YIN pitch.
//! A note event is stamped at its onset and emitted once the pitch is stable (about 40-60 ms later),
//! so the score knows *when* the string was picked, not when we became sure of the pitch.
use crate::song::hz_to_midi;

#[derive(Clone, Copy, Debug)]
pub struct NoteEvent {
    /// Input sample index of the onset.
    pub sample: u64,
    pub midi: u8,
    pub hz: f32,
}

pub struct Analyzer {
    sr: f32,
    hist: Vec<f32>,
    n: usize,
    hop: usize,
    since_hop: usize,
    consumed: u64,
    w: usize,
    min_tau: usize,
    max_tau: usize,
    d: Vec<f32>,
    hop_rms: Vec<f32>,
    pub gate_rms: f32,
    refractory: u64,
    last_onset: Option<u64>,
    pending: Option<Pending>,
    /// Most recent pitch estimate (Hz), for display.
    pub last_hz: Option<f32>,
    pub last_rms: f32,
}

struct Pending {
    onset: u64,
    prev_midi: Option<u8>,
    deadline: u64,
}

impl Analyzer {
    pub fn new(sr: f32) -> Self {
        let n = (sr * 0.0427) as usize; // 2048 @ 48 kHz
        let max_tau = (sr / 58.0) as usize; // lowest note ~58 Hz: covers drop C# (69 Hz) and drop B (62 Hz)
        Analyzer {
            sr,
            hist: Vec::with_capacity(n * 2),
            n,
            hop: (sr / 187.5) as usize, // 256 @ 48 kHz
            since_hop: 0,
            consumed: 0,
            w: n - max_tau,
            min_tau: (sr / 1400.0) as usize,
            max_tau,
            d: vec![0.0; max_tau + 2],
            hop_rms: Vec::new(),
            gate_rms: 0.004,
            refractory: (sr * 0.06) as u64,
            last_onset: None,
            pending: None,
            last_hz: None,
            last_rms: 0.0,
        }
    }

    pub fn push(&mut self, samples: &[f32], out: &mut Vec<NoteEvent>) {
        for &x in samples {
            self.hist.push(x);
            self.consumed += 1;
            self.since_hop += 1;
            if self.since_hop == self.hop {
                self.since_hop = 0;
                if self.hist.len() > self.n {
                    let extra = self.hist.len() - self.n;
                    self.hist.drain(..extra);
                }
                self.analyse_hop(out);
            }
        }
    }

    fn analyse_hop(&mut self, out: &mut Vec<NoteEvent>) {
        let now = self.consumed;
        let hop = &self.hist[self.hist.len().saturating_sub(self.hop)..];
        let rms = (hop.iter().map(|x| x * x).sum::<f32>() / hop.len() as f32).sqrt();
        self.last_rms = rms;
        self.hop_rms.push(rms);
        if self.hop_rms.len() > 6 {
            self.hop_rms.remove(0);
        }

        // Onset: this hop is clearly louder than the quietest of the previous few hops.
        let k = self.hop_rms.len();
        if k >= 4 && rms > self.gate_rms {
            let reference = self.hop_rms[..k - 1].iter().rev().take(4).cloned().fold(f32::MAX, f32::min);
            let ok_gap = self.last_onset.map_or(true, |o| now - o >= self.refractory);
            if rms > 1.8 * reference.max(self.gate_rms * 0.25) && ok_gap {
                let onset = now - self.hop as u64 + self.locate_in_hop() as u64;
                self.last_onset = Some(onset);
                self.pending = Some(Pending { onset, prev_midi: None, deadline: onset + (self.sr * 0.15) as u64 });
            }
        }

        let hz = if self.hist.len() >= self.n && rms > self.gate_rms * 0.5 { self.yin() } else { None };
        self.last_hz = hz;

        if let Some(p) = &mut self.pending {
            // Wait until the analysis window is mostly after the onset, then need two agreeing frames.
            if now >= p.onset + (self.n as u64 * 3 / 4) {
                let m = hz.map(|f| hz_to_midi(f).round() as u8);
                if let (Some(m), Some(pm)) = (m, p.prev_midi) {
                    if m == pm {
                        out.push(NoteEvent { sample: p.onset, midi: m, hz: hz.unwrap() });
                        self.pending = None;
                        return;
                    }
                }
                p.prev_midi = m;
            }
            if now > p.deadline {
                self.pending = None;
            }
        }
    }

    /// Position inside the newest hop where the signal first gets loud (refines onset time).
    fn locate_in_hop(&self) -> usize {
        let hop = &self.hist[self.hist.len() - self.hop..];
        let peak = hop.iter().fold(0f32, |m, x| m.max(x.abs()));
        hop.iter().position(|x| x.abs() > 0.3 * peak).unwrap_or(0)
    }

    /// YIN (de Cheveigné & Kawahara 2002) on the newest `n` samples.
    fn yin(&mut self) -> Option<f32> {
        let x = &self.hist[self.hist.len() - self.n..];
        let w = self.w;
        for tau in 1..=self.max_tau {
            let mut s = 0.0f32;
            for j in 0..w {
                let diff = x[j] - x[j + tau];
                s += diff * diff;
            }
            self.d[tau] = s;
        }
        // Cumulative mean normalised difference.
        self.d[0] = 1.0;
        let mut run = 0.0;
        for tau in 1..=self.max_tau {
            run += self.d[tau];
            self.d[tau] = if run > 0.0 { self.d[tau] * tau as f32 / run } else { 1.0 };
        }
        let mut tau = self.min_tau;
        while tau < self.max_tau {
            if self.d[tau] < 0.15 {
                while tau + 1 < self.max_tau && self.d[tau + 1] < self.d[tau] {
                    tau += 1;
                }
                // Parabolic interpolation around the minimum.
                let (a, b, c) = (self.d[tau - 1], self.d[tau], self.d[tau + 1]);
                let den = a + c - 2.0 * b;
                let shift = if den.abs() > 1e-9 { 0.5 * (a - c) / den } else { 0.0 };
                return Some(self.sr / (tau as f32 + shift));
            }
            tau += 1;
        }
        None
    }
}

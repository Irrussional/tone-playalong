//! A small amp simulator: gate -> pre-EQ -> saturation -> tone stack -> cabinet -> delay.
//! Every song tone is one `AmpChain`; `ToneSwitcher` crossfades between them at section changes.
//! No allocation happens after construction, so this runs inside the audio callback.
use crate::song::ToneDef;
use std::f32::consts::PI;

fn db(x: f32) -> f32 {
    10f32.powf(x / 20.0)
}

/// RBJ biquad, transposed direct form II.
#[derive(Clone, Copy, Default)]
pub struct Biquad {
    b0: f32,
    b1: f32,
    b2: f32,
    a1: f32,
    a2: f32,
    z1: f32,
    z2: f32,
}

pub enum Kind {
    LowPass,
    HighPass,
    Peak(f32),
    LowShelf(f32),
    HighShelf(f32),
}

impl Biquad {
    pub fn new(kind: Kind, f: f32, q: f32, sr: f32) -> Self {
        let w = 2.0 * PI * f / sr;
        let (s, c) = w.sin_cos();
        let alpha = s / (2.0 * q);
        let (b0, b1, b2, a0, a1, a2) = match kind {
            Kind::LowPass => ((1.0 - c) / 2.0, 1.0 - c, (1.0 - c) / 2.0, 1.0 + alpha, -2.0 * c, 1.0 - alpha),
            Kind::HighPass => ((1.0 + c) / 2.0, -(1.0 + c), (1.0 + c) / 2.0, 1.0 + alpha, -2.0 * c, 1.0 - alpha),
            Kind::Peak(g) => {
                let a = db(g / 2.0);
                (1.0 + alpha * a, -2.0 * c, 1.0 - alpha * a, 1.0 + alpha / a, -2.0 * c, 1.0 - alpha / a)
            }
            Kind::LowShelf(g) | Kind::HighShelf(g) => {
                let a = db(g / 2.0);
                let sq = 2.0 * a.sqrt() * alpha;
                let sign = if matches!(kind, Kind::LowShelf(_)) { 1.0 } else { -1.0 };
                // sign flips the cos terms between low and high shelf.
                let (ap, am) = (a + 1.0, a - 1.0);
                (
                    a * (ap - sign * am * c + sq),
                    sign * 2.0 * a * (am - sign * ap * c),
                    a * (ap - sign * am * c - sq),
                    ap + sign * am * c + sq,
                    -sign * 2.0 * (am + sign * ap * c),
                    ap + sign * am * c - sq,
                )
            }
        };
        Biquad { b0: b0 / a0, b1: b1 / a0, b2: b2 / a0, a1: a1 / a0, a2: a2 / a0, z1: 0.0, z2: 0.0 }
    }
    #[inline]
    pub fn run(&mut self, x: f32) -> f32 {
        let y = self.b0 * x + self.z1;
        self.z1 = self.b1 * x - self.a1 * y + self.z2;
        self.z2 = self.b2 * x - self.a2 * y;
        y
    }
    pub fn reset(&mut self) {
        self.z1 = 0.0;
        self.z2 = 0.0;
    }
}

pub struct AmpChain {
    in_gain: f32,
    drive: f32,
    sat_norm: f32,
    gate_thr: f32,
    gate_env: f32,
    gate_gain: f32,
    env_att: f32,
    env_rel: f32,
    gate_open: f32,
    gate_close: f32,
    pre: [Biquad; 2],
    stack: [Biquad; 3],
    cab: [Biquad; 4],
    delay: Vec<f32>,
    delay_len: usize,
    delay_pos: usize,
    delay_mix: f32,
    delay_fb: f32,
    level: f32,
}

impl AmpChain {
    pub fn new(t: &ToneDef, sr: f32) -> Self {
        let coef = |ms: f32| (-1.0 / (ms * 0.001 * sr)).exp();
        let drive = 1.0 + 60.0 * t.drive * t.drive;
        AmpChain {
            in_gain: db(t.input_gain_db),
            drive,
            sat_norm: 1.0 / drive.sqrt(),
            gate_thr: db(t.gate_db),
            gate_env: 0.0,
            gate_gain: 1.0,
            env_att: coef(1.0),
            env_rel: coef(60.0),
            gate_open: coef(2.0),
            gate_close: coef(80.0),
            pre: [
                // Tighten the low end before clipping and push the mids (tube-screamer style).
                Biquad::new(Kind::HighPass, 70.0 + 80.0 * t.drive, 0.7, sr),
                Biquad::new(Kind::Peak(6.0 * t.drive), 750.0, 0.8, sr),
            ],
            stack: [
                Biquad::new(Kind::LowShelf(t.bass_db), 120.0, 0.7, sr),
                Biquad::new(Kind::Peak(t.mid_db), 800.0, 0.9, sr),
                Biquad::new(Kind::HighShelf(t.treble_db), 3000.0, 0.7, sr),
            ],
            cab: [
                // Rough 4x12 cabinet: no deep lows, resonance bump, no fizz above ~5 kHz.
                Biquad::new(Kind::HighPass, 85.0, 0.8, sr),
                Biquad::new(Kind::Peak(3.0), 110.0, 1.5, sr),
                Biquad::new(Kind::LowPass, 5200.0, 0.8, sr),
                Biquad::new(Kind::LowPass, 6500.0, 0.6, sr),
            ],
            delay: vec![0.0; sr as usize + 1],
            delay_len: ((t.delay_ms * 0.001 * sr) as usize).clamp(1, sr as usize),
            delay_pos: 0,
            delay_mix: t.delay_mix,
            delay_fb: t.delay_feedback,
            level: db(t.level_db),
        }
    }

    /// Clears filter and delay memory so a tone that was idle starts from silence.
    pub fn reset(&mut self) {
        for b in self.pre.iter_mut().chain(self.stack.iter_mut()).chain(self.cab.iter_mut()) {
            b.reset();
        }
        self.delay.iter_mut().for_each(|x| *x = 0.0);
        self.gate_env = 0.0;
        self.gate_gain = 1.0;
    }

    #[inline]
    pub fn process(&mut self, x: f32) -> f32 {
        // Noise gate keyed on the dry input.
        let a = x.abs();
        let c = if a > self.gate_env { self.env_att } else { self.env_rel };
        self.gate_env = a + c * (self.gate_env - a);
        let target = if self.gate_env > self.gate_thr { 1.0 } else { 0.0 };
        let gc = if target > self.gate_gain { self.gate_open } else { self.gate_close };
        self.gate_gain = target + gc * (self.gate_gain - target);

        let mut y = x * self.in_gain * self.gate_gain;
        for b in &mut self.pre {
            y = b.run(y);
        }
        // Slightly asymmetric soft clip (even harmonics), level-normalised by drive.
        let d = self.drive;
        y = ((d * y + 0.1).tanh() - 0.1f32.tanh()) * self.sat_norm;
        for b in &mut self.stack {
            y = b.run(y);
        }
        for b in &mut self.cab {
            y = b.run(y);
        }
        if self.delay_mix > 0.0 {
            let r = (self.delay_pos + self.delay.len() - self.delay_len) % self.delay.len();
            let echo = self.delay[r];
            self.delay[self.delay_pos] = y + echo * self.delay_fb;
            self.delay_pos = (self.delay_pos + 1) % self.delay.len();
            y += echo * self.delay_mix;
        }
        (y * self.level).clamp(-1.0, 1.0)
    }
}

/// Holds one chain per song tone and equal-power crossfades when the active tone changes.
pub struct ToneSwitcher {
    chains: Vec<AmpChain>,
    active: usize,
    prev: Option<usize>,
    pos: usize,
    len: usize,
}

impl ToneSwitcher {
    pub fn new(tones: &[ToneDef], sr: f32, xfade_ms: f32) -> Self {
        ToneSwitcher {
            chains: tones.iter().map(|t| AmpChain::new(t, sr)).collect(),
            active: 0,
            prev: None,
            pos: 0,
            len: ((xfade_ms * 0.001 * sr) as usize).max(1),
        }
    }
    pub fn active(&self) -> usize {
        self.active
    }
    pub fn select(&mut self, idx: usize) {
        if idx == self.active || idx >= self.chains.len() {
            return;
        }
        self.chains[idx].reset();
        self.prev = Some(self.active);
        self.active = idx;
        self.pos = 0;
    }
    #[inline]
    pub fn process(&mut self, x: f32) -> f32 {
        let a = self.chains[self.active].process(x);
        match self.prev {
            None => a,
            Some(p) => {
                let b = self.chains[p].process(x);
                let t = self.pos as f32 / self.len as f32 * (PI / 2.0);
                self.pos += 1;
                if self.pos >= self.len {
                    self.prev = None;
                }
                a * t.sin() + b * t.cos()
            }
        }
    }
}

//! Moves guitar samples from the input device clock to the output device clock.
//! Needed when input and output are different devices (USB interface in, PC speakers out) or run
//! at different sample rates. Linear interpolation, with a slow controller that keeps the queue
//! between the two callbacks near a target so latency neither grows nor runs dry.

pub struct Resampler {
    nominal: f64,
    t: f64,
    s0: f32,
    s1: f32,
    pub target_fill: f64,
    /// Smoothed queue fill, for the controller and for display.
    pub avg_fill: f64,
    pub underruns: u64,
}

impl Resampler {
    pub fn new(in_sr: f64, out_sr: f64, target_fill: usize) -> Self {
        Resampler { nominal: in_sr / out_sr, t: 0.0, s0: 0.0, s1: 0.0, target_fill: target_fill as f64, avg_fill: target_fill as f64, underruns: 0 }
    }

    /// Fill `out` (output-rate samples). `fill` = samples waiting in the queue now;
    /// `next` pops one input-rate sample (None = queue empty).
    pub fn pull(&mut self, out: &mut [f32], fill: usize, mut next: impl FnMut() -> Option<f32>) {
        self.avg_fill += 0.05 * (fill as f64 - self.avg_fill);
        let err = (self.avg_fill - self.target_fill) / self.target_fill.max(16.0);
        // ±0.2 % speed trim at most (≈3.5 cents, inaudible) to drain or refill the queue.
        let step = self.nominal * (1.0 + (err * 0.002).clamp(-0.002, 0.002));
        for y in out.iter_mut() {
            while self.t >= 1.0 {
                self.s0 = self.s1;
                self.s1 = match next() {
                    Some(v) => v,
                    None => {
                        self.underruns += 1;
                        self.s1 * 0.95 // fade instead of a hard click on underrun
                    }
                };
                self.t -= 1.0;
            }
            *y = self.s0 + (self.s1 - self.s0) * self.t as f32;
            self.t += step;
        }
    }
}

/// Queue level (input samples, measured just before the output pulls) that never runs dry:
/// one output block's worth of input, plus one input block (it may arrive just after), plus margin.
pub fn target_fill(in_block: usize, out_block: usize, in_sr: f64, out_sr: f64) -> usize {
    in_block + (out_block as f64 * in_sr / out_sr).ceil() as usize + 32
}

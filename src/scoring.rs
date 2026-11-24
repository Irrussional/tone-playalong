//! Matches detected notes against the chart. Times are seconds of song time (0 = beat 0) at the
//! practice speed in use, already corrected for the user's latency offset.

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Judgement {
    Pending,
    Perfect,
    Good,
    Ok,
    Miss,
}

#[derive(Clone, Debug)]
pub struct ChartNote {
    pub time: f64,
    pub midi: u8,
    pub judgement: Judgement,
    /// Played time minus chart time (s), if hit.
    pub offset: Option<f64>,
}

pub struct Scorer {
    pub notes: Vec<ChartNote>,
    pub perfect_s: f64,
    pub good_s: f64,
    pub window_s: f64,
    pub wrong: u32,
    pub extra: u32,
}

#[derive(Debug, Default, Clone, Copy)]
pub struct Stats {
    pub perfect: u32,
    pub good: u32,
    pub ok: u32,
    pub miss: u32,
    pub wrong: u32,
    pub extra: u32,
    pub judged: u32,
    pub mean_offset_ms: Option<f64>,
}

impl Stats {
    pub fn accuracy(&self) -> f64 {
        if self.judged == 0 {
            return 0.0;
        }
        (self.perfect as f64 + 0.75 * self.good as f64 + 0.4 * self.ok as f64) / self.judged as f64
    }
}

impl Scorer {
    pub fn new(times_and_midi: impl IntoIterator<Item = (f64, u8)>) -> Self {
        Scorer {
            notes: times_and_midi
                .into_iter()
                .map(|(time, midi)| ChartNote { time, midi, judgement: Judgement::Pending, offset: None })
                .collect(),
            perfect_s: 0.04,
            good_s: 0.08,
            window_s: 0.14,
            wrong: 0,
            extra: 0,
        }
    }

    /// A note was played at `t` with pitch `midi`.
    pub fn on_note(&mut self, t: f64, midi: u8) {
        let w = self.window_s;
        let best = self
            .notes
            .iter()
            .enumerate()
            .filter(|(_, n)| n.judgement == Judgement::Pending && n.midi == midi && (n.time - t).abs() <= w)
            .min_by(|a, b| (a.1.time - t).abs().total_cmp(&(b.1.time - t).abs()))
            .map(|(i, _)| i);
        match best {
            Some(i) => {
                let n = &mut self.notes[i];
                let off = t - n.time;
                n.offset = Some(off);
                n.judgement = if off.abs() <= self.perfect_s {
                    Judgement::Perfect
                } else if off.abs() <= self.good_s {
                    Judgement::Good
                } else {
                    Judgement::Ok
                };
            }
            None => {
                let near = self.notes.iter().any(|n| n.judgement == Judgement::Pending && (n.time - t).abs() <= w);
                if near {
                    self.wrong += 1
                } else {
                    self.extra += 1
                }
            }
        }
    }

    /// Everything older than the window that was not hit is a miss. Call with the current song time.
    pub fn advance(&mut self, now: f64) {
        for n in &mut self.notes {
            if n.judgement == Judgement::Pending && now > n.time + self.window_s {
                n.judgement = Judgement::Miss;
            }
        }
    }

    pub fn stats(&self) -> Stats {
        let mut s = Stats { wrong: self.wrong, extra: self.extra, ..Default::default() };
        let mut sum = 0.0;
        let mut k = 0;
        for n in &self.notes {
            match n.judgement {
                Judgement::Perfect => s.perfect += 1,
                Judgement::Good => s.good += 1,
                Judgement::Ok => s.ok += 1,
                Judgement::Miss => s.miss += 1,
                Judgement::Pending => continue,
            }
            s.judged += 1;
            if let Some(o) = n.offset {
                sum += o;
                k += 1;
            }
        }
        if k > 0 {
            s.mean_offset_ms = Some(sum / k as f64 * 1000.0);
        }
        s
    }
}

use serde::Deserialize;

/// One predefined tone. It ships inside the song file: picking the song loads its tones.
#[derive(Deserialize, Clone, Debug)]
pub struct ToneDef {
    pub id: String,
    pub name: String,
    pub color: String,
    pub input_gain_db: f32,
    /// 0 = clean, 1 = maximum saturation.
    pub drive: f32,
    pub bass_db: f32,
    pub mid_db: f32,
    pub treble_db: f32,
    pub gate_db: f32,
    pub delay_ms: f32,
    pub delay_mix: f32,
    pub delay_feedback: f32,
    pub level_db: f32,
}

#[derive(Deserialize, Clone, Debug)]
pub struct Section {
    pub name: String,
    pub start_beat: f64,
    pub tone: String,
    #[serde(skip)]
    pub tone_index: usize,
}

#[derive(Deserialize, Clone, Debug)]
pub struct Note {
    pub beat: f64,
    pub dur: f64,
    /// 1 = high E.
    pub string: u8,
    pub fret: u8,
}

#[derive(Deserialize, Clone, Debug)]
pub struct Song {
    pub title: String,
    pub composer: String,
    pub bpm: f64,
    pub beats_per_bar: f64,
    pub click_every: f64,
    pub count_in_beats: f64,
    /// MIDI note of each open string, string 1 first.
    pub tuning: Vec<u8>,
    pub tones: Vec<ToneDef>,
    pub sections: Vec<Section>,
    pub notes: Vec<Note>,
}

impl Song {
    pub fn from_json(text: &str) -> Result<Song, String> {
        let mut s: Song = serde_json::from_str(text).map_err(|e| e.to_string())?;
        for sec in &mut s.sections {
            sec.tone_index = s
                .tones
                .iter()
                .position(|t| t.id == sec.tone)
                .ok_or_else(|| format!("section '{}' uses unknown tone '{}'", sec.name, sec.tone))?;
        }
        if s.sections.is_empty() {
            return Err("song has no sections".into());
        }
        s.sections.sort_by(|a, b| a.start_beat.total_cmp(&b.start_beat));
        s.notes.sort_by(|a, b| a.beat.total_cmp(&b.beat));
        for n in &s.notes {
            if n.string == 0 || n.string as usize > s.tuning.len() {
                return Err(format!("note at beat {} is on string {}", n.beat, n.string));
            }
        }
        Ok(s)
    }

    pub fn midi(&self, n: &Note) -> u8 {
        self.tuning[n.string as usize - 1] + n.fret
    }

    /// Section in force at `beat` (the first section also covers the count-in).
    pub fn section_at(&self, beat: f64) -> usize {
        self.sections.iter().rposition(|s| s.start_beat <= beat).unwrap_or(0)
    }

    pub fn tone_at(&self, beat: f64) -> usize {
        self.sections[self.section_at(beat)].tone_index
    }

    pub fn end_beat(&self) -> f64 {
        self.notes.iter().map(|n| n.beat + n.dur).fold(0.0, f64::max)
    }

    /// Seconds per beat at a practice speed (1.0 = full tempo).
    pub fn sec_per_beat(&self, speed: f64) -> f64 {
        60.0 / (self.bpm * speed)
    }
}

pub fn midi_to_hz(m: f32) -> f32 {
    440.0 * 2f32.powf((m - 69.0) / 12.0)
}

pub fn hz_to_midi(f: f32) -> f32 {
    69.0 + 12.0 * (f / 440.0).log2()
}

pub fn note_name(m: u8) -> String {
    const N: [&str; 12] = ["C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B"];
    format!("{}{}", N[(m % 12) as usize], (m / 12) as i32 - 1)
}

//! Checks every bundled song file the same way the Für Elise pipeline tests do:
//! valid chart, playable by the note detector, tones switch per section, tone levels balanced.
use std::sync::atomic::Ordering::Relaxed;
use std::sync::Arc;
use tone_playalong::engine::*;
use tone_playalong::pitch::Analyzer;
use tone_playalong::scoring::Scorer;
use tone_playalong::song::*;
use tone_playalong::synth::*;
use tone_playalong::tone::*;

const SR: f32 = 48000.0;
const SONGS: [(&str, &str); 5] = [
    ("fur_elise", include_str!("../songs/fur_elise.json")),
    ("lp_papercut", include_str!("../songs/lp_papercut.json")),
    ("lp_with_you", include_str!("../songs/lp_with_you.json")),
    ("lp_by_myself", include_str!("../songs/lp_by_myself.json")),
    ("muse_plug_in_baby", include_str!("../songs/muse_plug_in_baby.json")),
];

fn load(text: &str) -> Arc<Song> {
    Arc::new(Song::from_json(text).unwrap())
}

#[test]
fn charts_are_valid() {
    for (name, text) in SONGS {
        let s = load(text);
        assert!(s.notes.windows(2).all(|w| w[0].beat + w[0].dur <= w[1].beat + 1e-9), "{name}: overlapping notes");
        for n in &s.notes {
            let m = s.midi(n);
            assert!((37..=88).contains(&m), "{name}: midi {m} outside detector range");
        }
        assert!(s.sections.windows(2).all(|w| w[0].tone_index != w[1].tone_index), "{name}: consecutive sections share a tone");
    }
}

/// Simulated perfect player through the whole app pipeline: every note Perfect, tones switch at
/// each section start.
#[test]
fn perfect_player_and_tone_switches() {
    for (name, text) in SONGS {
        let s = load(text);
        let sh = Shared::new(SR);
        let ev = perform(&s, SR, 1.0, &PerfOpts::default());
        let mut p = Processor::new(s.clone(), sh.clone(), Some(ev));
        let mut an = Analyzer::new(SR);
        let mut scorer = Scorer::new(chart_times(&s, 1.0));
        let (mut inp, mut outb) = (vec![0f32; 256], vec![0f32; 256]);
        let mut events = Vec::new();
        let mut tones = Vec::new();
        sh.play_req.store(true, Relaxed);
        let mut started = false;
        for _ in 0..(SR as usize * 120 / 256) {
            p.process(&mut inp, &mut outb);
            sh.in_frames.fetch_add(256, Relaxed);
            let playing = sh.playing.load(Relaxed);
            started |= playing;
            if started && !playing {
                break;
            }
            assert!(outb.iter().all(|x| x.is_finite() && x.abs() <= 1.0), "{name}: bad output sample");
            let t = sh.active_tone.load(Relaxed);
            if tones.last() != Some(&t) {
                tones.push(t);
            }
            events.clear();
            an.push(&inp, &mut events);
            for e in &events {
                scorer.on_note(input_sample_to_song_sec(&s, &sh, e.sample, 0.0), e.midi);
            }
            let now = (sh.out_frames.load(Relaxed) - sh.start_out.load(Relaxed)) as f64 / SR as f64
                - s.count_in_beats * s.sec_per_beat(1.0);
            scorer.advance(now - 0.2);
        }
        scorer.advance(1e9);
        let st = scorer.stats();
        println!("{name}: {} notes, {st:?}, tone order {tones:?}", s.notes.len());
        assert_eq!(st.perfect as usize, s.notes.len(), "{name}");
        assert_eq!(st.wrong + st.extra, 0, "{name}");
        let want: Vec<usize> = s.sections.iter().map(|x| x.tone_index).collect();
        assert_eq!(tones, want, "{name}");
    }
}

/// Each tone, fed that song's own simulated performance, should land near the Für Elise tones'
/// loudness, so switching songs or sections does not jump in volume.
#[test]
fn tone_levels_match_across_songs() {
    let rms = |v: &[f32]| (v.iter().map(|x| x * x).sum::<f32>() / v.len() as f32).sqrt();
    let mut all = Vec::new();
    for (name, text) in SONGS {
        let s = load(text);
        let ev = perform(&s, SR, 1.0, &PerfOpts::default());
        let mut g = SimGuitar::new(ev, SR);
        let mut dry = vec![0f32; SR as usize * 10];
        g.render(SR as u64 * 2, &mut dry);
        for t in &s.tones {
            let mut c = AmpChain::new(t, SR);
            let y: Vec<f32> = dry.iter().map(|&x| c.process(x)).collect();
            let l = 20.0 * rms(&y).log10();
            let peak = y.iter().fold(0f32, |m, x| m.max(x.abs()));
            println!("{name:<14} {:<28} {l:6.1} dBFS rms, peak {peak:.2}", t.name);
            assert!(peak < 0.99, "{name} {}: output hits the clamp", t.name);
            all.push(l);
        }
    }
    let spread = all.iter().cloned().fold(f32::MIN, f32::max) - all.iter().cloned().fold(f32::MAX, f32::min);
    println!("spread {spread:.1} dB");
    assert!(spread < 6.0);
}

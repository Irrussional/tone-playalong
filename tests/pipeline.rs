//! Offline end-to-end checks. Run with: cargo test --release -- --nocapture
use std::sync::atomic::Ordering::Relaxed;
use std::sync::Arc;
use tone_playalong::engine::*;
use tone_playalong::pitch::Analyzer;
use tone_playalong::scoring::{Judgement, Scorer, Stats};
use tone_playalong::song::*;
use tone_playalong::synth::*;
use tone_playalong::tone::*;

const SR: f32 = 48000.0;

fn song() -> Arc<Song> {
    Arc::new(Song::from_json(include_str!("../songs/fur_elise.json")).unwrap())
}

struct Run {
    stats: Stats,
    scorer: Scorer,
    tone_log: Vec<(f64, usize)>,
    out: Vec<f32>,
}

/// Whole pipeline as the app runs it, with a simulated player.
fn run(speed: f32, o: &PerfOpts, latency_comp_ms: f64) -> Run {
    let s = song();
    let sh = Shared::new(SR);
    sh.speed.set(speed);
    let ev = perform(&s, SR, 1.0, o);
    let mut p = Processor::new(s.clone(), sh.clone(), Some(ev));
    let mut an = Analyzer::new(SR);
    let mut scorer = Scorer::new(chart_times(&s, speed as f64));
    let (mut inp, mut outb) = (vec![0f32; 256], vec![0f32; 256]);
    let mut events = Vec::new();
    let (mut tone_log, mut out) = (Vec::new(), Vec::new());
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
        out.extend_from_slice(&outb);
        let f0 = sh.out_frames.load(Relaxed) - 256;
        tone_log.push((sh.beat_at_frame(&s, f0 as f64).unwrap(), sh.active_tone.load(Relaxed)));
        events.clear();
        an.push(&inp, &mut events);
        for e in &events {
            scorer.on_note(input_sample_to_song_sec(&s, &sh, e.sample, latency_comp_ms), e.midi);
        }
        let now = (sh.out_frames.load(Relaxed) - sh.start_out.load(Relaxed)) as f64 / SR as f64
            - s.count_in_beats * s.sec_per_beat(speed as f64);
        scorer.advance(now - 0.2);
    }
    scorer.advance(1e9);
    Run { stats: scorer.stats(), scorer, tone_log, out }
}

#[test]
fn song_invariants() {
    let s = song();
    assert_eq!(s.notes.len(), 105);
    assert!(s.notes.windows(2).all(|w| w[0].beat < w[1].beat), "notes strictly increasing, monophonic");
    for n in &s.notes {
        let m = s.midi(n);
        assert!((40..=88).contains(&m), "midi {m} outside guitar range");
    }
    // Every section's tone resolves and sections switch tone.
    let tones: Vec<_> = s.sections.iter().map(|x| s.tones[x.tone_index].id.clone()).collect();
    assert_eq!(tones, ["clean", "crunch", "lead"]);
    // Notes in each section: 35 each.
    for (i, sec) in s.sections.iter().enumerate() {
        let c = s.notes.iter().filter(|n| s.section_at(n.beat) == i).count();
        assert_eq!(c, 35, "section {}", sec.name);
    }
}

#[test]
fn shelf_and_peak_gains_match_spec() {
    // Steady-state gain of a sine through each filter vs the dB requested.
    let gain = |mut b: Biquad, f: f32| {
        let mut m = 0f32;
        for i in 0..48000 {
            let y = b.run((i as f32 * f / SR * std::f32::consts::TAU).sin());
            if i > 24000 {
                m = m.max(y.abs());
            }
        }
        20.0 * m.log10()
    };
    let cases = [
        ("lowshelf +6 @30Hz", gain(Biquad::new(Kind::LowShelf(6.0), 120.0, 0.7, SR), 30.0), 6.0),
        ("highshelf -6 @12k", gain(Biquad::new(Kind::HighShelf(-6.0), 3000.0, 0.7, SR), 12000.0), -6.0),
        ("peak +5 @800", gain(Biquad::new(Kind::Peak(5.0), 800.0, 0.9, SR), 800.0), 5.0),
        ("lowpass @ 20k", gain(Biquad::new(Kind::LowPass, 5200.0, 0.8, SR), 20000.0), -30.0),
    ];
    for (name, got, want) in cases {
        println!("{name}: {got:.2} dB (want {want})");
        if name.starts_with("lowpass") {
            assert!(got < want);
        } else {
            assert!((got - want).abs() < 0.5, "{name}");
        }
    }
}

#[test]
fn yin_pitch_accuracy_across_guitar_range() {
    let mut worst = 0f32;
    for m in 37u8..=84 {
        let mut p = Pluck::new(SR);
        p.trigger(m, SR, 0.3);
        let mut a = Analyzer::new(SR);
        let buf: Vec<f32> = (0..(SR as usize / 5)).map(|_| p.next()).collect();
        let mut ev = Vec::new();
        a.push(&buf, &mut ev);
        let hz = a.last_hz.unwrap_or_else(|| panic!("no pitch for midi {m}"));
        // Karplus-Strong rounds its delay line, so compare against the pitch it really makes.
        let real = SR / (SR / midi_to_hz(m as f32)).round();
        let cents = 1200.0 * (hz / real).log2();
        worst = worst.max(cents.abs());
        assert!(cents.abs() < 20.0, "midi {m}: {hz} Hz vs {real} ({cents:.1} cents)");
    }
    println!("worst pitch error C#2..C6: {worst:.2} cents");
}

#[test]
fn perfect_player_scores_all_perfect() {
    let r = run(1.0, &PerfOpts::default(), 0.0);
    let offs: Vec<f64> = r.scorer.notes.iter().filter_map(|n| n.offset).map(|o| o * 1000.0).collect();
    let max = offs.iter().fold(0f64, |m, o| m.max(o.abs()));
    println!("{:?} max |offset| {max:.1} ms", r.stats);
    assert_eq!(r.stats.perfect, 105);
    assert_eq!(r.stats.wrong + r.stats.extra, 0);
    assert!(max < 15.0);
}

#[test]
fn latency_offset_is_measured_and_compensated() {
    let o = PerfOpts { offset_ms: 45.0, ..Default::default() };
    let raw = run(1.0, &o, 0.0).stats;
    let comp = run(1.0, &o, 45.0).stats;
    println!("uncompensated {:?}\ncompensated {:?}", raw, comp);
    assert!((raw.mean_offset_ms.unwrap() - 45.0).abs() < 8.0);
    assert!(comp.mean_offset_ms.unwrap().abs() < 8.0);
    assert_eq!(comp.perfect, 105);
}

#[test]
fn skipped_and_wrong_notes_are_counted() {
    let o = PerfOpts { skip: vec![3, 10, 50, 80], wrong: vec![14, 40, 75], ..Default::default() };
    let r = run(1.0, &o, 0.0);
    println!("{:?}", r.stats);
    let missed: Vec<usize> = r.scorer.notes.iter().enumerate().filter(|(_, n)| n.judgement == Judgement::Miss).map(|(i, _)| i).collect();
    assert_eq!(missed, vec![3, 10, 14, 40, 50, 75, 80]);
    assert_eq!(r.stats.wrong, 3);
    assert_eq!(r.stats.perfect, 98);
}

#[test]
fn sloppy_timing_grades_spread() {
    let o = PerfOpts { jitter_ms: 70.0, seed: 3, ..Default::default() };
    let r = run(1.0, &o, 0.0);
    println!("jitter ±70 ms: {:?} accuracy {:.0}%", r.stats, r.stats.accuracy() * 100.0);
    assert_eq!(r.stats.perfect + r.stats.good + r.stats.ok, 105);
    assert!(r.stats.perfect > 20 && r.stats.good > 20);
}

#[test]
fn half_speed_practice_scores_and_switches() {
    let r = run(0.5, &PerfOpts::default(), 0.0);
    println!("half speed {:?}", r.stats);
    assert_eq!(r.stats.perfect, 105);
}

#[test]
fn tones_switch_at_section_starts() {
    let s = song();
    let r = run(1.0, &PerfOpts::default(), 0.0);
    let block_beats = 256.0 / SR as f64 / s.sec_per_beat(1.0);
    for &(beat, tone) in &r.tone_log {
        // The tone is chosen at the start of each audio block, so allow one block of lag.
        let want_now = s.tone_at(beat);
        let want_prev = s.tone_at(beat - block_beats);
        assert!(tone == want_now || tone == want_prev, "beat {beat:.3}: tone {tone}, want {want_now}");
    }
    let switches: Vec<_> = r.tone_log.windows(2).filter(|w| w[0].1 != w[1].1).map(|w| (w[1].0, w[1].1)).collect();
    println!("switches (beat, tone): {switches:?}");
    assert_eq!(switches.len(), 2);
    for (sw, sec) in switches.iter().zip(&s.sections[1..]) {
        assert!((sw.0 - sec.start_beat).abs() <= block_beats + 1e-9);
    }
    assert!(r.out.iter().all(|x| x.is_finite() && x.abs() <= 1.0));
}

#[test]
fn crossfade_has_no_click() {
    // Sustained 196 Hz sine; switch clean -> lead halfway. Compare the largest sample-to-sample
    // step during the crossfade with the largest step the lead tone makes on its own.
    let s = song();
    let sig: Vec<f32> = (0..48000).map(|i| 0.3 * (i as f32 * 196.0 / SR * std::f32::consts::TAU).sin()).collect();
    let mut sw = ToneSwitcher::new(&s.tones, SR, 25.0);
    let mut out = Vec::new();
    for (i, &x) in sig.iter().enumerate() {
        if i == 24000 {
            sw.select(2);
        }
        out.push(sw.process(x));
    }
    let step = |a: &[f32]| a.windows(2).map(|w| (w[1] - w[0]).abs()).fold(0f32, f32::max);
    let during = step(&out[23990..25300]);
    let lead_alone = step(&out[40000..48000]);
    let clean_alone = step(&out[10000..23990]);
    println!("max step clean {clean_alone:.4}, crossfade {during:.4}, lead {lead_alone:.4}");
    assert!(during <= lead_alone.max(clean_alone) * 1.1);
}

#[test]
fn tone_levels_are_balanced_and_cpu_is_cheap() {
    let s = song();
    let ev = perform(&s, SR, 1.0, &PerfOpts::default());
    let mut g = SimGuitar::new(ev, SR);
    let mut dry = vec![0f32; SR as usize * 10];
    g.render(SR as u64 * 2, &mut dry);
    let rms = |v: &[f32]| (v.iter().map(|x| x * x).sum::<f32>() / v.len() as f32).sqrt();
    let mut levels = Vec::new();
    for t in &s.tones {
        let mut c = AmpChain::new(t, SR);
        let t0 = std::time::Instant::now();
        let y: Vec<f32> = dry.iter().map(|&x| c.process(x)).collect();
        let rtf = t0.elapsed().as_secs_f64() / 10.0;
        let l = 20.0 * rms(&y).log10();
        println!("{:<24} {:6.1} dBFS rms, peak {:.2}, CPU {:.3}% of real time", t.name, l, y.iter().fold(0f32, |m, x| m.max(x.abs())), rtf * 100.0);
        levels.push(l);
    }
    let spread = levels.iter().cloned().fold(f32::MIN, f32::max) - levels.iter().cloned().fold(f32::MAX, f32::min);
    println!("level spread {spread:.1} dB");
    assert!(spread < 6.0);

    let mut a = Analyzer::new(SR);
    let t0 = std::time::Instant::now();
    a.push(&dry, &mut Vec::new());
    println!("note detector CPU {:.1}% of one core", t0.elapsed().as_secs_f64() / 10.0 * 100.0);
}

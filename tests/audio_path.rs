//! Checks for the device-facing path that can be run without hardware.
//! Run with: cargo test --release --test audio_path -- --nocapture
use std::collections::VecDeque;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::Arc;
use tone_playalong::engine::{Processor, Shared};
use tone_playalong::resample::Resampler;
use tone_playalong::settings::Settings;
use tone_playalong::song::Song;

/// Two free-running device clocks: the input callback delivers `in_block` frames every
/// in_block/in_sr seconds (scaled by `drift`), the output callback pulls `out_block` frames.
/// Returns (output signal, max queue fill after warm-up, min fill after warm-up, underruns after warm-up).
fn two_clocks(in_sr: f64, in_block: usize, out_sr: f64, out_block: usize, drift: f64, secs: f64, f: f64) -> (Vec<f32>, usize, usize, u64) {
    let target = tone_playalong::resample::target_fill(in_block, out_block, in_sr, out_sr);
    let mut rs = Resampler::new(in_sr, out_sr, target);
    let mut q: VecDeque<f32> = VecDeque::new();
    let (mut t_in, mut t_out) = (0.0f64, 0.0f64);
    let (dt_in, dt_out) = (in_block as f64 / (in_sr * drift), out_block as f64 / out_sr);
    let mut n_in = 0u64;
    let mut out = Vec::new();
    let mut buf = vec![0f32; out_block];
    let (mut maxf, mut minf, mut under_warm) = (0usize, usize::MAX, 0u64);
    while t_out < secs {
        if t_in <= t_out {
            for _ in 0..in_block {
                q.push_back((0.3 * (n_in as f64 * f / in_sr * std::f64::consts::TAU).sin()) as f32);
                n_in += 1;
            }
            t_in += dt_in;
        } else {
            let fill = q.len();
            rs.pull(&mut buf, fill, || q.pop_front());
            out.extend_from_slice(&buf);
            t_out += dt_out;
            if t_out > 5.0 {
                maxf = maxf.max(q.len());
                minf = minf.min(q.len());
            } else {
                under_warm = rs.underruns;
            }
        }
    }
    (out, maxf, minf, rs.underruns - under_warm)
}

fn freq_by_zero_crossings(x: &[f32], sr: f64) -> f64 {
    let ups = x.windows(2).filter(|w| w[0] <= 0.0 && w[1] > 0.0).count();
    ups as f64 / (x.len() as f64 / sr)
}

#[test]
fn queue_stays_bounded_across_devices_and_rates() {
    let cases = [
        ("same device 48k, 128/128", 48000.0, 128, 48000.0, 128, 1.0),
        ("interface 48k/64 -> speakers 44.1k/441", 48000.0, 64, 44100.0, 441, 1.0001),
        ("interface 44.1k/256 -> speakers 48k/480", 44100.0, 256, 48000.0, 480, 0.9999),
        ("interface 96k/128 -> speakers 48k/480", 96000.0, 128, 48000.0, 480, 1.00005),
    ];
    for (name, isr, ib, osr, ob, drift) in cases {
        let (out, maxf, minf, under) = two_clocks(isr, ib, osr, ob, drift, 60.0, 1000.0);
        let tail = &out[out.len() - (osr as usize * 20)..];
        let f = freq_by_zero_crossings(tail, osr);
        let cents = 1200.0 * (f / 1000.0 * 1.0).log2();
        let lat_ms = maxf as f64 / isr * 1000.0;
        println!("{name:<42} queue {minf}..{maxf} samples (≤{lat_ms:.1} ms), underruns {under}, 1 kHz came out at {f:.2} Hz ({cents:+.2} cents)");
        assert_eq!(under, 0, "{name}: dropouts after warm-up");
        assert!(lat_ms < 25.0, "{name}: queue latency grew to {lat_ms} ms");
        assert!(cents.abs() < 5.0, "{name}: pitch off by {cents} cents");
    }
}

#[test]
fn settings_round_trip_and_survive_a_broken_file() {
    let dir = std::env::temp_dir().join(format!("tpa-test-{}", std::process::id()));
    let p = dir.join("sub/settings.json");
    let mut s = Settings::default();
    s.host = Some("Asio".into());
    s.input_device = Some("Focusrite USB ASIO".into());
    s.input_channel = 1;
    s.buffer = Some(64);
    s.monitor = false;
    s.save(&p).unwrap();
    assert_eq!(Settings::load(&p), s);
    std::fs::write(&p, "{ not json").unwrap();
    assert_eq!(Settings::load(&p), Settings::default());
    assert_eq!(Settings::load(&dir.join("missing.json")), Settings::default());
    // Old files missing newer fields still load (fields fall back to defaults).
    std::fs::write(&p, r#"{"input_channel": 1}"#).unwrap();
    assert_eq!(Settings::load(&p).input_channel, 1);
    std::fs::remove_dir_all(dir).ok();
}

fn song() -> Arc<Song> {
    Arc::new(Song::from_json(include_str!("../songs/fur_elise.json")).unwrap())
}

fn rms(x: &[f32]) -> f32 {
    (x.iter().map(|v| v * v).sum::<f32>() / x.len() as f32).sqrt()
}

#[test]
fn guitar_reaches_output_and_monitor_switch_works() {
    let sh = Shared::new(48000.0);
    let mut p = Processor::new(song(), sh.clone(), None);
    let mut inp: Vec<f32> = (0..4800).map(|i| 0.2 * (i as f32 * 196.0 / 48000.0 * std::f32::consts::TAU).sin()).collect();
    let mut out = vec![0f32; 4800];
    p.process(&mut inp, &mut out);
    let on = rms(&out[2400..]);
    sh.monitor.store(false, Relaxed);
    p.process(&mut inp, &mut out);
    let off = rms(&out[2400..]);
    println!("guitar at output: monitor on {:.1} dBFS, off {:.1} dBFS", 20.0 * on.log10(), 20.0 * off.max(1e-9).log10());
    assert!(on > 0.02);
    assert!(off < 1e-6);
}

#[test]
fn test_sound_is_a_440_hz_beep() {
    let sh = Shared::new(48000.0);
    let mut p = Processor::new(song(), sh.clone(), None);
    sh.test_tone.store(48000, Relaxed);
    let mut out = Vec::new();
    let (mut i, mut o) = (vec![0f32; 256], vec![0f32; 256]);
    for _ in 0..(48000 / 256 + 4) {
        p.process(&mut i, &mut o);
        out.extend_from_slice(&o);
    }
    // First beep: the first 0.25 s.
    let beep = &out[600..11400];
    let f = freq_by_zero_crossings(beep, 48000.0);
    println!("test sound: {f:.1} Hz, peak {:.2}, remaining after 1 s: {}", beep.iter().fold(0f32, |m, x| m.max(x.abs())), sh.test_tone.load(Relaxed));
    assert!((f - 440.0).abs() < 3.0);
    assert_eq!(sh.test_tone.load(Relaxed), 0);
    assert!(rms(&out[48000..]) < 1e-6, "beep stops");
}

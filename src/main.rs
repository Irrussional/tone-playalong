//! Desktop app: window (egui), audio devices (cpal), analysis thread. See README.md.
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, SizedSample};
use eframe::egui::{self, Align2, Color32, FontId, RichText, Sense, Stroke};
use std::sync::atomic::Ordering::Relaxed;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tone_playalong::engine::*;
use tone_playalong::pitch::Analyzer;
use tone_playalong::scoring::{Judgement, Scorer};
use tone_playalong::song::*;
use tone_playalong::synth::{perform, PerfOpts};

const DEFAULT_SONG: &str = include_str!("../songs/fur_elise.json");

#[derive(Default)]
struct Args {
    song: Option<String>,
    simulate: bool,
    render: Option<String>,
    list: bool,
    input: Option<String>,
    output: Option<String>,
    channel: usize,
    buffer: u32,
    asio: bool,
    no_audio: bool,
}

fn parse_args() -> Args {
    let mut a = Args { channel: 1, buffer: 128, ..Default::default() };
    let mut it = std::env::args().skip(1);
    while let Some(x) = it.next() {
        match x.as_str() {
            "--song" => a.song = it.next(),
            "--simulate" => a.simulate = true,
            "--no-audio" => {
                a.simulate = true;
                a.no_audio = true
            }
            "--render" => a.render = it.next(),
            "--list-devices" => a.list = true,
            "--input" => a.input = it.next(),
            "--output" => a.output = it.next(),
            "--channel" => a.channel = it.next().and_then(|v| v.parse().ok()).unwrap_or(1),
            "--buffer" => a.buffer = it.next().and_then(|v| v.parse().ok()).unwrap_or(128),
            "--asio" => a.asio = true,
            "-h" | "--help" => {
                println!(
                    "tone-playalong [--song file.json] [--simulate] [--no-audio] [--render out.wav] [--list-devices]\n  \
                     [--input NAME] [--output NAME] [--channel N] [--buffer FRAMES] [--asio]"
                );
                std::process::exit(0);
            }
            other => eprintln!("ignoring unknown argument {other}"),
        }
    }
    a
}

fn sim_player(song: &Song, sr: f32) -> Vec<(u64, u8)> {
    // A decent but human player: ±35 ms timing, a few slips.
    perform(song, sr, 1.0, &PerfOpts { jitter_ms: 35.0, skip: vec![12, 47], wrong: vec![30, 88], seed: 11, ..Default::default() })
}

fn main() {
    let args = parse_args();
    let text = match &args.song {
        Some(p) => std::fs::read_to_string(p).unwrap_or_else(|e| panic!("cannot read {p}: {e}")),
        None => DEFAULT_SONG.to_string(),
    };
    let song = Arc::new(Song::from_json(&text).unwrap_or_else(|e| panic!("bad song file: {e}")));
    if let Some(path) = &args.render {
        render_offline(song, path);
        return;
    }
    if args.no_audio {
        let audio = start_clock_only(song.clone());
        return run_window(song, audio);
    }
    let host = pick_host(args.asio);
    if args.list {
        list_devices(&host);
        return;
    }
    let audio = start_audio(&host, &args, song.clone()).unwrap_or_else(|e| {
        eprintln!("Audio setup failed: {e}\nTry --list-devices, --input/--output, or --simulate.");
        std::process::exit(1)
    });
    run_window(song, audio);
}

fn run_window(song: Arc<Song>, audio: Audio) {
    let opts = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default().with_inner_size([1100.0, 620.0]).with_title("Tone play-along prototype"),
        ..Default::default()
    };
    eframe::run_native("Tone play-along prototype", opts, Box::new(move |_cc| Ok(Box::new(App::new(song, audio)))))
        .expect("window failed");
}

/// `--no-audio`: simulated guitar driven by a real-time clock thread instead of a sound card.
/// Lets the UI be tried (or screenshotted) on a machine with no audio device. Silent.
fn start_clock_only(song: Arc<Song>) -> Audio {
    let sr = 48000.0;
    let shared = Shared::new(sr);
    let scorer = Arc::new(Mutex::new(None));
    let last_note = Arc::new(Mutex::new(None));
    let (mut to_an, from_an) = rtrb::RingBuffer::<f32>::new(sr as usize * 2);
    let mut p = Processor::new(song.clone(), shared.clone(), Some(sim_player(&song, sr)));
    let sh = shared.clone();
    std::thread::spawn(move || {
        let (mut i, mut o) = (vec![0f32; 256], vec![0f32; 256]);
        let t0 = Instant::now();
        loop {
            p.process(&mut i, &mut o);
            for &x in &i {
                let _ = to_an.push(x);
            }
            sh.in_frames.fetch_add(256, Relaxed);
            let due = Duration::from_secs_f64(sh.out_frames.load(Relaxed) as f64 / sr as f64);
            if let Some(wait) = due.checked_sub(t0.elapsed()) {
                std::thread::sleep(wait);
            }
        }
    });
    spawn_analysis(song, shared.clone(), from_an, scorer.clone(), last_note.clone());
    Audio { shared, scorer, last_note, info: "no audio device: internal clock, simulated guitar, silent".into(), simulated: true, _streams: vec![] }
}

fn pick_host(asio: bool) -> cpal::Host {
    #[cfg(all(windows, feature = "asio"))]
    if asio {
        return cpal::host_from_id(cpal::HostId::Asio).expect("ASIO host unavailable");
    }
    if asio {
        eprintln!("--asio needs a Windows build with `--features asio`; using the default host.");
    }
    cpal::default_host()
}

fn list_devices(host: &cpal::Host) {
    println!("Host: {:?}", host.id());
    for d in host.input_devices().into_iter().flatten() {
        let cfg = d.default_input_config().map(|c| format!("{} ch @ {} Hz", c.channels(), c.sample_rate().0));
        println!("  input : {}  ({})", d.name().unwrap_or_default(), cfg.unwrap_or_else(|e| e.to_string()));
    }
    for d in host.output_devices().into_iter().flatten() {
        let cfg = d.default_output_config().map(|c| format!("{} ch @ {} Hz", c.channels(), c.sample_rate().0));
        println!("  output: {}  ({})", d.name().unwrap_or_default(), cfg.unwrap_or_else(|e| e.to_string()));
    }
}

// ---------------------------------------------------------------------------------------------
// Audio + analysis wiring

struct Audio {
    shared: Arc<Shared>,
    scorer: Arc<Mutex<Option<Scorer>>>,
    last_note: Arc<Mutex<Option<(u8, Instant)>>>,
    info: String,
    simulated: bool,
    _streams: Vec<cpal::Stream>,
}

fn find(devs: impl Iterator<Item = cpal::Device>, name: &str) -> Option<cpal::Device> {
    let n = name.to_lowercase();
    devs.into_iter().find(|d| d.name().map(|x| x.to_lowercase().contains(&n)).unwrap_or(false))
}

fn start_audio(host: &cpal::Host, a: &Args, song: Arc<Song>) -> Result<Audio, String> {
    let out_dev = match &a.output {
        Some(n) => find(host.output_devices().map_err(|e| e.to_string())?, n),
        None => host.default_output_device(),
    }
    .ok_or("no output device")?;
    let out_sup = out_dev.default_output_config().map_err(|e| e.to_string())?;
    let sr = out_sup.sample_rate();
    let shared = Shared::new(sr.0 as f32);
    let scorer: Arc<Mutex<Option<Scorer>>> = Arc::new(Mutex::new(None));
    let last_note = Arc::new(Mutex::new(None));
    let (to_out, from_in) = rtrb::RingBuffer::<f32>::new(sr.0 as usize);
    let (to_an, from_an) = rtrb::RingBuffer::<f32>::new(sr.0 as usize * 2);
    let mut streams = Vec::new();
    let mut info = format!("{:?} · out: {} @ {} Hz", host.id(), out_dev.name().unwrap_or_default(), sr.0);

    let sim = if a.simulate { Some(sim_player(&song, sr.0 as f32)) } else { None };
    let proc_ = Processor::new(song.clone(), shared.clone(), sim);
    let simulated = proc_.is_simulated();

    let (mut to_out_opt, mut to_an_opt) = (Some(to_out), Some(to_an));
    if !simulated {
        let in_dev = match &a.input {
            Some(n) => find(host.input_devices().map_err(|e| e.to_string())?, n),
            None => host.default_input_device(),
        }
        .ok_or("no input device (use --simulate to try without a guitar)")?;
        let in_sup = in_dev.default_input_config().map_err(|e| e.to_string())?;
        let mut cfg: cpal::StreamConfig = in_sup.config();
        cfg.sample_rate = sr; // assumption: interface runs input and output at one rate
        let ch = (a.channel.max(1) - 1).min(cfg.channels as usize - 1);
        info += &format!(" · in: {} ch{} of {}", in_dev.name().unwrap_or_default(), ch + 1, cfg.channels);
        let s = build_with_buffer(a.buffer, &mut cfg, |c| {
            let (p1, p2) = (to_out_opt.take().unwrap(), to_an_opt.take().unwrap());
            let r = match in_sup.sample_format() {
                cpal::SampleFormat::F32 => input_stream::<f32>(&in_dev, c, ch, p1, p2, shared.clone()),
                cpal::SampleFormat::I16 => input_stream::<i16>(&in_dev, c, ch, p1, p2, shared.clone()),
                cpal::SampleFormat::I32 => input_stream::<i32>(&in_dev, c, ch, p1, p2, shared.clone()),
                f => return Err(format!("unsupported input format {f:?}")),
            };
            r.map_err(|(e, p1, p2)| {
                to_out_opt = Some(p1);
                to_an_opt = Some(p2);
                e
            })
        })?;
        streams.push(s);
    }

    let mut ocfg: cpal::StreamConfig = out_sup.config();
    let mut proc_slot = Some(proc_);
    let mut from_in_slot = Some(from_in);
    let an_prod = if simulated { to_an_opt.take() } else { None };
    let mut an_slot = Some(an_prod);
    let s = build_with_buffer(a.buffer, &mut ocfg, |c| {
        let r = match out_sup.sample_format() {
            cpal::SampleFormat::F32 => output_stream::<f32>(&out_dev, c, proc_slot.take().unwrap(), from_in_slot.take().unwrap(), an_slot.take().unwrap()),
            cpal::SampleFormat::I16 => output_stream::<i16>(&out_dev, c, proc_slot.take().unwrap(), from_in_slot.take().unwrap(), an_slot.take().unwrap()),
            cpal::SampleFormat::I32 => output_stream::<i32>(&out_dev, c, proc_slot.take().unwrap(), from_in_slot.take().unwrap(), an_slot.take().unwrap()),
            f => return Err(format!("unsupported output format {f:?}")),
        };
        r.map_err(|(e, p, c, a)| {
            proc_slot = Some(p);
            from_in_slot = Some(c);
            an_slot = Some(a);
            e
        })
    })?;
    streams.push(s);
    if let cpal::BufferSize::Fixed(b) = ocfg.buffer_size {
        info += &format!(" · buffer {b}");
    } else {
        info += " · buffer: driver default";
    }
    for s in &streams {
        s.play().map_err(|e| e.to_string())?;
    }
    spawn_analysis(song, shared.clone(), from_an, scorer.clone(), last_note.clone());
    Ok(Audio { shared, scorer, last_note, info, simulated, _streams: streams })
}

/// Try the requested fixed buffer size first, then the driver default.
fn build_with_buffer(
    frames: u32,
    cfg: &mut cpal::StreamConfig,
    mut build: impl FnMut(&cpal::StreamConfig) -> Result<cpal::Stream, String>,
) -> Result<cpal::Stream, String> {
    cfg.buffer_size = cpal::BufferSize::Fixed(frames);
    match build(cfg) {
        Ok(s) => Ok(s),
        Err(e) => {
            eprintln!("buffer {frames} refused ({e}); using driver default");
            cfg.buffer_size = cpal::BufferSize::Default;
            build(cfg)
        }
    }
}

type Prod = rtrb::Producer<f32>;
type Cons = rtrb::Consumer<f32>;

fn input_stream<T: SizedSample + Send + 'static>(
    dev: &cpal::Device,
    cfg: &cpal::StreamConfig,
    ch: usize,
    mut to_out: Prod,
    mut to_an: Prod,
    sh: Arc<Shared>,
) -> Result<cpal::Stream, (String, Prod, Prod)>
where
    f32: FromSample<T>,
{
    let chans = cfg.channels as usize;
    // cpal moves the closure even on failure, so keep spare producers to hand back on error.
    let (spare_o, _) = rtrb::RingBuffer::<f32>::new(1);
    let (spare_a, _) = rtrb::RingBuffer::<f32>::new(1);
    let shc = sh.clone();
    let r = dev.build_input_stream(
        cfg,
        move |data: &[T], info: &cpal::InputCallbackInfo| {
            let ts = info.timestamp();
            if let Some(d) = ts.callback.duration_since(&ts.capture) {
                shc.in_lat_us.store(d.as_micros() as u64, Relaxed);
            }
            let mut n = 0u64;
            for frame in data.chunks(chans) {
                let x: f32 = cpal::Sample::to_sample::<f32>(frame[ch]);
                let _ = to_out.push(x);
                let _ = to_an.push(x);
                n += 1;
            }
            shc.in_frames.fetch_add(n, Relaxed);
        },
        |e| eprintln!("input stream error: {e}"),
        None,
    );
    r.map_err(|e| (e.to_string(), spare_o, spare_a))
}

fn output_stream<T: SizedSample + FromSample<f32> + Send + 'static>(
    dev: &cpal::Device,
    cfg: &cpal::StreamConfig,
    mut p: Processor,
    mut from_in: Cons,
    mut an: Option<Prod>,
) -> Result<cpal::Stream, (String, Processor, Cons, Option<Prod>)> {
    let chans = cfg.channels as usize;
    let sh = p.shared.clone();
    let (mut inb, mut outb) = (vec![0f32; 8192], vec![0f32; 8192]);
    // As above: cpal consumes the closure, so the error path rebuilds placeholders.
    let song = p.song.clone();
    let r = dev.build_output_stream(
        cfg,
        move |data: &mut [T], info: &cpal::OutputCallbackInfo| {
            let ts = info.timestamp();
            if let Some(d) = ts.playback.duration_since(&ts.callback) {
                sh.out_lat_us.store(d.as_micros() as u64, Relaxed);
            }
            let n = data.len() / chans;
            sh.block.store(n as u64, Relaxed);
            if inb.len() < n {
                inb.resize(n, 0.0);
                outb.resize(n, 0.0);
            }
            let (i, o) = (&mut inb[..n], &mut outb[..n]);
            // Keep the input->output queue short: drop backlog beyond one block (bounded latency).
            let avail = from_in.slots();
            if avail > 2 * n {
                if let Ok(c) = from_in.read_chunk(avail - n) {
                    c.commit_all();
                }
            }
            let got = from_in.slots().min(n);
            if let Ok(c) = from_in.read_chunk(got) {
                let (a, b) = c.as_slices();
                i[..a.len()].copy_from_slice(a);
                i[a.len()..got].copy_from_slice(b);
                c.commit_all();
            }
            i[got..].iter_mut().for_each(|x| *x = 0.0);
            p.process(i, o);
            if let Some(an) = &mut an {
                for &x in i.iter() {
                    let _ = an.push(x);
                }
                sh.in_frames.fetch_add(n as u64, Relaxed);
            }
            for (frame, &y) in data.chunks_mut(chans).zip(o.iter()) {
                for s in frame {
                    *s = T::from_sample(y);
                }
            }
        },
        |e| eprintln!("output stream error: {e}"),
        None,
    );
    r.map_err(|e| {
        let sh2 = Shared::new(1.0);
        let (_, c) = rtrb::RingBuffer::<f32>::new(1);
        (e.to_string(), Processor::new(song, sh2, None), c, None)
    })
}

fn spawn_analysis(song: Arc<Song>, sh: Arc<Shared>, mut from: Cons, scorer: Arc<Mutex<Option<Scorer>>>, last: Arc<Mutex<Option<(u8, Instant)>>>) {
    std::thread::spawn(move || {
        let mut an = Analyzer::new(sh.sr);
        let mut buf = Vec::with_capacity(8192);
        let mut ev = Vec::new();
        let mut was_playing = false;
        loop {
            let k = from.slots().min(4096);
            if k == 0 {
                std::thread::sleep(Duration::from_millis(2));
                continue;
            }
            buf.clear();
            if let Ok(c) = from.read_chunk(k) {
                let (a, b) = c.as_slices();
                buf.extend_from_slice(a);
                buf.extend_from_slice(b);
                c.commit_all();
            }
            ev.clear();
            an.push(&buf, &mut ev);
            let lat = sh.latency_comp_ms.get() as f64;
            let mut sc = scorer.lock().unwrap();
            for e in &ev {
                *last.lock().unwrap() = Some((e.midi, Instant::now()));
                if sh.playing.load(Relaxed) {
                    if let Some(s) = sc.as_mut() {
                        s.on_note(input_sample_to_song_sec(&song, &sh, e.sample, lat), e.midi);
                    }
                }
            }
            if let Some(s) = sc.as_mut() {
                let now = (sh.out_frames.load(Relaxed).saturating_sub(sh.start_out.load(Relaxed))) as f64 / sh.sr as f64
                    - song.count_in_beats * song.sec_per_beat(sh.play_speed.get() as f64);
                // "Not playing" right after Play is pressed (before the audio thread starts the
                // transport) must not count as "finished", so only a playing->stopped edge ends the run.
                if sh.playing.load(Relaxed) {
                    was_playing = true;
                    s.advance(now - lat / 1000.0 - 0.25);
                } else if was_playing {
                    was_playing = false;
                    s.advance(f64::MAX); // song finished or stopped: everything unplayed is a miss
                }
            }
        }
    });
}

// ---------------------------------------------------------------------------------------------
// Offline render: the full engine with a simulated player, no devices, writes a WAV.

fn render_offline(song: Arc<Song>, path: &str) {
    let sr = 48000.0;
    let sh = Shared::new(sr);
    let mut p = Processor::new(song.clone(), sh.clone(), Some(sim_player(&song, sr)));
    let mut an = Analyzer::new(sr);
    let mut scorer = Scorer::new(chart_times(&song, 1.0));
    let (mut i, mut o) = (vec![0f32; 256], vec![0f32; 256]);
    let mut out = Vec::new();
    let mut ev = Vec::new();
    let mut last_tone = usize::MAX;
    sh.play_req.store(true, Relaxed);
    loop {
        p.process(&mut i, &mut o);
        sh.in_frames.fetch_add(256, Relaxed);
        if !sh.playing.load(Relaxed) {
            break;
        }
        let t = sh.active_tone.load(Relaxed);
        if t != last_tone {
            println!("{:6.2}s  tone -> {}", out.len() as f32 / sr, song.tones[t].name);
            last_tone = t;
        }
        out.extend_from_slice(&o);
        ev.clear();
        an.push(&i, &mut ev);
        for e in &ev {
            scorer.on_note(input_sample_to_song_sec(&song, &sh, e.sample, 0.0), e.midi);
        }
    }
    scorer.advance(f64::MAX);
    let s = scorer.stats();
    println!("simulated player (±35 ms, 2 skipped, 2 wrong): {s:?}  accuracy {:.0}%", s.accuracy() * 100.0);
    write_wav(path, &out, sr as u32).expect("write wav");
    println!("wrote {path} ({:.1} s)", out.len() as f32 / sr);
}

fn write_wav(path: &str, x: &[f32], sr: u32) -> std::io::Result<()> {
    let mut b = Vec::with_capacity(44 + x.len() * 2);
    let data = (x.len() * 2) as u32;
    b.extend_from_slice(b"RIFF");
    b.extend_from_slice(&(36 + data).to_le_bytes());
    b.extend_from_slice(b"WAVEfmt ");
    for v in [16u32] {
        b.extend_from_slice(&v.to_le_bytes());
    }
    for v in [1u16, 1] {
        b.extend_from_slice(&v.to_le_bytes());
    }
    b.extend_from_slice(&sr.to_le_bytes());
    b.extend_from_slice(&(sr * 2).to_le_bytes());
    for v in [2u16, 16] {
        b.extend_from_slice(&v.to_le_bytes());
    }
    b.extend_from_slice(b"data");
    b.extend_from_slice(&data.to_le_bytes());
    for &s in x {
        b.extend_from_slice(&((s.clamp(-1.0, 1.0) * 32767.0) as i16).to_le_bytes());
    }
    std::fs::write(path, b)
}

// ---------------------------------------------------------------------------------------------
// UI

struct App {
    song: Arc<Song>,
    a: Audio,
    speed: f32,
    latency: f32,
    tone_choice: i32,
    colors: Vec<Color32>,
}

fn hex(c: &str) -> Color32 {
    let v = u32::from_str_radix(c.trim_start_matches('#'), 16).unwrap_or(0x888888);
    Color32::from_rgb((v >> 16) as u8, (v >> 8) as u8, v as u8)
}

impl App {
    fn new(song: Arc<Song>, a: Audio) -> Self {
        let colors = song.tones.iter().map(|t| hex(&t.color)).collect();
        App { song, a, speed: 1.0, latency: 0.0, tone_choice: -1, colors }
    }
}

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        ctx.request_repaint();
        let sh = self.a.shared.clone();
        let song = self.song.clone();
        let playing = sh.playing.load(Relaxed);
        let out_lat_frames = sh.out_lat_us.load(Relaxed) as f64 * 1e-6 * sh.sr as f64;
        // What the player hears now (output latency removed) drives the picture.
        let beat = sh.beat_at_frame(&song, sh.smooth_out_frames() - out_lat_frames).unwrap_or(-song.count_in_beats);

        egui::TopBottomPanel::top("top").show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.heading(&song.title);
                ui.label(RichText::new(&song.composer).weak());
                if self.a.simulated {
                    ui.label(RichText::new("SIMULATED GUITAR").color(Color32::YELLOW));
                }
            });
            ui.horizontal(|ui| {
                if playing {
                    if ui.button("■ Stop").clicked() {
                        sh.stop_req.store(true, Relaxed);
                    }
                } else if ui.button("▶ Play").clicked() {
                    sh.speed.set(self.speed);
                    *self.a.scorer.lock().unwrap() = Some(Scorer::new(chart_times(&song, self.speed as f64)));
                    sh.play_req.store(true, Relaxed);
                }
                ui.add_enabled(!playing, egui::Slider::new(&mut self.speed, 0.4..=1.2).text("speed").fixed_decimals(2));
                ui.label(format!("{:.0} bpm", song.bpm * self.speed as f64));
                ui.separator();
                let mut v = sh.click_vol.get();
                if ui.add(egui::Slider::new(&mut v, 0.0..=1.0).text("click")).changed() {
                    sh.click_vol.set(v);
                }
                let mut v = sh.monitor_vol.get();
                if ui.add(egui::Slider::new(&mut v, 0.0..=1.5).text("guitar")).changed() {
                    sh.monitor_vol.set(v);
                }
                let mut g = 20.0 * sh.input_gain.get().log10();
                if ui.add(egui::Slider::new(&mut g, -12.0..=24.0).text("input dB")).changed() {
                    sh.input_gain.set(10f32.powf(g / 20.0));
                }
            });
            ui.horizontal(|ui| {
                let label = |i: i32| if i < 0 { "Follow song".to_string() } else { song.tones[i as usize].name.clone() };
                egui::ComboBox::from_label("tone").selected_text(label(self.tone_choice)).show_ui(ui, |ui| {
                    for i in -1..song.tones.len() as i32 {
                        ui.selectable_value(&mut self.tone_choice, i, label(i));
                    }
                });
                sh.tone_override.store(self.tone_choice, Relaxed);
                ui.separator();
                if ui.add(egui::Slider::new(&mut self.latency, 0.0..=200.0).text("latency comp. ms")).changed() {
                    sh.latency_comp_ms.set(self.latency);
                }
                let (i, o) = (sh.in_lat_us.load(Relaxed) as f32 / 1000.0, sh.out_lat_us.load(Relaxed) as f32 / 1000.0);
                let block_ms = sh.block.load(Relaxed) as f32 / sh.sr * 1000.0;
                ui.label(format!("driver-reported: in {i:.1} ms + queue ≤{block_ms:.1} ms + out {o:.1} ms"));
            });
            ui.label(RichText::new(&self.a.info).small().weak());
        });

        egui::CentralPanel::default().show(ctx, |ui| {
            // Current tone + what's next.
            let active = sh.active_tone.load(Relaxed);
            let sec = song.section_at(beat);
            ui.horizontal(|ui| {
                ui.label(RichText::new("TONE").weak());
                ui.label(RichText::new(&song.tones[active].name).size(26.0).strong().color(self.colors[active]));
                ui.label(RichText::new(format!("· {}", song.sections[sec].name)).size(18.0));
                if let Some(next) = song.sections.get(sec + 1) {
                    let bars = (next.start_beat - beat) / song.beats_per_bar;
                    if playing && bars < 4.0 {
                        let t = &song.tones[next.tone_index];
                        ui.label(RichText::new(format!("next: {} in {:.1} bars", t.name, bars)).size(18.0).color(hex(&t.color)));
                    }
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let peak = sh.in_peak.get();
                    ui.add(egui::ProgressBar::new(peak.min(1.0)).desired_width(120.0).text(format!("in {:.0} dB", 20.0 * peak.max(1e-5).log10())));
                    if let Some((m, t)) = *self.a.last_note.lock().unwrap() {
                        if t.elapsed() < Duration::from_millis(600) {
                            ui.label(RichText::new(note_name(m)).size(22.0).strong());
                        }
                    }
                });
            });
            if !playing && beat < -song.count_in_beats + 0.01 {
                ui.label(RichText::new(format!("Press Play: {} beats of click count-in, then play along.", song.count_in_beats)).weak());
            }

            let width = ui.available_width();
            let (rect, _) = ui.allocate_exact_size(egui::vec2(width, 300.0), Sense::hover());
            self.draw_highway(ui.painter_at(rect), rect, beat);

            // Score.
            if let Some(sc) = self.a.scorer.lock().unwrap().as_ref() {
                let s = sc.stats();
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    let big = |t: String, c: Color32| RichText::new(t).size(20.0).color(c);
                    ui.label(big(format!("{:.0}%", s.accuracy() * 100.0), Color32::WHITE));
                    ui.label(big(format!("perfect {}", s.perfect), Color32::from_rgb(80, 220, 120)));
                    ui.label(big(format!("good {}", s.good), Color32::from_rgb(170, 230, 120)));
                    ui.label(big(format!("ok {}", s.ok), Color32::from_rgb(240, 210, 90)));
                    ui.label(big(format!("miss {}", s.miss), Color32::from_rgb(230, 80, 80)));
                    ui.label(big(format!("wrong pitch {}", s.wrong), Color32::GRAY));
                    if let Some(o) = s.mean_offset_ms {
                        ui.label(RichText::new(format!("avg timing {o:+.0} ms ({})", if o > 0.0 { "late" } else { "early" })).size(16.0));
                    }
                });
                ui.label(RichText::new("Tip: if 'avg timing' stays late even when you feel on the beat, raise latency comp. by that amount.").small().weak());
            }
        });
    }
}

impl App {
    fn draw_highway(&self, p: egui::Painter, r: egui::Rect, beat: f64) {
        let song = &self.song;
        p.rect_filled(r, 6.0, Color32::from_gray(18));
        let hit_x = r.left() + r.width() * 0.18;
        let ppb = (r.width() * 0.82 / 7.0) as f64; // ~7 beats visible ahead
        let x_of = |b: f64| hit_x + ((b - beat) * ppb) as f32;
        let strings = song.tuning.len();
        let lane = r.height() / strings as f32;
        let y_of = |s: u8| r.top() + lane * (s as f32 - 0.5);

        // Section bands and tone labels.
        for (i, sec) in song.sections.iter().enumerate() {
            let end = song.sections.get(i + 1).map(|n| n.start_beat).unwrap_or(song.end_beat() + 2.0);
            let (x0, x1) = (x_of(sec.start_beat).max(r.left()), x_of(end).min(r.right()));
            if x1 <= x0 {
                continue;
            }
            let c = self.colors[sec.tone_index];
            p.rect_filled(egui::Rect::from_x_y_ranges(x0..=x1, r.y_range()), 0.0, c.gamma_multiply(0.08));
            let xs = x_of(sec.start_beat);
            if xs >= r.left() {
                p.line_segment([egui::pos2(xs, r.top()), egui::pos2(xs, r.bottom())], Stroke::new(2.0_f32, c));
                p.text(egui::pos2(xs + 6.0, r.bottom() - 4.0), Align2::LEFT_BOTTOM, format!("{} tone", song.tones[sec.tone_index].name), FontId::proportional(13.0), c);
            }
        }
        // Grid: eighths faint, bars brighter.
        let step = song.click_every;
        let mut b = ((beat - 2.0) / step).floor() * step;
        while x_of(b) < r.right() {
            let x = x_of(b);
            if x > r.left() {
                let bar = ((b / song.beats_per_bar).round() * song.beats_per_bar - b).abs() < 1e-6;
                p.line_segment([egui::pos2(x, r.top()), egui::pos2(x, r.bottom())], Stroke::new(1.0_f32, Color32::from_gray(if bar { 70 } else { 35 })));
            }
            b += step;
        }
        for s in 1..=strings as u8 {
            let y = y_of(s);
            p.line_segment([egui::pos2(r.left(), y), egui::pos2(r.right(), y)], Stroke::new(1.0 + 0.3 * s as f32, Color32::from_gray(90)));
            p.text(egui::pos2(r.left() + 4.0, y), Align2::LEFT_CENTER, note_name(song.tuning[s as usize - 1]).trim_end_matches(char::is_numeric), FontId::monospace(11.0), Color32::from_gray(120));
        }
        // Notes.
        let sc = self.a.scorer.lock().unwrap();
        for (i, n) in song.notes.iter().enumerate() {
            let (x0, x1) = (x_of(n.beat), x_of(n.beat + n.dur) - 3.0);
            if x1 < r.left() || x0 > r.right() {
                continue;
            }
            let j = sc.as_ref().map(|s| s.notes[i].judgement).unwrap_or(Judgement::Pending);
            let c = match j {
                Judgement::Pending => self.colors[song.tones.len().min(song.sections[song.section_at(n.beat)].tone_index)],
                Judgement::Perfect => Color32::from_rgb(80, 220, 120),
                Judgement::Good => Color32::from_rgb(170, 230, 120),
                Judgement::Ok => Color32::from_rgb(240, 210, 90),
                Judgement::Miss => Color32::from_rgb(120, 40, 40),
            };
            let y = y_of(n.string);
            let h = lane * 0.72;
            let rect = egui::Rect::from_min_max(egui::pos2(x0, y - h / 2.0), egui::pos2(x1.max(x0 + h), y + h / 2.0));
            p.rect_filled(rect, 5.0, c);
            p.text(egui::pos2(x0 + h / 2.0, y), Align2::CENTER_CENTER, n.fret.to_string(), FontId::proportional(h * 0.7), Color32::BLACK);
        }
        p.line_segment([egui::pos2(hit_x, r.top()), egui::pos2(hit_x, r.bottom())], Stroke::new(3.0_f32, Color32::WHITE));
        if beat < 0.0 && self.a.shared.playing.load(Relaxed) {
            let count = (-beat / song.click_every).ceil();
            p.text(r.center(), Align2::CENTER_CENTER, format!("count-in {count:.0}"), FontId::proportional(40.0), Color32::from_gray(200));
        }
    }
}

#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]
//! Desktop app: window (egui) + audio setup. Sound card code is in audio.rs. See README.md.
mod audio;

use audio::{Audio, HostInfo, Ui2Audio};
use eframe::egui::{self, Align2, Color32, FontId, RichText, Sense, Stroke};
use std::path::PathBuf;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tone_playalong::engine::*;
use tone_playalong::pitch::Analyzer;
use tone_playalong::scoring::{Judgement, Scorer};
use tone_playalong::settings::{self, Settings};
use tone_playalong::song::*;

/// Songs built into the exe; the song picker lists them. The Linkin Park charts are private
/// prototype material, and so is Plug In Baby (no publisher licence): keep them out of any public release.
const BUILTIN_SONGS: [&str; 5] = [
    include_str!("../songs/fur_elise.json"),
    include_str!("../songs/lp_papercut.json"),
    include_str!("../songs/lp_with_you.json"),
    include_str!("../songs/lp_by_myself.json"),
    include_str!("../songs/muse_plug_in_baby.json"),
];

#[derive(Default)]
struct Args {
    song: Option<String>,
    simulate: bool,
    no_audio: bool,
    render: Option<String>,
    list: bool,
    settings: Option<String>,
    reset: bool,
}

fn parse_args() -> Args {
    let mut a = Args::default();
    let mut it = std::env::args().skip(1);
    while let Some(x) = it.next() {
        match x.as_str() {
            "--song" => a.song = it.next(),
            "--simulate" => a.simulate = true,
            "--no-audio" => a.no_audio = true,
            "--render" => a.render = it.next(),
            "--list-devices" => a.list = true,
            "--settings" => a.settings = it.next(),
            "--reset-settings" => a.reset = true,
            "-h" | "--help" => {
                println!(
                    "tone-playalong [--song file.json] [--simulate] [--no-audio] [--render out.wav]\n  \
                     [--list-devices] [--settings file.json] [--reset-settings]\n\
                     Audio devices are chosen in the app (Audio setup) and remembered."
                );
                std::process::exit(0);
            }
            other => eprintln!("ignoring unknown argument {other}"),
        }
    }
    a
}

use tone_playalong::synth::demo_player as sim_player;

fn main() {
    let args = parse_args();
    let texts: Vec<String> = match &args.song {
        Some(p) => vec![std::fs::read_to_string(p).unwrap_or_else(|e| fail(&format!("Cannot read song file {p}: {e}")))],
        None => BUILTIN_SONGS.iter().map(|t| t.to_string()).collect(),
    };
    let songs: Vec<Arc<Song>> =
        texts.iter().map(|t| Arc::new(Song::from_json(t).unwrap_or_else(|e| fail(&format!("Bad song file: {e}"))))).collect();
    let song = songs[0].clone();
    if let Some(path) = &args.render {
        render_offline(song, path);
        return;
    }
    if args.list {
        for h in audio::host_names() {
            let info = audio::scan(Some(&h));
            println!("Driver {h}:");
            for d in &info.inputs {
                println!("  input : {}  ({} ch, default {} Hz, rates {:?}, buffer {:?})", d.name, d.channels, d.default_rate, d.rates, d.buf_range);
            }
            for d in &info.outputs {
                println!("  output: {}  ({} ch, default {} Hz, rates {:?}, buffer {:?})", d.name, d.channels, d.default_rate, d.rates, d.buf_range);
            }
            for p in &info.problems {
                println!("  problem: {p}");
            }
        }
        return;
    }
    let path = args.settings.map(PathBuf::from).or_else(settings::default_path);
    let mut s = match (&path, args.reset) {
        (Some(p), false) => Settings::load(p),
        _ => Settings::default(),
    };
    if args.reset {
        s.setup_done = false;
    }
    let mode = if args.no_audio { Mode::NoAudio } else if args.simulate { Mode::Simulate } else { Mode::Guitar };
    let opts = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default().with_inner_size([1150.0, 680.0]).with_title("Tone play-along prototype"),
        ..Default::default()
    };
    let r = eframe::run_native("Tone play-along prototype", opts, Box::new(move |_cc| Ok(Box::new(App::new(songs, s, path, mode)))));
    if let Err(e) = r {
        fail(&format!("Could not open the window: {e}"));
    }
}

/// Print and, on Windows, also show a message box (a double-clicked .exe has no console).
fn fail(msg: &str) -> ! {
    eprintln!("{msg}");
    #[cfg(windows)]
    {
        let _ = std::process::Command::new("mshta")
            .arg(format!("javascript:alert({:?});close()", msg))
            .status();
    }
    std::process::exit(1)
}

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Guitar,
    Simulate,
    NoAudio,
}

// ---------------------------------------------------------------------------------------------
// UI

struct App {
    song: Arc<Song>,
    songs: Vec<Arc<Song>>,
    song_idx: usize,
    s: Settings,
    path: Option<PathBuf>,
    dirty_since: Option<Instant>,
    mode: Mode,
    h: Ui2Audio,
    audio: Option<Audio>,
    start_error: Option<String>,
    scan: HostInfo,
    setup_open: bool,
    speed: f32,
    tone_choice: i32,
    colors: Vec<Color32>,
    cb_seen: (u64, Instant),
    out_seen: (u64, Instant),
    notice: Option<String>,
    silent_since: Option<Instant>,
}

fn hex(c: &str) -> Color32 {
    let v = u32::from_str_radix(c.trim_start_matches('#'), 16).unwrap_or(0x888888);
    Color32::from_rgb((v >> 16) as u8, (v >> 8) as u8, v as u8)
}

fn db(x: f32) -> f32 {
    20.0 * x.max(1e-6).log10()
}

const GREEN: Color32 = Color32::from_rgb(80, 220, 120);
const RED: Color32 = Color32::from_rgb(240, 90, 90);
const AMBER: Color32 = Color32::from_rgb(240, 200, 80);

impl App {
    fn new(songs: Vec<Arc<Song>>, s: Settings, path: Option<PathBuf>, mode: Mode) -> Self {
        let song = songs[0].clone();
        let colors = song.tones.iter().map(|t| hex(&t.color)).collect();
        let setup_open = !s.setup_done && mode == Mode::Guitar;
        let mut app = App {
            song,
            songs,
            song_idx: 0,
            scan: HostInfo::default(),
            s,
            path,
            dirty_since: None,
            mode,
            h: Ui2Audio { scorer: Arc::new(Mutex::new(None)), last_note: Arc::new(Mutex::new(None)) },
            audio: None,
            start_error: None,
            setup_open,
            speed: 1.0,
            tone_choice: -1,
            colors,
            cb_seen: (0, Instant::now()),
            out_seen: (0, Instant::now()),
            notice: None,
            silent_since: None,
        };
        // ASIO build, first run: use ASIO when the interface has an ASIO driver (lowest delay).
        if app.s.host.is_none() && audio::host_names().iter().any(|h| h == "Asio") && !audio::scan(Some("Asio")).inputs.is_empty() {
            app.s.host = Some("Asio".into());
            app.changed();
        }
        app.rescan();
        app.restart();
        app
    }

    fn rescan(&mut self) {
        if self.mode != Mode::NoAudio {
            self.scan = audio::scan(self.s.host.as_deref());
        }
    }

    fn restart(&mut self) {
        // Close the old streams first: ASIO allows only one open driver.
        self.audio = None;
        self.start_error = None;
        self.silent_since = None;
        self.out_seen = (0, Instant::now());
        let r = match self.mode {
            Mode::NoAudio => Ok(audio::start_clock_only(self.song.clone(), &self.s, sim_player(&self.song, 48000.0), &self.h)),
            Mode::Simulate => audio::start(self.song.clone(), &self.s, true, &self.h),
            Mode::Guitar => audio::start(self.song.clone(), &self.s, false, &self.h),
        };
        match r {
            Ok(a) => {
                if a.input_error.is_some() {
                    self.setup_open = true;
                }
                self.audio = Some(a)
            }
            Err(e) => {
                self.start_error = Some(e);
                self.setup_open = true;
            }
        }
    }


    /// Some drivers accept a buffer size they cannot actually keep up with: the sound then
    /// stutters or stops. If the output runs much slower than real time, step the buffer up.
    fn output_watchdog(&mut self) {
        let Some(a) = &self.audio else { return };
        if self.mode == Mode::NoAudio || self.out_seen.1.elapsed() < Duration::from_secs(2) {
            return;
        }
        let f = a.shared.out_frames.load(Relaxed);
        let rate = (f - self.out_seen.0) as f64 / self.out_seen.1.elapsed().as_secs_f64() / a.shared.sr as f64;
        let first = self.out_seen.0 == 0;
        self.out_seen = (f, Instant::now());
        if first || rate > 0.8 {
            return;
        }
        let next = match self.s.buffer {
            Some(b) if b < 512 => Some(b * 2),
            Some(_) => None,
            None => return, // already on the driver default: report instead
        };
        self.notice = Some(format!(
            "The output was only running at {:.0}% speed with buffer {}. Switched to {}.",
            rate * 100.0,
            self.s.buffer.map(|b| b.to_string()).unwrap_or_default(),
            next.map(|b| format!("buffer {b}")).unwrap_or_else(|| "the driver default buffer".into())
        ));
        self.s.buffer = next;
        self.changed();
        self.save_if_due(true);
        self.restart();
    }

    fn changed(&mut self) {
        self.dirty_since.get_or_insert(Instant::now());
    }

    fn save_if_due(&mut self, force: bool) {
        if let (Some(t), Some(p)) = (self.dirty_since, &self.path) {
            if force || t.elapsed() > Duration::from_millis(800) {
                if let Err(e) = self.s.save(p) {
                    eprintln!("could not save settings to {}: {e}", p.display());
                }
                self.dirty_since = None;
            }
        }
    }

    /// Plain-language state of the guitar input, with the fix when something is wrong.
    fn guitar_status(&mut self) -> (Color32, String, Option<usize>) {
        let Some(a) = &self.audio else {
            return (RED, "Audio is not running. See the message above.".into(), None);
        };
        if a.simulated {
            return (GREEN, "Simulated guitar (no input used).".into(), None);
        }
        if let Some(e) = &a.input_error {
            return (RED, format!("{e}"), None);
        }
        let sh = &a.shared;
        let cbs = sh.in_callbacks.load(Relaxed);
        if cbs != self.cb_seen.0 {
            self.cb_seen = (cbs, Instant::now());
        }
        if self.cb_seen.1.elapsed() > Duration::from_millis(1500) {
            return (RED, "The input device is open but no audio is arriving. Another program may be using it, or it was unplugged. Close other audio apps, then press Restart audio.".into(), None);
        }
        let chans = sh.in_channels.load(Relaxed).min(32);
        let sel = self.s.input_channel.min(chans.saturating_sub(1));
        let peaks: Vec<f32> = (0..chans).map(|k| sh.ch_peaks[k].get()).collect();
        let all_zero = peaks.iter().all(|p| *p == 0.0);
        if all_zero {
            let t = *self.silent_since.get_or_insert(Instant::now());
            if t.elapsed() > Duration::from_secs(3) {
                return (RED, "The input sends pure digital silence. On Windows: Settings > Privacy & security > Microphone > turn on 'Let desktop apps access your microphone'. Then Restart audio.".into(), None);
            }
        } else {
            self.silent_since = None;
        }
        let sel_db = db(peaks.get(sel).copied().unwrap_or(0.0));
        if sel_db > -1.0 {
            return (AMBER, format!("Input {} is clipping (too loud). Turn the GAIN knob for that input down until the light stays green.", sel + 1), None);
        }
        if sel_db > -45.0 {
            return (GREEN, format!("Guitar signal on input {} ({:.0} dB). You should hear it now.", sel + 1, sel_db), None);
        }
        if let Some((k, _)) = peaks.iter().enumerate().filter(|(k, p)| *k != sel && db(**p) > -45.0).max_by(|a, b| a.1.total_cmp(b.1)) {
            return (AMBER, format!("There is signal on input {}, but input {} is selected.", k + 1, sel + 1), Some(k));
        }
        (AMBER, "No guitar signal yet. Strum hard. Check: cable in the front INST / Hi-Z input, the INST button pressed, GAIN knob at least halfway, guitar volume up.".into(), None)
    }

    fn latency_ms(&self) -> Option<(f32, String)> {
        let sh = &self.audio.as_ref()?.shared;
        let in_sr = sh.in_sr.get();
        let ib = sh.in_block.load(Relaxed) as f32 / in_sr * 1000.0;
        let q = sh.queue_fill.get() / in_sr * 1000.0;
        let ob = sh.block.load(Relaxed) as f32 / sh.sr * 1000.0;
        let (di, dout) = (sh.in_lat_us.load(Relaxed) as f32 / 1000.0, sh.out_lat_us.load(Relaxed) as f32 / 1000.0);
        let total = ib + q + ob + di + dout;
        Some((total, format!("input buffer {ib:.1} + queue {q:.1} + output buffer {ob:.1} + driver {:.1} ms", di + dout)))
    }

    fn setup_window(&mut self, ctx: &egui::Context) {
        let mut open = self.setup_open;
        let mut restart = false;
        let mut done = false;
        egui::Window::new("Audio setup").open(&mut open).default_width(560.0).collapsible(false).show(ctx, |ui| {
            if self.mode == Mode::NoAudio {
                ui.label("Running with --no-audio: no devices are used.");
                return;
            }
            ui.label(RichText::new("1. Plug the interface in by USB and the guitar into its INSTRUMENT (Hi-Z) input. 2. Pick the devices below. 3. Strum: the bar for your input should move. 4. Press Test sound.").weak());
            ui.add_space(6.0);
            egui::Grid::new("dev").num_columns(2).spacing([10.0, 8.0]).show(ui, |ui| {
                ui.label("Driver");
                let hosts = audio::host_names();
                let cur = self.s.host.clone().unwrap_or_else(|| self.scan.host.clone());
                egui::ComboBox::from_id_salt("host").selected_text(&cur).show_ui(ui, |ui| {
                    for h in &hosts {
                        if ui.selectable_label(*h == cur, h).clicked() && *h != cur {
                            self.s.host = Some(h.clone());
                            self.s.input_device = None;
                            self.s.output_device = None;
                            self.scan = audio::scan(Some(h));
                            restart = true;
                        }
                    }
                });
                ui.end_row();

                ui.label("Input (your interface)");
                let cur = self.s.input_device.clone().or(self.scan.default_in.clone()).unwrap_or_else(|| "none found".into());
                egui::ComboBox::from_id_salt("in").width(380.0).selected_text(&cur).show_ui(ui, |ui| {
                    for d in &self.scan.inputs {
                        if ui.selectable_label(d.name == cur, format!("{}  ({} inputs)", d.name, d.channels)).clicked() {
                            self.s.input_device = Some(d.name.clone());
                            restart = true;
                        }
                    }
                });
                ui.end_row();

                ui.label("Guitar is plugged into");
                ui.horizontal_wrapped(|ui| {
                    let (chans, peaks): (usize, Vec<f32>) = match &self.audio {
                        Some(a) if a.input_error.is_none() && !a.simulated => {
                            let c = a.shared.in_channels.load(Relaxed).min(32);
                            (c, (0..c).map(|k| a.shared.ch_peaks[k].get()).collect())
                        }
                        _ => {
                            let c = self.scan.inputs.iter().find(|d| Some(&d.name) == self.s.input_device.as_ref()).map(|d| d.channels as usize).unwrap_or(2);
                            (c, vec![0.0; c])
                        }
                    };
                    for k in 0..chans.min(8) {
                        ui.vertical(|ui| {
                            if ui.selectable_label(self.s.input_channel == k, format!("Input {}", k + 1)).clicked() && self.s.input_channel != k {
                                self.s.input_channel = k;
                                restart = true;
                            }
                            let level = ((db(peaks[k]) + 60.0) / 60.0).clamp(0.0, 1.0);
                            let col = if db(peaks[k]) > -1.0 { RED } else if db(peaks[k]) > -45.0 { GREEN } else { Color32::from_gray(90) };
                            ui.add(egui::ProgressBar::new(level).desired_width(70.0).fill(col));
                        });
                    }
                });
                ui.end_row();

                ui.label("Output (speakers / headphones)");
                let cur = self.s.output_device.clone().or(self.scan.default_out.clone()).unwrap_or_else(|| "none found".into());
                ui.horizontal(|ui| {
                    egui::ComboBox::from_id_salt("out").width(300.0).selected_text(&cur).show_ui(ui, |ui| {
                        for d in &self.scan.outputs {
                            if ui.selectable_label(d.name == cur, &d.name).clicked() {
                                self.s.output_device = Some(d.name.clone());
                                restart = true;
                            }
                        }
                    });
                    if ui.button("🔊 Test sound").on_hover_text("Plays two beeps on the output").clicked() {
                        if let Some(a) = &self.audio {
                            a.shared.test_tone.store(a.shared.sr as u64, Relaxed);
                        }
                    }
                });
                ui.end_row();

                let in_info = self.scan.inputs.iter().find(|d| Some(&d.name) == self.s.input_device.as_ref() || (self.s.input_device.is_none() && Some(&d.name) == self.scan.default_in.as_ref()));
                ui.label("Sample rate");
                let label = |r: Option<u32>| r.map(|r| format!("{r} Hz")).unwrap_or_else(|| "Device default".into());
                egui::ComboBox::from_id_salt("sr").selected_text(label(self.s.sample_rate)).show_ui(ui, |ui| {
                    let mut opts = vec![None];
                    opts.extend(in_info.map(|d| d.rates.clone()).unwrap_or_else(|| vec![44100, 48000]).into_iter().map(Some));
                    for r in opts {
                        if ui.selectable_label(self.s.sample_rate == r, label(r)).clicked() && self.s.sample_rate != r {
                            self.s.sample_rate = r;
                            restart = true;
                        }
                    }
                });
                ui.end_row();

                ui.label("Buffer size");
                let blabel = |b: Option<u32>| b.map(|b| format!("{b} samples")).unwrap_or_else(|| "Driver default".into());
                ui.horizontal(|ui| {
                    egui::ComboBox::from_id_salt("buf").selected_text(blabel(self.s.buffer)).show_ui(ui, |ui| {
                        let range = in_info.and_then(|d| d.buf_range);
                        for b in [None, Some(32), Some(64), Some(128), Some(256), Some(512), Some(1024)] {
                            let ok = match (b, range) {
                                (Some(b), Some((lo, hi))) => lo <= b && b <= hi,
                                _ => true,
                            };
                            if ok && ui.selectable_label(self.s.buffer == b, blabel(b)).clicked() && self.s.buffer != b {
                                self.s.buffer = b;
                                restart = true;
                            }
                        }
                    });
                    ui.label(RichText::new("smaller = less delay; raise it if you hear crackles").weak());
                });
                ui.end_row();

                ui.label("Hear guitar through the app");
                ui.vertical(|ui| {
                    if ui.checkbox(&mut self.s.monitor, "Monitoring on").changed() {
                        if let Some(a) = &self.audio {
                            a.shared.monitor.store(self.s.monitor, Relaxed);
                        }
                        self.changed();
                    }
                    ui.label(RichText::new("Turn the DIRECT MONITOR switch/knob on the interface OFF, or you hear the dry guitar too (doubled, phasey sound).").weak());
                });
                ui.end_row();
            });

            ui.separator();
            let (col, msg, suggest) = self.guitar_status();
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new(msg).color(col).size(15.0));
                if let Some(k) = suggest {
                    if ui.button(format!("Use input {}", k + 1)).clicked() {
                        self.s.input_channel = k;
                        restart = true;
                    }
                }
            });
            if let Some((ms, detail)) = self.latency_ms() {
                let col = if ms < 15.0 { GREEN } else if ms < 30.0 { AMBER } else { RED };
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new(format!("Guitar-to-speaker delay ≈ {ms:.0} ms")).color(col).strong());
                    ui.label(RichText::new(format!("({detail}; the converters add ~1-3 ms more)")).weak().small());
                });
                if ms >= 15.0 {
                    let tip = if self.scan.host == "Wasapi" || self.s.host.as_deref() == Some("Wasapi") {
                        "Over ~15 ms starts to feel sluggish. Try a smaller buffer. The Windows ASIO build (see the setup guide) gets far lower."
                    } else {
                        "Over ~15 ms starts to feel sluggish. Try a smaller buffer size."
                    };
                    ui.label(RichText::new(tip).weak());
                }
                if let Some(a) = &self.audio {
                    let u = a.shared.underruns.load(Relaxed);
                    if u > 0 {
                        ui.label(RichText::new(format!("{u} dropouts so far. If you hear crackles, pick a bigger buffer.")).color(AMBER));
                    }
                }
            }
            if let Some(a) = &self.audio {
                ui.label(RichText::new(&a.summary).small().weak());
            }
            if let Some(e) = &self.start_error {
                ui.label(RichText::new(e).color(RED));
            }
            if let Some(n) = &self.notice {
                ui.label(RichText::new(n).color(AMBER));
            }
            ui.horizontal(|ui| {
                if ui.button("Rescan devices").clicked() {
                    self.rescan();
                }
                if ui.button("Restart audio").clicked() {
                    restart = true;
                }
                if ui.button("Done").clicked() {
                    done = true;
                }
            });
        });
        if restart {
            self.changed();
            self.save_if_due(true);
            self.restart();
        }
        if done || (!open && self.setup_open) {
            self.s.setup_done = true;
            self.changed();
            open = false;
        }
        self.setup_open = open;
    }
}

impl eframe::App for App {
    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.save_if_due(true);
    }

    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        ctx.request_repaint();
        self.save_if_due(false);
        self.output_watchdog();
        if std::env::var_os("TONE_DEBUG").is_some() {
            if let Some(a) = &self.audio {
                let sh = &a.shared;
                eprintln!("dbg of={} tt={} cbs={} chans={} p0={:.4} p1={:.4} in_block={} fill={:.0} under={}", sh.out_frames.load(Relaxed), sh.test_tone.load(Relaxed), sh.in_callbacks.load(Relaxed), sh.in_channels.load(Relaxed), sh.ch_peaks[0].get(), sh.ch_peaks[1].get(), sh.in_block.load(Relaxed), sh.queue_fill.get(), sh.underruns.load(Relaxed));
            }
        }
        if self.setup_open {
            self.setup_window(ctx);
        }
        let song = self.song.clone();
        let sh = match &self.audio {
            Some(a) => a.shared.clone(),
            None => Shared::new(48000.0), // nothing running: draw an idle screen
        };
        let runtime_err = sh.audio_error.lock().ok().and_then(|g| g.clone());
        let playing = sh.playing.load(Relaxed);
        let out_lat_frames = sh.out_lat_us.load(Relaxed) as f64 * 1e-6 * sh.sr as f64;
        let beat = sh.beat_at_frame(&song, sh.smooth_out_frames() - out_lat_frames).unwrap_or(-song.count_in_beats);
        let mut want_restart = false;

        egui::TopBottomPanel::top("top").show(ctx, |ui| {
            ui.horizontal(|ui| {
                if self.songs.len() > 1 && !playing {
                    let mut pick = self.song_idx;
                    egui::ComboBox::from_id_salt("song")
                        .selected_text(RichText::new(&song.title).heading())
                        .show_ui(ui, |ui| {
                            for (i, s) in self.songs.iter().enumerate() {
                                ui.selectable_value(&mut pick, i, &s.title);
                            }
                        });
                    if pick != self.song_idx {
                        // Picking a song loads its tones: the audio engine is rebuilt around it.
                        self.song_idx = pick;
                        self.song = self.songs[pick].clone();
                        self.colors = self.song.tones.iter().map(|t| hex(&t.color)).collect();
                        self.tone_choice = -1;
                        // The old score indexes the old chart's notes: drop it.
                        *self.h.scorer.lock().unwrap() = None;
                        want_restart = true;
                    }
                } else {
                    ui.heading(&song.title);
                }
                ui.label(RichText::new(&song.composer).weak());
                if self.audio.as_ref().map(|a| a.simulated).unwrap_or(false) {
                    ui.label(RichText::new("SIMULATED GUITAR").color(Color32::YELLOW));
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button("⚙ Audio setup").clicked() {
                        self.setup_open = true;
                        self.rescan();
                    }
                    let ok = self.audio.as_ref().map(|a| a.input_error.is_none()).unwrap_or(false) && runtime_err.is_none();
                    ui.label(RichText::new(if ok { "audio OK" } else { "audio problem" }).color(if ok { GREEN } else { RED }));
                });
            });
            let problem = self.start_error.clone().or(runtime_err.clone()).or(self.audio.as_ref().and_then(|a| a.input_error.clone()));
            if let Some(p) = problem {
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new(p).color(RED));
                    if ui.button("Restart audio").clicked() {
                        want_restart = true;
                    }
                    if ui.button("Open audio setup").clicked() {
                        self.setup_open = true;
                        self.rescan();
                    }
                });
            }
            ui.horizontal(|ui| {
                if playing {
                    if ui.button("■ Stop").clicked() {
                        sh.stop_req.store(true, Relaxed);
                    }
                } else if ui.button("▶ Play").clicked() {
                    sh.speed.set(self.speed);
                    *self.h.scorer.lock().unwrap() = Some(Scorer::new(chart_times(&song, self.speed as f64)));
                    sh.play_req.store(true, Relaxed);
                }
                ui.add_enabled(!playing, egui::Slider::new(&mut self.speed, 0.4..=1.2).text("speed").fixed_decimals(2));
                ui.label(format!("{:.0} bpm", song.bpm * self.speed as f64));
                ui.separator();
                let mut dirty = false;
                if ui.add(egui::Slider::new(&mut self.s.click_vol, 0.0..=1.0).text("click")).changed() {
                    sh.click_vol.set(self.s.click_vol);
                    dirty = true;
                }
                if ui.add(egui::Slider::new(&mut self.s.guitar_vol, 0.0..=1.5).text("guitar")).changed() {
                    sh.monitor_vol.set(self.s.guitar_vol);
                    dirty = true;
                }
                if ui.add(egui::Slider::new(&mut self.s.input_gain_db, -12.0..=24.0).text("input dB")).changed() {
                    sh.input_gain.set(10f32.powf(self.s.input_gain_db / 20.0));
                    dirty = true;
                }
                if dirty {
                    self.changed();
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
                if ui.add(egui::Slider::new(&mut self.s.latency_comp_ms, 0.0..=200.0).text("latency comp. ms")).changed() {
                    sh.latency_comp_ms.set(self.s.latency_comp_ms);
                    self.changed();
                }
                if let Some((ms, _)) = self.latency_ms() {
                    ui.label(format!("guitar-to-speaker ≈ {ms:.0} ms"));
                }
            });
            if let Some(a) = &self.audio {
                ui.label(RichText::new(&a.summary).small().weak());
            }
        });
        if want_restart {
            self.rescan();
            self.restart();
        }

        egui::CentralPanel::default().show(ctx, |ui| {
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
                    let ch = self.s.input_channel.min(31);
                    let peak = if self.audio.as_ref().map(|a| a.simulated).unwrap_or(true) { sh.in_peak.get() } else { sh.ch_peaks[ch].get() };
                    let col = if db(peak) > -1.0 { RED } else if db(peak) > -45.0 { GREEN } else { Color32::from_gray(90) };
                    ui.add(egui::ProgressBar::new(((db(peak) + 60.0) / 60.0).clamp(0.0, 1.0)).desired_width(120.0).fill(col).text(format!("in {:.0} dB", db(peak))));
                    if let Some((m, t)) = *self.h.last_note.lock().unwrap() {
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
            self.draw_highway(ui.painter_at(rect), rect, beat, playing);

            if let Some(sc) = self.h.scorer.lock().unwrap().as_ref() {
                let s = sc.stats();
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    let big = |t: String, c: Color32| RichText::new(t).size(20.0).color(c);
                    ui.label(big(format!("{:.0}%", s.accuracy() * 100.0), Color32::WHITE));
                    ui.label(big(format!("perfect {}", s.perfect), GREEN));
                    ui.label(big(format!("good {}", s.good), Color32::from_rgb(170, 230, 120)));
                    ui.label(big(format!("ok {}", s.ok), AMBER));
                    ui.label(big(format!("miss {}", s.miss), RED));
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
    let mut dry = Vec::new();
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
        dry.extend_from_slice(&i);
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
    let dry_path = format!("{}.dry.wav", path.trim_end_matches(".wav"));
    write_wav(&dry_path, &dry, sr as u32).expect("write wav");
    println!("wrote {dry_path} (the simulated guitar before the amp)");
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

impl App {
    fn draw_highway(&self, p: egui::Painter, r: egui::Rect, beat: f64, playing: bool) {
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
        let sc = self.h.scorer.lock().unwrap();
        for (i, n) in song.notes.iter().enumerate() {
            let (x0, x1) = (x_of(n.beat), x_of(n.beat + n.dur) - 3.0);
            if x1 < r.left() - 15.0 || x0 > r.right() + 15.0 {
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
            // Small round mark centred on the note's start (it is on time when its centre crosses
            // the hit line); a thin tail shows how long the note rings.
            let rad = (lane * 0.24).clamp(7.0, 13.0);
            if x1 > x0 + rad {
                p.line_segment([egui::pos2(x0, y), egui::pos2(x1, y)], Stroke::new(rad * 0.45, c.gamma_multiply(0.6)));
            }
            p.circle_filled(egui::pos2(x0, y), rad, c);
            p.text(egui::pos2(x0, y), Align2::CENTER_CENTER, n.fret.to_string(), FontId::proportional(rad * 1.25), Color32::BLACK);
        }
        p.line_segment([egui::pos2(hit_x, r.top()), egui::pos2(hit_x, r.bottom())], Stroke::new(3.0_f32, Color32::WHITE));
        if beat < 0.0 && playing {
            let count = (-beat / song.click_every).ceil();
            p.text(r.center(), Align2::CENTER_CENTER, format!("count-in {count:.0}"), FontId::proportional(40.0), Color32::from_gray(200));
        }
    }
}

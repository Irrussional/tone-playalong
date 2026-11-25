//! Sound card side: list drivers/devices, open input + output streams from `Settings`,
//! and report every failure as a readable message instead of crashing.
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, SampleFormat, SizedSample};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tone_playalong::engine::*;
use tone_playalong::pitch::Analyzer;
use tone_playalong::resample::{target_fill, Resampler};
use tone_playalong::scoring::Scorer;
use tone_playalong::settings::Settings;
use tone_playalong::song::Song;

const RATES: [u32; 6] = [44100, 48000, 88200, 96000, 176400, 192000];

#[derive(Clone, Debug, Default)]
pub struct DeviceInfo {
    pub name: String,
    pub channels: u16,
    pub rates: Vec<u32>,
    pub default_rate: u32,
    pub buf_range: Option<(u32, u32)>,
}

#[derive(Clone, Debug, Default)]
pub struct HostInfo {
    pub host: String,
    pub inputs: Vec<DeviceInfo>,
    pub outputs: Vec<DeviceInfo>,
    pub default_in: Option<String>,
    pub default_out: Option<String>,
    pub problems: Vec<String>,
}

pub fn host_names() -> Vec<String> {
    cpal::available_hosts().into_iter().map(|h| format!("{h:?}")).collect()
}

pub fn get_host(name: Option<&str>) -> Result<cpal::Host, String> {
    match name {
        None => Ok(cpal::default_host()),
        Some(n) => {
            let id = cpal::available_hosts()
                .into_iter()
                .find(|h| format!("{h:?}") == n)
                .ok_or_else(|| format!("Audio driver type '{n}' is not available in this build/computer"))?;
            cpal::host_from_id(id).map_err(|e| format!("Could not start the {n} driver: {e}"))
        }
    }
}

fn describe(d: &cpal::Device, input: bool) -> Result<DeviceInfo, String> {
    let name = d.name().map_err(|e| e.to_string())?;
    let (def, ranges): (Result<cpal::SupportedStreamConfig, _>, Vec<cpal::SupportedStreamConfigRange>) = if input {
        (d.default_input_config(), d.supported_input_configs().map(|i| i.collect()).unwrap_or_default())
    } else {
        (d.default_output_config(), d.supported_output_configs().map(|i| i.collect()).unwrap_or_default())
    };
    let def = def.map_err(|e| format!("{name}: {e}"))?;
    let mut rates: Vec<u32> = RATES
        .iter()
        .copied()
        .filter(|r| ranges.iter().any(|c| c.min_sample_rate().0 <= *r && *r <= c.max_sample_rate().0))
        .collect();
    if !rates.contains(&def.sample_rate().0) {
        rates.push(def.sample_rate().0);
        rates.sort();
    }
    let buf_range = match def.buffer_size() {
        cpal::SupportedBufferSize::Range { min, max } => Some((*min, *max)),
        cpal::SupportedBufferSize::Unknown => None,
    };
    // The device's own default channel count (some virtual devices advertise up to 32).
    let channels = def.channels();
    Ok(DeviceInfo { name, channels, rates, default_rate: def.sample_rate().0, buf_range })
}

pub fn scan(host_name: Option<&str>) -> HostInfo {
    let mut info = HostInfo::default();
    let host = match get_host(host_name) {
        Ok(h) => h,
        Err(e) => {
            info.problems.push(e);
            return info;
        }
    };
    info.host = format!("{:?}", host.id());
    match host.input_devices() {
        Ok(devs) => {
            for d in devs {
                match describe(&d, true) {
                    Ok(x) => info.inputs.push(x),
                    Err(e) => info.problems.push(format!("input skipped: {e}")),
                }
            }
        }
        Err(e) => info.problems.push(format!("Could not list inputs: {e}")),
    }
    match host.output_devices() {
        Ok(devs) => {
            for d in devs {
                match describe(&d, false) {
                    Ok(x) => info.outputs.push(x),
                    Err(e) => info.problems.push(format!("output skipped: {e}")),
                }
            }
        }
        Err(e) => info.problems.push(format!("Could not list outputs: {e}")),
    }
    info.default_in = host.default_input_device().and_then(|d| d.name().ok());
    info.default_out = host.default_output_device().and_then(|d| d.name().ok());
    info
}

fn find_device(devs: Result<impl Iterator<Item = cpal::Device>, cpal::DevicesError>, name: &str) -> Option<cpal::Device> {
    let devs: Vec<_> = devs.ok()?.collect();
    let exact = devs.iter().position(|d| d.name().map(|n| n == name).unwrap_or(false));
    let i = exact.or_else(|| {
        let n = name.to_lowercase();
        devs.iter().position(|d| d.name().map(|x| x.to_lowercase().contains(&n)).unwrap_or(false))
    })?;
    devs.into_iter().nth(i)
}

/// Picks a supported stream config at `rate` (falling back to the device default rate), all channels.
fn pick_config(d: &cpal::Device, input: bool, rate: Option<u32>) -> Result<(cpal::StreamConfig, SampleFormat), String> {
    let def = if input { d.default_input_config() } else { d.default_output_config() }.map_err(|e| e.to_string())?;
    let ranges: Vec<_> = if input { d.supported_input_configs().map(|i| i.collect()) } else { d.supported_output_configs().map(|i| i.collect()) }
        .unwrap_or_default();
    let rate = rate.unwrap_or(def.sample_rate().0);
    let fmt_rank = |f: SampleFormat| match f {
        SampleFormat::F32 => 0,
        SampleFormat::I32 => 1,
        SampleFormat::I16 => 2,
        _ => 9,
    };
    let best = ranges
        .iter()
        .filter(|c| c.min_sample_rate().0 <= rate && rate <= c.max_sample_rate().0 && fmt_rank(c.sample_format()) < 9)
        .min_by_key(|c| (c.channels() != def.channels(), fmt_rank(c.sample_format()), std::cmp::Reverse(c.channels())));
    match best {
        Some(c) => {
            let sc = c.with_sample_rate(cpal::SampleRate(rate));
            Ok((sc.config(), sc.sample_format()))
        }
        None if rate == def.sample_rate().0 => Ok((def.config(), def.sample_format())),
        None => Err(format!("{rate} Hz is not supported by this device (its default is {} Hz)", def.sample_rate().0)),
    }
}

pub struct Audio {
    pub shared: Arc<Shared>,
    /// What is running, for the status line.
    pub summary: String,
    /// Input could not be opened (output may still work, e.g. for the test sound).
    pub input_error: Option<String>,
    pub simulated: bool,
    stop: Arc<AtomicBool>,
    _streams: Vec<cpal::Stream>,
}

impl Drop for Audio {
    fn drop(&mut self) {
        self.stop.store(true, Relaxed);
    }
}

pub struct Ui2Audio {
    pub scorer: Arc<Mutex<Option<Scorer>>>,
    pub last_note: Arc<Mutex<Option<(u8, Instant)>>>,
}

fn apply_mixer(sh: &Shared, s: &Settings) {
    sh.click_vol.set(s.click_vol);
    sh.monitor_vol.set(s.guitar_vol);
    sh.input_gain.set(10f32.powf(s.input_gain_db / 20.0));
    sh.latency_comp_ms.set(s.latency_comp_ms);
    sh.monitor.store(s.monitor, Relaxed);
}

type Prod = rtrb::Producer<f32>;
type Cons = rtrb::Consumer<f32>;

/// cpal takes ownership of the callback even when building the stream fails, so the callback's
/// state waits in a slot and is picked up on the first callback. A failed attempt leaves it there
/// for the retry (e.g. with the driver's default buffer size).
type Slot<T> = Arc<Mutex<Option<T>>>;
fn slot<T>(v: T) -> Slot<T> {
    Arc::new(Mutex::new(Some(v)))
}
fn take_once<T>(local: &mut Option<T>, s: &Slot<T>) {
    if local.is_none() {
        if let Ok(mut g) = s.try_lock() {
            *local = g.take();
        }
    }
}

fn buf_label(b: cpal::BufferSize) -> String {
    match b {
        cpal::BufferSize::Fixed(n) => n.to_string(),
        cpal::BufferSize::Default => "driver default".into(),
    }
}

/// Opens the devices in `s`. Output failing is an error; input failing still returns the
/// output (so the test sound can prove the speakers work) with `input_error` set.
pub fn start(song: Arc<Song>, s: &Settings, simulate: bool, h: &Ui2Audio) -> Result<Audio, String> {
    let host = get_host(s.host.as_deref())?;
    let hname = format!("{:?}", host.id());
    let out_dev = match &s.output_device {
        Some(n) => find_device(host.output_devices(), n).ok_or_else(|| format!("Output device '{n}' not found. Is it plugged in and switched on?"))?,
        None => host.default_output_device().ok_or("This computer reports no output device (speakers/headphones).")?,
    };
    let out_name = out_dev.name().unwrap_or_default();
    let simulated = simulate;

    // Input first, so the output can try to run at the same sample rate (no resampling then).
    let mut input_error = None;
    let mut input = None;
    if !simulated {
        let d = match &s.input_device {
            Some(n) => find_device(host.input_devices(), n).ok_or_else(|| format!("Input device '{n}' not found. Is the interface plugged in?")),
            None => host.default_input_device().ok_or_else(|| "No input device found. Plug in the audio interface, then press Rescan.".to_string()),
        };
        match d.and_then(|d| pick_config(&d, true, s.sample_rate).map(|c| (d, c)).map_err(|e| format!("Input: {e}"))) {
            Ok(x) => input = Some(x),
            Err(e) => input_error = Some(e),
        }
    }
    let want_rate = input.as_ref().map(|(_, c)| c.0.sample_rate.0).or(s.sample_rate);
    let (mut out_cfg, out_fmt) = pick_config(&out_dev, false, want_rate)
        .or_else(|_| pick_config(&out_dev, false, None))
        .map_err(|e| format!("Output '{out_name}': {e}"))?;
    let out_sr = out_cfg.sample_rate.0;
    let shared = Shared::new(out_sr as f32);
    apply_mixer(&shared, s);
    let stop = Arc::new(AtomicBool::new(false));
    let (to_out, from_in) = rtrb::RingBuffer::<f32>::new(out_sr as usize);
    let (to_an, from_an) = rtrb::RingBuffer::<f32>::new(out_sr as usize * 2);
    let mut streams = Vec::new();
    let mut summary = hname.clone();

    let mut to_an = Some(to_an);
    let mut from_in = Some(from_in);
    if let Some((d, (mut cfg, fmt))) = input {
        let chans = cfg.channels as usize;
        let ch = s.input_channel.min(chans.saturating_sub(1));
        shared.in_sr.set(cfg.sample_rate.0 as f32);
        shared.in_channels.store(chans, Relaxed);
        let in_name = d.name().unwrap_or_default();
        let st = slot((to_out, to_an.take().unwrap()));
        let r = build_with_buffer(s.buffer, &mut cfg, |c| match fmt {
            SampleFormat::F32 => input_stream::<f32>(&d, c, ch, shared.clone(), st.clone()),
            SampleFormat::I32 => input_stream::<i32>(&d, c, ch, shared.clone(), st.clone()),
            SampleFormat::I16 => input_stream::<i16>(&d, c, ch, shared.clone(), st.clone()),
            f => Err(format!("unsupported sample format {f:?}")),
        });
        match r {
            Ok(stream) => {
                streams.push(stream);
                summary += &format!(" · in: {in_name}, input {} of {chans}, {} Hz, buffer {}", ch + 1, cfg.sample_rate.0, buf_label(cfg.buffer_size));
            }
            Err(e) => {
                input_error = Some(format!("Could not open input '{in_name}': {e}"));
                from_in = None;
            }
        }
    } else {
        from_in = None;
        summary += if simulated { " · in: simulated guitar" } else { " · in: none" };
    }

    let sim = if simulated { Some(tone_playalong::synth::demo_player(&song, out_sr as f32)) } else { None };
    let p = Processor::new(song.clone(), shared.clone(), sim);
    let rs = Resampler::new(shared.in_sr.get() as f64, out_sr as f64, 512);
    let sim_an = if simulated { to_an.take() } else { None };
    let st = slot((p, rs, from_in, sim_an));
    let stream = build_with_buffer(s.buffer, &mut out_cfg, |c| match out_fmt {
        SampleFormat::F32 => output_stream::<f32>(&out_dev, c, shared.clone(), st.clone()),
        SampleFormat::I32 => output_stream::<i32>(&out_dev, c, shared.clone(), st.clone()),
        SampleFormat::I16 => output_stream::<i16>(&out_dev, c, shared.clone(), st.clone()),
        f => Err(format!("unsupported sample format {f:?}")),
    })
    .map_err(|e| format!("Could not open output '{out_name}': {e}"))?;
    streams.push(stream);
    summary += &format!("  >  out: {out_name}, {out_sr} Hz, buffer {}", buf_label(out_cfg.buffer_size));

    for x in &streams {
        x.play().map_err(|e| format!("Could not start audio: {e}"))?;
    }
    spawn_analysis(song, shared.clone(), from_an, h.scorer.clone(), h.last_note.clone(), stop.clone());
    Ok(Audio { shared, summary, input_error, simulated, stop, _streams: streams })
}

/// Silent mode: simulated guitar driven by a real-time clock instead of a sound card.
pub fn start_clock_only(song: Arc<Song>, s: &Settings, sim: Vec<(u64, u8)>, h: &Ui2Audio) -> Audio {
    let sr = 48000.0;
    let shared = Shared::new(sr);
    apply_mixer(&shared, s);
    let stop = Arc::new(AtomicBool::new(false));
    let (mut to_an, from_an) = rtrb::RingBuffer::<f32>::new(sr as usize * 2);
    let mut p = Processor::new(song.clone(), shared.clone(), Some(sim));
    let (sh, stp) = (shared.clone(), stop.clone());
    std::thread::spawn(move || {
        let (mut i, mut o) = (vec![0f32; 256], vec![0f32; 256]);
        let t0 = Instant::now();
        while !stp.load(Relaxed) {
            p.process(&mut i, &mut o);
            for &x in &i {
                let _ = to_an.push(x);
            }
            sh.in_frames.fetch_add(256, Relaxed);
            sh.block.store(256, Relaxed);
            let due = Duration::from_secs_f64(sh.out_frames.load(Relaxed) as f64 / sr as f64);
            if let Some(wait) = due.checked_sub(t0.elapsed()) {
                std::thread::sleep(wait);
            }
        }
    });
    spawn_analysis(song, shared.clone(), from_an, h.scorer.clone(), h.last_note.clone(), stop.clone());
    Audio { shared, summary: "No audio device: internal clock, simulated guitar, silent".into(), input_error: None, simulated: true, stop, _streams: vec![] }
}

/// Try the requested fixed buffer size (if any), then the driver default.
fn build_with_buffer(
    frames: Option<u32>,
    cfg: &mut cpal::StreamConfig,
    mut build: impl FnMut(&cpal::StreamConfig) -> Result<cpal::Stream, String>,
) -> Result<cpal::Stream, String> {
    if let Some(f) = frames {
        cfg.buffer_size = cpal::BufferSize::Fixed(f);
        match build(cfg) {
            Ok(s) => return Ok(s),
            Err(e) => eprintln!("buffer {f} refused ({e}); using the driver default"),
        }
    }
    cfg.buffer_size = cpal::BufferSize::Default;
    build(cfg)
}

fn report_error(sh: &Arc<Shared>, what: &str) -> impl FnMut(cpal::StreamError) + Send + 'static {
    let sh = sh.clone();
    let what = what.to_string();
    move |e| {
        let msg = match e {
            cpal::StreamError::DeviceNotAvailable => format!("The {what} device disappeared (unplugged or switched off)."),
            other => format!("{what} stream error: {other}"),
        };
        eprintln!("{msg}");
        if let Ok(mut g) = sh.audio_error.lock() {
            *g = Some(msg);
        }
    }
}

fn input_stream<T: SizedSample + Send + 'static>(dev: &cpal::Device, cfg: &cpal::StreamConfig, ch: usize, sh: Arc<Shared>, st: Slot<(Prod, Prod)>) -> Result<cpal::Stream, String>
where
    f32: FromSample<T>,
{
    let chans = cfg.channels as usize;
    let shc = sh.clone();
    let mut local: Option<(Prod, Prod)> = None;
    let mut peaks = [0f32; 32];
    dev.build_input_stream(
        cfg,
        move |data: &[T], info: &cpal::InputCallbackInfo| {
            take_once(&mut local, &st);
            let ts = info.timestamp();
            if let Some(d) = ts.callback.duration_since(&ts.capture) {
                shc.in_lat_us.store(d.as_micros() as u64, Relaxed);
            }
            peaks.iter_mut().for_each(|p| *p = 0.0);
            let mut n = 0u64;
            for frame in data.chunks(chans) {
                for (k, v) in frame.iter().enumerate().take(32) {
                    let x: f32 = cpal::Sample::to_sample::<f32>(*v);
                    peaks[k] = peaks[k].max(x.abs());
                }
                let x: f32 = cpal::Sample::to_sample::<f32>(frame[ch]);
                if let Some((to_out, to_an)) = &mut local {
                    let _ = to_out.push(x);
                    let _ = to_an.push(x);
                }
                n += 1;
            }
            for (k, p) in peaks.iter().enumerate().take(chans.min(32)) {
                let old = shc.ch_peaks[k].get();
                shc.ch_peaks[k].set(p.max(old * 0.95));
            }
            shc.in_block.store(n, Relaxed);
            shc.in_frames.fetch_add(n, Relaxed);
            shc.in_callbacks.fetch_add(1, Relaxed);
        },
        report_error(&sh, "input"),
        None,
    )
    .map_err(|e| e.to_string())
}

type OutState = (Processor, Resampler, Option<Cons>, Option<Prod>);

fn output_stream<T: SizedSample + FromSample<f32> + Send + 'static>(dev: &cpal::Device, cfg: &cpal::StreamConfig, sh: Arc<Shared>, st: Slot<OutState>) -> Result<cpal::Stream, String> {
    let chans = cfg.channels as usize;
    let out_sr = cfg.sample_rate.0 as f64;
    let shc = sh.clone();
    let (mut inb, mut outb) = (vec![0f32; 8192], vec![0f32; 8192]);
    let mut local: Option<OutState> = None;
    dev.build_output_stream(
        cfg,
        move |data: &mut [T], info: &cpal::OutputCallbackInfo| {
            take_once(&mut local, &st);
            let Some((p, rs, from_in, an)) = &mut local else {
                data.iter_mut().for_each(|x| *x = T::from_sample(0.0f32));
                return;
            };
            let sh = &shc;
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
            match from_in {
                Some(rx) => {
                    let in_sr = sh.in_sr.get() as f64;
                    let in_block = (sh.in_block.load(Relaxed) as usize).max(1);
                    rs.target_fill = target_fill(in_block, n, in_sr, out_sr) as f64;
                    // After a stall, throw away backlog rather than keep the extra delay.
                    let limit = rs.target_fill as usize * 2 + in_block;
                    if rx.slots() > limit {
                        let drop_n = rx.slots() - rs.target_fill as usize;
                        if let Ok(c) = rx.read_chunk(drop_n) {
                            c.commit_all();
                        }
                    }
                    let fill = rx.slots();
                    let before = rs.underruns;
                    rs.pull(i, fill, || rx.pop().ok());
                    // Underruns before the input has started are just start-up, not dropouts.
                    if sh.in_callbacks.load(Relaxed) > 10 {
                        sh.underruns.fetch_add(rs.underruns - before, Relaxed);
                    }
                    sh.queue_fill.set(rs.avg_fill as f32);
                }
                None => i.iter_mut().for_each(|x| *x = 0.0),
            }
            p.process(i, o);
            if let Some(an) = an {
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
        report_error(&sh, "output"),
        None,
    )
    .map_err(|e| e.to_string())
}

fn spawn_analysis(song: Arc<Song>, sh: Arc<Shared>, mut from: Cons, scorer: Arc<Mutex<Option<Scorer>>>, last: Arc<Mutex<Option<(u8, Instant)>>>, stop: Arc<AtomicBool>) {
    std::thread::spawn(move || {
        let mut an = Analyzer::new(sh.in_sr.get());
        let mut buf = Vec::with_capacity(8192);
        let mut ev = Vec::new();
        let mut was_playing = false;
        while !stop.load(Relaxed) {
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
                // transport) must not count as "finished": only a playing->stopped edge ends the run.
                if sh.playing.load(Relaxed) {
                    was_playing = true;
                    s.advance(now - lat / 1000.0 - 0.25);
                } else if was_playing {
                    was_playing = false;
                    s.advance(f64::MAX);
                }
            }
        }
    });
}

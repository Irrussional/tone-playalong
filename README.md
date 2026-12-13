# Tone play-along (prototype)

Plug a guitar into a USB audio interface, press Play, and play along to a scrolling tab highway
with a click. The app runs your guitar through a built-in amp sim and **switches to the song's
predefined tone for each section by itself** (here: clean → crunch → lead with delay). Every note
you play is detected and scored (perfect / good / ok / miss / wrong pitch). No backing track.

Demo song: the opening theme of Beethoven's *Für Elise* (public domain), played three times, once
per tone. Song, tab and tones all live in one file: `songs/fur_elise.json`.

## Run it

**Windows, ready-made:** unzip `ToneplayAlong-windows.zip` and follow `READ-ME-FIRST.txt` inside.

**From source (Windows/macOS/Linux):** install Rust from https://rustup.rs, then `cargo run --release`.

Devices are chosen in the app's **Audio setup** window (opens on first run, or via the button top
right) and remembered in `%APPDATA%\ToneplayAlong\settings.json` (macOS:
`~/Library/Application Support/ToneplayAlong/`). It shows a live meter per input channel (so you can
see which input the guitar is on), a test sound, the guitar-to-speaker delay, and plain-language
fixes when something is wrong. Input and output may be different devices at different sample rates.

Other flags: `--simulate` (fake guitar, real output), `--no-audio` (silent, visuals only),
`--render out.wav` (offline, no devices), `--list-devices`, `--settings file.json`, `--reset-settings`.

### Lowest latency on Windows (ASIO)

The ready-made build uses WASAPI. For ASIO: install LLVM (`winget install LLVM.LLVM`), download the
Steinberg ASIO SDK, set `CPAL_ASIO_DIR` to its folder, build with `cargo build --release --features asio`,
then choose driver "Asio" in Audio setup.

### Building the Windows exe from Linux

`apt install mingw-w64`, `rustup target add x86_64-pc-windows-gnu`,
`cargo build --release --target x86_64-pc-windows-gnu` (linker set in `.cargo/config.toml`).

## Songs

The song menu at the top left lists the songs built into the exe; picking one loads its tones.
`--song file.json` plays a single song file instead.

- `songs/fur_elise.json` (public domain), made by `tools/make_fur_elise.py`.
- `songs/lp_papercut.json`, `lp_with_you.json`, `lp_by_myself.json`, made by
  `tools/make_linkin_park.py`: drop C# tuning, one high-gain chorus tone plus song-specific verse /
  breakdown tones. **Private prototype material, not for any public release**: these are
  copyrighted compositions and need a publisher licence before a chart can ship. The charts are
  simplified practice riffs in each song's key, tempo and tuning, not transcriptions, and are
  single notes (power-chord roots) because detection is single-note only.
- `songs/muse_plug_in_baby.json`, made by `tools/make_plug_in_baby.py`: standard tuning, B minor,
  136 bpm, fuzz lead / low fuzz verse / fuzz-wall chorus tones. Same private-prototype rules as above.

## Tests

`cargo test --release -- --nocapture` runs the whole engine offline (`tests/pipeline.rs`) and the
device-side logic (`tests/audio_path.rs`: two device clocks at different rates and buffer sizes,
settings file, monitoring switch, test sound) with a synthetic plucked-string
guitar: pitch accuracy C#2–C6, scoring of perfect/late/sloppy/skipped/wrong-note playing, half-speed
practice, tone switches landing on section starts, click-free crossfades, level matching between
tones and CPU cost. `tests/songs.rs` runs every bundled song through the pipeline (perfect
player scores 100%, tones switch per section, all tones within 6 dB of each other).

## How it is built

- **Rust**: one native binary for Windows and macOS, no garbage collector in the audio path.
- **cpal** for audio (WASAPI/ASIO on Windows, Core Audio on macOS). Guitar in → amp sim → out runs
  in the output callback with a one-block queue between input and output.
- **egui** for the window and the highway.
- `src/tone.rs` amp sim (gate, pre-EQ, asymmetric soft clip, 3-band stack, cabinet filters, delay);
  `src/pitch.rs` onset + YIN pitch detection on the dry signal (separate thread);
  `src/scoring.rs` hit windows ±40/80/140 ms; `src/engine.rs` transport, click, tone selection;
  `src/synth.rs` the simulated guitarist.

## Known limits

- Amp sim is simple filters + waveshaper: no oversampling, no cabinet impulse responses. Good enough
  to hear the switching, not a sales-quality tone yet.
- Note detection is single-note only: a power chord currently registers as no note at all
  (tested 2026-12-07). No bends/slides/hammer-ons detection yet.
- Tested only against a synthetic guitar, not a real one.

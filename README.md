# Tone play-along (prototype)

Plug a guitar into a USB audio interface, press Play, and play along to a scrolling tab highway
with a click. The app runs your guitar through a built-in amp sim and **switches to the song's
predefined tone for each section by itself** (here: clean → crunch → lead with delay). Every note
you play is detected and scored (perfect / good / ok / miss / wrong pitch). No backing track.

Demo song: the opening theme of Beethoven's *Für Elise* (public domain), played three times, once
per tone. Song, tab and tones all live in one file: `songs/fur_elise.json`.

## Run it

1. Install Rust: https://rustup.rs (Windows: also accept the Visual Studio C++ build tools it offers).
2. In this folder:
   ```
   cargo run --release -- --list-devices          # find your interface's name
   cargo run --release -- --input "Scarlett" --output "Scarlett" --channel 1
   ```
   - `--channel N`: which input of the interface the guitar is in (1 = first).
   - `--buffer 64|128|256`: audio buffer size; smaller = lower latency, more risk of crackles. Default 128.
   - Without `--input/--output` the system default devices are used.
3. Try it with no guitar at all: `cargo run --release -- --simulate` (a fake player plays through your
   speakers) or `--no-audio` (silent, just the visuals and scoring).
4. Render the whole song with the simulated player to a WAV, no devices needed:
   `cargo run --release -- --render demo.wav`

Use headphones or the interface's outputs. In the window: Play/Stop, practice speed (40–120 %,
set before pressing Play), click and guitar volume, input gain, a tone menu to audition any tone
("Follow song" = automatic switching), and **latency comp.**: after a run, if "avg timing" says you
are consistently late, set latency comp. to that number of ms.

### Lowest latency on Windows (ASIO)

By default Windows uses WASAPI (shared mode), which typically adds ~10–30 ms. For ASIO (the
interface's own driver): install LLVM (`winget install LLVM.LLVM`), download the Steinberg ASIO SDK,
set `CPAL_ASIO_DIR` to its folder, then `cargo run --release --features asio -- --asio --list-devices`.
macOS uses Core Audio, which is already low latency.

## Tests

`cargo test --release -- --nocapture` runs the whole engine offline with a synthetic plucked-string
guitar: pitch accuracy E2–C6, scoring of perfect/late/sloppy/skipped/wrong-note playing, half-speed
practice, tone switches landing on section starts, click-free crossfades, level matching between
tones and CPU cost.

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
- Note detection is single-note only (no chords), no bends/slides/hammer-ons detection yet.
- Tested only against a synthetic guitar, not a real one.

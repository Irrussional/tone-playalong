//! Core of the tone play-along prototype. Everything here is device independent so it can be
//! tested offline; `main.rs` only wires it to the sound card (cpal) and the window (egui).
pub mod engine;
pub mod pitch;
pub mod resample;
pub mod scoring;
pub mod settings;
pub mod song;
pub mod synth;
pub mod tone;

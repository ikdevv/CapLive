//! Developer check: streams a 16 kHz mono 16-bit WAV through the same pipeline
//! the app uses, in 100 ms chunks.
//!
//! cargo run --release -p captions-transcription --example transcribe_wav -- \
//!     ../models/ggml-base.en.bin speech.wav

use std::time::Instant;

use captions_transcription::{CaptionEvent, Streamer, StreamingConfig, WhisperRecognizer};

fn main() -> Result<(), String> {
    let mut args = std::env::args().skip(1);
    let (Some(model), Some(wav)) = (args.next(), args.next()) else {
        return Err("usage: transcribe_wav <model.bin> <16kHz-mono-16bit.wav>".into());
    };
    let bytes = std::fs::read(&wav).map_err(|e| e.to_string())?;
    let data = bytes
        .windows(4)
        .position(|w| w == b"data")
        .ok_or("not a WAV file")?;
    let mut samples: Vec<f32> = bytes[data + 8..]
        .chunks_exact(2)
        .map(|b| f32::from(i16::from_le_bytes([b[0], b[1]])) / 32768.0)
        .collect();
    samples.extend([0.0; 16_000]);

    let mut recognizer = WhisperRecognizer::load(model.as_ref())?;
    let mut streamer = Streamer::new(StreamingConfig::default());
    let started = Instant::now();
    for (index, chunk) in samples.chunks(1_600).enumerate() {
        streamer.push(chunk);
        for event in streamer.process(&mut recognizer)? {
            let at = (index + 1) as f32 / 10.0;
            match event {
                CaptionEvent::Final(text) => println!("[{at:5.1}s] FINAL   {text}"),
                CaptionEvent::Partial { stable, tentative } => {
                    println!("[{at:5.1}s] partial {stable} ‹{tentative}›")
                }
            }
        }
    }
    println!(
        "{:.1}s of audio processed in {:.1}s",
        samples.len() as f32 / 16_000.0,
        started.elapsed().as_secs_f32()
    );
    Ok(())
}

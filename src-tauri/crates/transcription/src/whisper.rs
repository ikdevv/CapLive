use std::path::Path;

use whisper_rs::{FullParams, SamplingStrategy, WhisperContext, WhisperContextParameters, WhisperState};

use crate::{Recognizer, Word, SAMPLE_RATE};

/// whisper.cpp ignores input shorter than one second.
const MIN_SAMPLES: usize = SAMPLE_RATE + SAMPLE_RATE / 10;

/// A loaded local whisper.cpp model. Uses Metal on macOS.
pub struct WhisperRecognizer {
    state: WhisperState,
    language: &'static str,
    threads: i32,
}

impl WhisperRecognizer {
    pub fn load(model: &Path) -> Result<Self, String> {
        // Keeps whisper.cpp from printing to stderr.
        whisper_rs::install_logging_hooks();
        let path = model.to_str().ok_or("model path is not valid UTF-8")?;
        let context = WhisperContext::new_with_params(path, WhisperContextParameters::default())
            .map_err(|e| format!("could not load model {path}: {e}"))?;
        let state = context.create_state().map_err(|e| e.to_string())?;
        // `*.en` models are English-only; others detect the language.
        let english = model.file_name().is_some_and(|n| n.to_string_lossy().contains(".en"));
        let cores = std::thread::available_parallelism().map_or(4, |n| n.get());
        Ok(Self {
            state,
            language: if english { "en" } else { "auto" },
            threads: cores.min(4) as i32,
        })
    }
}

impl Recognizer for WhisperRecognizer {
    fn transcribe(&mut self, samples: &[f32]) -> Result<Vec<Word>, String> {
        let mut params = FullParams::new(SamplingStrategy::Greedy { best_of: 1 });
        params.set_language(Some(self.language));
        params.set_n_threads(self.threads);
        params.set_no_context(true);
        params.set_token_timestamps(true);
        params.set_suppress_blank(true);
        params.set_suppress_nst(true);
        // No temperature fallback: retries cost too much latency.
        params.set_temperature_inc(0.0);
        params.set_print_special(false);
        params.set_print_progress(false);
        params.set_print_realtime(false);
        params.set_print_timestamps(false);

        let mut padded;
        let input = if samples.len() < MIN_SAMPLES {
            padded = samples.to_vec();
            padded.resize(MIN_SAMPLES, 0.0);
            &padded[..]
        } else {
            samples
        };
        // The encoder otherwise always processes 30 s. Shrinking its context to
        // the window (50 frames per second, plus a margin) cuts latency a lot.
        let frames = (input.len() * 50 / SAMPLE_RATE + 100).min(1500);
        params.set_audio_ctx((frames.div_ceil(64) * 64).min(1500) as i32);
        self.state.full(params, input).map_err(|e| e.to_string())?;

        let mut words: Vec<Word> = Vec::new();
        for segment in self.state.as_iter() {
            if segment.no_speech_probability() > 0.8 {
                continue;
            }
            let mut joining = false;
            for index in 0..segment.n_tokens() {
                let Some(token) = segment.get_token(index) else { continue };
                let Ok(text) = token.to_str_lossy() else { continue };
                // Control tokens such as [_BEG_] or <|endoftext|>.
                if text.starts_with("[_") || text.starts_with("<|") {
                    continue;
                }
                let data = token.token_data();
                let (start_ms, end_ms) = (data.t0.max(0) as u64 * 10, data.t1.max(0) as u64 * 10);
                match words.last_mut() {
                    Some(word) if joining && !text.starts_with(' ') => {
                        word.text.push_str(&text);
                        word.end_ms = end_ms;
                    }
                    _ => words.push(Word { text: text.trim().to_string(), start_ms, end_ms }),
                }
                joining = true;
            }
        }
        Ok(strip_annotations(words))
    }
}

/// Removes non-speech annotations like `[BLANK_AUDIO]` or `(upbeat music)`.
fn strip_annotations(words: Vec<Word>) -> Vec<Word> {
    let mut depth = 0usize;
    words
        .into_iter()
        .filter(|word| {
            let open = word.text.matches(['[', '(']).count();
            let close = word.text.matches([']', ')']).count();
            let inside = depth > 0 || open > 0;
            depth = (depth + open).saturating_sub(close);
            !inside && word.text.chars().any(char::is_alphanumeric)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_sound_annotations() {
        let words = "Hello [BLANK_AUDIO] (upbeat music) there ♪"
            .split(' ')
            .map(|t| Word { text: t.into(), start_ms: 0, end_ms: 0 })
            .collect();
        let left: Vec<String> = strip_annotations(words).into_iter().map(|w| w.text).collect();
        assert_eq!(left, ["Hello", "there"]);
    }
}

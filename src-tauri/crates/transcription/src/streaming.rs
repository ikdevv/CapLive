//! Turns a continuous audio stream into provisional and finalized captions.
//!
//! The recognizer only ever sees the audio that has not been finalized yet.
//! A word is *stable* once two consecutive passes agree on it. Text becomes
//! *final* at a sentence boundary inside the stable prefix, at a pause, or when
//! the window reaches its limit.

use crate::{Recognizer, Word, SAMPLE_RATE};

const SAMPLES_PER_MS: u64 = SAMPLE_RATE as u64 / 1000;
const FRAME: usize = 30 * SAMPLES_PER_MS as usize;

#[derive(Debug, Clone, PartialEq)]
pub enum CaptionEvent {
    /// Replaces the provisional line. Both empty clears it.
    Partial { stable: String, tentative: String },
    /// Appends a finished line; it will not change again. Also clears the
    /// provisional line, unless a `Partial` follows.
    Final(String),
}

#[derive(Debug, Clone)]
pub struct StreamingConfig {
    /// New audio required before the recognizer runs again.
    pub step_ms: u64,
    /// Trailing silence that ends an utterance.
    pub pause_ms: u64,
    /// Longest window before text is forced out.
    pub max_window_ms: u64,
    /// Audio kept before a cut so words are not clipped.
    pub overlap_ms: u64,
    /// RMS level below which a frame counts as silence. System audio is
    /// digital, so real silence is very close to zero.
    pub silence_rms: f32,
}

impl Default for StreamingConfig {
    fn default() -> Self {
        Self {
            step_ms: 700,
            pause_ms: 700,
            max_window_ms: 14_000,
            overlap_ms: 200,
            silence_rms: 0.003,
        }
    }
}

/// A word timed on the absolute stream clock, in samples.
#[derive(Debug, Clone)]
struct Timed {
    text: String,
    start: u64,
    end: u64,
}

pub struct Streamer {
    config: StreamingConfig,
    window: Vec<f32>,
    /// Stream position of `window[0]`.
    window_start: u64,
    /// Everything before this position has already been finalized.
    committed_end: u64,
    /// Last finalized words, to drop repeats caused by the overlap.
    committed_tail: Vec<String>,
    previous: Vec<Timed>,
    new_samples: usize,
    last_partial: (String, String),
}

impl Streamer {
    pub fn new(config: StreamingConfig) -> Self {
        Self {
            config,
            window: Vec::new(),
            window_start: 0,
            committed_end: 0,
            committed_tail: Vec::new(),
            previous: Vec::new(),
            new_samples: 0,
            last_partial: Default::default(),
        }
    }

    pub fn push(&mut self, samples: &[f32]) {
        self.window.extend_from_slice(samples);
        self.new_samples += samples.len();
        // Hard bound, in case recognition cannot keep up with the audio.
        let limit = self.samples(self.config.max_window_ms) * 2;
        if self.window.len() > limit {
            self.drop_front(self.window.len() - limit);
        }
    }

    /// Runs the recognizer if there is enough new speech.
    pub fn process(&mut self, recognizer: &mut dyn Recognizer) -> Result<Vec<CaptionEvent>, String> {
        if !self.has_speech(&self.window) {
            // Nothing to recognize: keep a short pre-roll and stay idle.
            let keep = self.samples(300);
            if self.window.len() > keep {
                self.drop_front(self.window.len() - keep);
            }
            self.new_samples = 0;
            return Ok(self.abandon());
        }

        let pause = self.samples(self.config.pause_ms);
        if self.window.len() > pause && !self.has_speech(&self.window[self.window.len() - pause..]) {
            return self.flush(recognizer);
        }

        if self.new_samples < self.samples(self.config.step_ms) {
            return Ok(Vec::new());
        }
        self.new_samples = 0;

        let mut words = self.recognize(recognizer)?;
        let agreed = self
            .previous
            .iter()
            .zip(&words)
            .take_while(|(a, b)| normalize(&a.text) == normalize(&b.text))
            .count();

        let mut events = Vec::new();
        // A sentence is only closed once speech continues after it, so a
        // full stop guessed at the edge of the window is not trusted.
        let sentence_end = (0..agreed)
            .rev()
            .find(|&i| i + 1 < words.len() && ends_sentence(&words[i].text));

        let mut committed = 0;
        if let Some(index) = sentence_end {
            committed = index + 1;
        } else if self.window.len() >= self.samples(self.config.max_window_ms) {
            committed = if agreed > 0 { agreed } else { words.len().saturating_sub(2) };
            if committed == 0 {
                self.drop_front(self.window.len() / 2);
            }
        }
        if committed > 0 {
            let rest = words.split_off(committed);
            events.push(self.commit(&words));
            words = rest;
        }

        let stable_count = agreed.saturating_sub(committed).min(words.len());
        let partial = (join(&words[..stable_count]), join(&words[stable_count..]));
        self.previous = words;
        self.emit_partial(partial, &mut events);
        Ok(events)
    }

    /// Finalizes whatever is in the window (pause, end of audio, or stop).
    pub fn flush(&mut self, recognizer: &mut dyn Recognizer) -> Result<Vec<CaptionEvent>, String> {
        let mut events = Vec::new();
        if self.has_speech(&self.window) {
            let words = self.recognize(recognizer)?;
            if !words.is_empty() {
                events.push(self.commit(&words));
            }
        }
        self.drop_front(self.window.len());
        self.new_samples = 0;
        events.extend(self.abandon());
        Ok(events)
    }

    /// Forgets all buffered audio and text, e.g. when captions are cleared.
    pub fn reset(&mut self) {
        self.drop_front(self.window.len());
        self.committed_tail.clear();
        self.previous.clear();
        self.new_samples = 0;
        self.last_partial = Default::default();
    }

    fn abandon(&mut self) -> Vec<CaptionEvent> {
        self.previous.clear();
        let mut events = Vec::new();
        self.emit_partial(Default::default(), &mut events);
        events
    }

    fn emit_partial(&mut self, partial: (String, String), events: &mut Vec<CaptionEvent>) {
        if partial != self.last_partial {
            self.last_partial = partial.clone();
            events.push(CaptionEvent::Partial { stable: partial.0, tentative: partial.1 });
        }
    }

    fn commit(&mut self, words: &[Timed]) -> CaptionEvent {
        let text = join(words);
        if let Some(last) = words.last() {
            self.committed_end = last.end;
            let from = words.len().saturating_sub(5);
            self.committed_tail = words[from..].iter().map(|w| normalize(&w.text)).collect();
            let cut = last
                .end
                .saturating_sub(self.samples(self.config.overlap_ms) as u64)
                .saturating_sub(self.window_start) as usize;
            self.drop_front(cut.min(self.window.len()));
        }
        // The provisional line is superseded; make sure the next one is sent.
        self.last_partial = Default::default();
        CaptionEvent::Final(text)
    }

    fn recognize(&mut self, recognizer: &mut dyn Recognizer) -> Result<Vec<Timed>, String> {
        let window_end = self.window_start + self.window.len() as u64;
        let mut words: Vec<Timed> = recognizer
            .transcribe(&self.window)?
            .into_iter()
            .map(|word: Word| Timed {
                start: (self.window_start + word.start_ms * SAMPLES_PER_MS).min(window_end),
                end: (self.window_start + word.end_ms * SAMPLES_PER_MS).min(window_end),
                text: word.text,
            })
            .filter(|word| (word.start + word.end) / 2 >= self.committed_end)
            .collect();

        // Word timestamps are approximate, so also drop text that repeats the
        // end of what was just finalized.
        let near = self.committed_end + self.samples(1_000) as u64;
        let longest = self.committed_tail.len().min(words.len());
        if let Some(repeated) = (1..=longest).rev().find(|&n| {
            words[0].start < near
                && self.committed_tail[self.committed_tail.len() - n..]
                    .iter()
                    .zip(&words[..n])
                    .all(|(tail, word)| *tail == normalize(&word.text))
        }) {
            words.drain(..repeated);
        }
        Ok(words)
    }

    fn has_speech(&self, samples: &[f32]) -> bool {
        // Three loud frames (90 ms) rules out clicks.
        samples
            .chunks(FRAME)
            .filter(|frame| {
                let energy: f32 = frame.iter().map(|s| s * s).sum();
                (energy / frame.len() as f32).sqrt() > self.config.silence_rms
            })
            .nth(2)
            .is_some()
    }

    fn drop_front(&mut self, count: usize) {
        self.window.drain(..count);
        self.window_start += count as u64;
    }

    fn samples(&self, ms: u64) -> usize {
        (ms * SAMPLES_PER_MS) as usize
    }
}

fn join(words: &[Timed]) -> String {
    words.iter().map(|w| w.text.as_str()).collect::<Vec<_>>().join(" ")
}

fn normalize(word: &str) -> String {
    word.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}

fn ends_sentence(word: &str) -> bool {
    let word = word.trim_end_matches(['"', '\'', ')']);
    let abbreviation = ["mr.", "mrs.", "ms.", "dr.", "st.", "vs.", "e.g.", "i.e."];
    word.ends_with(['.', '?', '!']) && !abbreviation.contains(&word.to_lowercase().as_str())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// "Hears" a fixed script: each word occupies 500 ms of the stream, and a
    /// word is recognized once the window covers it. The stream position of
    /// the window is recovered from the sample values.
    struct Script {
        words: Vec<&'static str>,
        calls: usize,
        longest_window: usize,
    }

    const WORD: usize = 500 * SAMPLES_PER_MS as usize;

    impl Recognizer for Script {
        fn transcribe(&mut self, samples: &[f32]) -> Result<Vec<Word>, String> {
            self.calls += 1;
            self.longest_window = self.longest_window.max(samples.len());
            let Some(first) = samples.iter().position(|s| *s != 0.0) else {
                return Ok(Vec::new());
            };
            let start = (samples[first] * 1e7).round() as usize - 1_000_000 - first;
            Ok(self
                .words
                .iter()
                .enumerate()
                .filter(|(i, _)| {
                    let middle = i * WORD + WORD / 2;
                    middle >= start && (i + 1) * WORD <= start + samples.len()
                })
                .map(|(i, text)| Word {
                    text: (*text).to_string(),
                    start_ms: ((i * WORD).saturating_sub(start) / 16) as u64,
                    end_ms: (((i + 1) * WORD - start) / 16) as u64,
                })
                .collect())
        }
    }

    fn script(text: &'static str) -> Script {
        Script { words: text.split(' ').collect(), calls: 0, longest_window: 0 }
    }

    /// Loud audio whose values encode the absolute sample position.
    fn speech(from: usize, len: usize) -> Vec<f32> {
        (from..from + len).map(|i| (1_000_000 + i) as f32 / 1e7).collect()
    }

    fn run(streamer: &mut Streamer, rec: &mut Script, audio: &[f32]) -> Vec<CaptionEvent> {
        audio
            .chunks(100 * SAMPLES_PER_MS as usize)
            .flat_map(|chunk| {
                streamer.push(chunk);
                streamer.process(rec).unwrap()
            })
            .collect()
    }

    fn finals(events: &[CaptionEvent]) -> Vec<&str> {
        events
            .iter()
            .filter_map(|e| match e {
                CaptionEvent::Final(text) => Some(text.as_str()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn silence_never_reaches_the_recognizer() {
        let mut streamer = Streamer::new(StreamingConfig::default());
        let mut rec = script("hello");
        assert!(run(&mut streamer, &mut rec, &vec![0.0; SAMPLE_RATE * 60]).is_empty());
        assert_eq!(rec.calls, 0);
        assert!(streamer.window.len() <= SAMPLE_RATE / 2);
    }

    #[test]
    fn splits_sentences_without_duplicates_and_finalizes_on_pause() {
        let mut streamer = Streamer::new(StreamingConfig::default());
        let mut rec = script("The cat sat down. Then it slept all day. Good night.");
        let mut audio = speech(0, rec.words.len() * WORD);
        audio.extend(vec![0.0; SAMPLE_RATE * 2]);
        let events = run(&mut streamer, &mut rec, &audio);

        let lines = finals(&events);
        assert_eq!(lines.join(" "), "The cat sat down. Then it slept all day. Good night.");
        assert!(lines.len() >= 2, "{lines:?}");
        assert!(events.iter().any(
            |e| matches!(e, CaptionEvent::Partial { stable, .. } if !stable.is_empty())
        ));
        // The last final also clears the provisional line, so nothing follows it.
        assert_eq!(events.last(), Some(&CaptionEvent::Final("Good night.".into())));
    }

    #[test]
    fn window_stays_bounded_without_punctuation() {
        let mut streamer = Streamer::new(StreamingConfig::default());
        let text: &'static str = Box::leak(
            (0..120).map(|i| format!("w{i}")).collect::<Vec<_>>().join(" ").into_boxed_str(),
        );
        let mut rec = script(text);
        let mut events = run(&mut streamer, &mut rec, &speech(0, 120 * WORD));
        events.extend(streamer.flush(&mut rec).unwrap());

        assert_eq!(finals(&events).join(" "), text);
        assert!(rec.longest_window <= 15 * SAMPLE_RATE, "{}", rec.longest_window);
    }

    #[test]
    fn abbreviations_do_not_end_sentences() {
        assert!(ends_sentence("done."));
        assert!(ends_sentence("really?\""));
        assert!(!ends_sentence("Dr."));
        assert!(!ends_sentence("and,"));
    }
}

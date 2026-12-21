use crate::SAMPLE_RATE;

/// Streaming mono resampler to [`SAMPLE_RATE`].
///
/// ScreenCaptureKit is asked for 16 kHz mono directly, so this is normally a
/// pass-through; it covers the case where the OS delivers another rate.
/// Downsampling averages over one output period (a cheap anti-alias filter).
pub struct Resampler {
    input_rate: u32,
    /// Input samples per output sample.
    step: f64,
    pending: Vec<f32>,
    position: f64,
}

impl Resampler {
    pub fn new(input_rate: u32) -> Self {
        Self {
            input_rate,
            step: f64::from(input_rate) / f64::from(SAMPLE_RATE),
            pending: Vec::new(),
            position: 0.0,
        }
    }

    pub fn input_rate(&self) -> u32 {
        self.input_rate
    }

    pub fn process(&mut self, input: &[f32]) -> Vec<f32> {
        if self.input_rate == SAMPLE_RATE {
            return input.to_vec();
        }
        self.pending.extend_from_slice(input);
        let width = self.step.max(1.0);
        let mut output = Vec::with_capacity((self.pending.len() as f64 / self.step) as usize + 1);
        while self.position + width < self.pending.len() as f64 {
            output.push(if self.step > 1.0 {
                self.average(self.position, self.position + width)
            } else {
                let index = self.position as usize;
                let fraction = (self.position - index as f64) as f32;
                self.pending[index] * (1.0 - fraction) + self.pending[index + 1] * fraction
            });
            self.position += self.step;
        }
        let consumed = (self.position as usize).min(self.pending.len());
        self.pending.drain(..consumed);
        self.position -= consumed as f64;
        output
    }

    /// Area-weighted mean of the input over `[start, end)`.
    fn average(&self, start: f64, end: f64) -> f32 {
        let mut sum = 0.0;
        let mut index = start as usize;
        while (index as f64) < end {
            let overlap = end.min(index as f64 + 1.0) - start.max(index as f64);
            sum += f64::from(self.pending[index]) * overlap;
            index += 1;
        }
        (sum / (end - start)) as f32
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn passes_through_16k() {
        assert_eq!(Resampler::new(16_000).process(&[0.1, 0.2]), vec![0.1, 0.2]);
    }

    #[test]
    fn downsamples_48k_in_chunks_without_losing_time() {
        let mut resampler = Resampler::new(48_000);
        let produced: usize = (0..100).map(|_| resampler.process(&[0.5; 481]).len()).sum();
        assert!((produced as i64 - 16_033).abs() <= 2, "{produced}");
    }

    #[test]
    fn keeps_level() {
        for rate in [8_000, 44_100, 48_000] {
            let output = Resampler::new(rate).process(&vec![0.25; rate as usize]);
            assert!(output.iter().all(|sample| (sample - 0.25).abs() < 1e-5));
        }
    }
}

//! Turning two device streams into one mono 48 kHz track.
//! Each stream callback downmixes and resamples into its own queue; every tick the monitor thread
//! takes the same number of samples from both queues (by wall clock) and sums them.

use std::collections::VecDeque;

pub const RATE: u32 = 48_000;

/// Stateful linear resampler, mono.
// shortcut: linear interpolation (fine for speech to transcribe); use a windowed-sinc resampler if music quality matters.
pub struct Linear {
    step: f64, // input samples per output sample
    pos: f64,  // next output position in input samples; -1..0 = between `prev` and the chunk's first sample
    prev: f32,
}

impl Linear {
    pub fn new(in_rate: u32) -> Self {
        Self { step: in_rate as f64 / RATE as f64, pos: 0.0, prev: 0.0 }
    }

    pub fn process(&mut self, input: &[f32], out: &mut VecDeque<f32>) {
        let n = input.len();
        if n == 0 {
            return;
        }
        let at = |i: isize| if i < 0 { self.prev } else { input[i as usize] };
        while self.pos < (n - 1) as f64 {
            let i = self.pos.floor() as isize;
            let frac = (self.pos - i as f64) as f32;
            out.push_back(at(i) * (1.0 - frac) + at(i + 1) * frac);
            self.pos += self.step;
        }
        self.pos -= n as f64;
        self.prev = input[n - 1];
    }
}

/// Interleaved frames → mono (average of the channels).
pub fn downmix(data: &[f32], channels: usize) -> Vec<f32> {
    data.chunks(channels).map(|f| f.iter().sum::<f32>() / f.len() as f32).collect()
}

/// Takes exactly `n` samples from the front of `q`: zeros when it is short (the loopback sends nothing
/// while the PC is silent), and drops the oldest when it runs more than `max_lag` ahead (clock drift).
pub fn take(q: &mut VecDeque<f32>, n: usize, max_lag: usize) -> Vec<f32> {
    if q.len() > n + max_lag {
        q.drain(..q.len() - n - max_lag);
    }
    let mut out: Vec<f32> = q.drain(..n.min(q.len())).collect();
    out.resize(n, 0.0);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(r: &mut Linear, chunks: &[&[f32]]) -> Vec<f32> {
        let mut q = VecDeque::new();
        chunks.iter().for_each(|c| r.process(c, &mut q));
        q.into()
    }

    #[test]
    fn same_rate_passes_through_one_sample_late() {
        let mut r = Linear::new(RATE);
        assert_eq!(run(&mut r, &[&[1.0, 2.0, 3.0], &[4.0, 5.0]]), [1.0, 2.0, 3.0, 4.0]);
    }

    #[test]
    fn upsampling_interpolates_across_chunks() {
        let mut r = Linear::new(RATE / 2);
        assert_eq!(run(&mut r, &[&[0.0, 2.0], &[4.0]]), [0.0, 1.0, 2.0, 3.0]);
    }

    #[test]
    fn rate_44100_gives_48000_per_second() {
        let mut r = Linear::new(44_100);
        let out = run(&mut r, &[&vec![0.5; 44_100]]);
        assert!((out.len() as i64 - 48_000).abs() <= 2, "{}", out.len());
    }

    #[test]
    fn downmix_averages_channels() {
        assert_eq!(downmix(&[1.0, 0.0, 0.5, 0.5], 2), [0.5, 0.5]);
    }

    #[test]
    fn take_pads_and_drops() {
        let mut q: VecDeque<f32> = [1.0, 2.0].into();
        assert_eq!(take(&mut q, 4, 10), [1.0, 2.0, 0.0, 0.0]);
        let mut q: VecDeque<f32> = (0..10).map(|i| i as f32).collect();
        // 10 queued, want 2, at most 3 ahead: the 5 oldest are dropped.
        assert_eq!(take(&mut q, 2, 3), [5.0, 6.0]);
        assert_eq!(q.len(), 3);
    }
}

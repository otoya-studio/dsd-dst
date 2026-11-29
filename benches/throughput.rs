//! Decoding speed, as a multiple of real time, for stereo DSD64, DSD128 and DSD256.
//!
//! ```text
//! cargo bench --bench throughput
//! ```
//!
//! The frames come from the tests' encoder with a 32-tap filter: the decoder's work per bit
//! grows with the filter length, and 32 taps is a typical length for real files. A plain
//! timing loop keeps the crate free of dependencies; the fastest of a few runs counts.

#[path = "../tests/support/mod.rs"]
mod support;

use std::hint::black_box;
use std::time::{Duration, Instant};

use dsd_dst::{Decoder, DSD64_RATE, FRAMES_PER_SECOND};
use support::{encode, sigma_delta, Setup};

/// Seconds of audio per run.
const SECONDS: u32 = 2;
/// Runs per case; the fastest counts.
const RUNS: usize = 5;

fn main() {
    for multiple in [1, 2, 4] {
        let rate = DSD64_RATE * multiple;
        let mut decoder = Decoder::new(rate, 2).expect("a DST rate");
        let dsd = sigma_delta(2, decoder.bytes_per_channel(), 0);
        let mut setup = Setup::simple(2);
        setup.filters[0] = (0..32)
            .map(|t| 200 / (t + 1) * if t % 2 == 0 { 1 } else { -1 })
            .collect();
        let frame = encode(&dsd, 2, &setup);
        let mut out = vec![0; decoder.frame_bytes()];
        let frames = SECONDS * FRAMES_PER_SECOND;
        let best = (0..RUNS)
            .map(|_| {
                let start = Instant::now();
                for _ in 0..frames {
                    decoder
                        .decode(black_box(&frame), &mut out)
                        .expect("decodes");
                    black_box(&out);
                }
                start.elapsed()
            })
            .min()
            .unwrap_or(Duration::MAX);
        println!(
            "DSD{:<4} stereo: {:6.1}× real time",
            64 * multiple,
            f64::from(SECONDS) / best.as_secs_f64()
        );
    }
}

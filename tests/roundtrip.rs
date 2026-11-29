//! Frames written by an independent encoder (`support`) decode back to the DSD they were made
//! from, for every way DST lets a frame describe its tables.

mod support;

use dsd_dst::{Decoder, Error, DSD64_RATE};
use support::{encode, sigma_delta, Coding, Setup};

fn round_trip(rate: u32, channels: usize, setup: &Setup) {
    let mut decoder = Decoder::new(rate, channels).unwrap();
    let mut out = vec![0; decoder.frame_bytes()];
    for start in [0, 7] {
        let dsd = sigma_delta(channels, decoder.bytes_per_channel(), start * 1000);
        let frame = encode(&dsd, channels, setup);
        decoder.decode(&frame, &mut out).unwrap();
        assert!(out == dsd, "frame from bit {start}000 decodes to its DSD");
    }
}

#[test]
fn stereo_dsd64_with_one_filter() {
    round_trip(DSD64_RATE, 2, &Setup::simple(2));
}

#[test]
fn mono_and_six_channels_and_other_rates() {
    round_trip(DSD64_RATE, 1, &Setup::simple(1));
    round_trip(DSD64_RATE * 2, 6, &Setup::simple(6));
    round_trip(3_072_000, 2, &Setup::simple(2));
}

#[test]
fn filters_and_tables_per_channel() {
    let mut setup = Setup::simple(3);
    setup.filters.push(vec![-200, 90, 40, -3]);
    setup
        .filters
        .push((0..128).map(|t| (64 - t) * 3 % 255).collect());
    setup.filter_of = vec![0, 1, 2];
    setup.probabilities.push(vec![128, 64, 32, 16, 8, 4, 2, 1]);
    setup.probability_of = Some(vec![0, 1, 0]);
    round_trip(DSD64_RATE, 3, &setup);
    setup.filter_of = vec![0, 1, 0];
    setup.filters.pop();
    round_trip(DSD64_RATE, 3, &setup);
}

#[test]
fn half_probability_at_the_start() {
    let mut setup = Setup::simple(2);
    setup.half_probability = vec![true, false];
    round_trip(DSD64_RATE, 2, &setup);
}

#[test]
fn predicted_tables_of_every_method() {
    for method in 0..3 {
        for low_bits in [0, 3, 7] {
            let mut setup = Setup::simple(2);
            setup.filters[0] = (0..40).map(|t| 255 - t * 12).collect();
            setup.filter_coding = Coding::Predicted { method, low_bits };
            setup.probabilities[0] = (0..64).map(|i| 128 - 2 * i).collect();
            setup.probability_coding = Coding::Predicted { method, low_bits };
            round_trip(DSD64_RATE, 2, &setup);
        }
    }
}

#[test]
fn damaged_frames_fail_or_decode_without_panicking() {
    let mut decoder = Decoder::new(DSD64_RATE, 2).unwrap();
    let dsd = sigma_delta(2, decoder.bytes_per_channel(), 0);
    let frame = encode(&dsd, 2, &Setup::simple(2));
    let mut out = vec![0; decoder.frame_bytes()];
    for cut in [1, 2, 5, 20, frame.len() / 2] {
        let _ = decoder.decode(&frame[..cut], &mut out);
    }
    assert_eq!(decoder.decode(&frame[..1], &mut out), Err(Error::Truncated));
    let mut state = 0x2545_F491_4F6C_DD1Du64;
    for _ in 0..200 {
        let mut damaged = frame.clone();
        for _ in 0..4 {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            let at = (state >> 8) as usize % damaged.len();
            damaged[at] ^= 1 << (state % 8);
        }
        let _ = decoder.decode(&damaged, &mut out);
    }
    // The decoder keeps no state between frames that a damaged one could spoil.
    decoder.decode(&frame, &mut out).unwrap();
    assert!(out == dsd);
}

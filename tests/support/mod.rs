//! A small DST encoder for the tests and the benchmark: it writes coded frames with the
//! tables it is given (it does not search for good ones), so a round trip through
//! [`dsd_dst::Decoder`] checks the decoder against an independent writer of the format.

#![allow(dead_code)]

/// Bits, most significant first.
#[derive(Default)]
pub struct BitWriter {
    bits: Vec<u8>,
}

impl BitWriter {
    pub fn bit(&mut self, bit: bool) {
        self.bits.push(u8::from(bit));
    }

    pub fn bits(&mut self, value: u32, n: u32) {
        for i in (0..n).rev() {
            self.bit(value >> i & 1 == 1);
        }
    }

    pub fn signed(&mut self, value: i32, n: u32) {
        self.bits(value as u32 & ((1u32 << n) - 1), n);
    }

    pub fn rice(&mut self, value: i32, k: u32) {
        let magnitude = value.unsigned_abs();
        for _ in 0..magnitude >> k {
            self.bit(false);
        }
        self.bit(true);
        self.bits(magnitude & ((1 << k) - 1), k);
        if magnitude != 0 {
            self.bit(value < 0);
        }
    }

    pub fn bytes(&self) -> Vec<u8> {
        self.bits
            .chunks(8)
            .map(|byte| {
                byte.iter()
                    .enumerate()
                    .fold(0u8, |acc, (i, &bit)| acc | bit << (7 - i))
            })
            .collect()
    }
}

/// How a table is written.
#[derive(Clone, Copy)]
pub enum Coding {
    Plain,
    /// Predicted with method 0, 1 or 2, residuals as Rice codes with this many low bits.
    Predicted {
        method: usize,
        low_bits: u32,
    },
}

/// The tables and switches of one frame.
#[derive(Clone)]
pub struct Setup {
    /// Prediction filters (taps of 9 bits, 1 to 128 of them).
    pub filters: Vec<Vec<i32>>,
    /// The filter of each channel; channel 0 uses filter 0, a new filter is the next number.
    pub filter_of: Vec<usize>,
    pub filter_coding: Coding,
    /// Probability tables (1 to 128 each, 1 to 64 entries).
    pub probabilities: Vec<Vec<i32>>,
    /// The table of each channel; `None` shares the filters' mapping.
    pub probability_of: Option<Vec<usize>>,
    pub probability_coding: Coding,
    pub half_probability: Vec<bool>,
}

impl Setup {
    /// One filter and one probability table for every channel.
    pub fn simple(channels: usize) -> Self {
        Self {
            filters: vec![vec![120, -60, 30, -15, 8, -4, 2, -1, 1, 0, -1]],
            filter_of: vec![0; channels],
            filter_coding: Coding::Plain,
            probabilities: vec![(0..64).map(|i| (100 - i).max(1)).collect()],
            probability_of: None,
            probability_coding: Coding::Plain,
            half_probability: vec![false; channels],
        }
    }
}

const FILTER_PREDICTORS: [&[i32]; 3] = [&[-8], &[-16, 8], &[-9, -5, 6]];
const PROBABILITY_PREDICTORS: [&[i32]; 3] = [&[-8], &[-16, 8], &[-24, 24, -8]];

fn mapping(out: &mut BitWriter, of: &[usize]) {
    if of.iter().all(|&table| table == 0) {
        out.bit(true);
        return;
    }
    out.bit(false);
    let mut count = 1usize;
    for &table in &of[1..] {
        let width = usize::BITS - count.leading_zeros();
        out.bits(table as u32, width);
        if table == count {
            count += 1;
        }
    }
}

fn tables(
    out: &mut BitWriter,
    tables: &[Vec<i32>],
    coding: Coding,
    length_bits: u32,
    value_bits: u32,
    signed: bool,
    predictors: [&[i32]; 3],
) {
    let plain = |out: &mut BitWriter, value: i32| {
        if signed {
            out.signed(value, value_bits);
        } else {
            out.bits((value - 1) as u32, value_bits);
        }
    };
    for values in tables {
        out.bits(values.len() as u32 - 1, length_bits);
        match coding {
            Coding::Plain => {
                out.bit(false);
                for &value in values {
                    plain(out, value);
                }
            }
            Coding::Predicted { method, low_bits } => {
                out.bit(true);
                out.bits(method as u32, 2);
                let weights = predictors[method];
                for &value in values.iter().take(weights.len()) {
                    plain(out, value);
                }
                out.bits(low_bits, 3);
                for at in weights.len()..values.len() {
                    let prediction: i32 = weights
                        .iter()
                        .enumerate()
                        .map(|(k, weight)| weight * values[at - k - 1])
                        .sum();
                    let residual = if prediction >= 0 {
                        values[at] + (prediction + 4) / 8
                    } else {
                        values[at] - (-prediction + 3) / 8
                    };
                    out.rice(residual, low_bits);
                }
            }
        }
    }
}

/// The arithmetic encoder matching DST's decoder: the code so far as bits, its last 12 the
/// low end of the current interval.
struct ArithmeticEncoder {
    a: u32,
    code: Vec<u8>,
}

impl ArithmeticEncoder {
    fn new() -> Self {
        Self {
            a: 4095,
            code: vec![0; 12],
        }
    }

    fn add(&mut self, mut value: u32) {
        let mut at = self.code.len();
        while value > 0 {
            at -= 1;
            let sum = u32::from(self.code[at]) + (value & 1);
            self.code[at] = (sum & 1) as u8;
            value = (value >> 1) + (sum >> 1);
        }
    }

    fn encode(&mut self, bit: bool, p: u32) {
        let k = (self.a >> 8) | ((self.a >> 7) & 1);
        let q = k * p;
        let rest = self.a - q;
        if bit {
            self.a = rest;
        } else {
            self.add(rest);
            self.a = q;
        }
        while self.a < 2048 {
            self.a <<= 1;
            self.code.push(0);
        }
    }
}

/// Encodes one frame of `dsd` (interleaved by channel, MSB first, `channels` ×
/// `bits_per_frame / 8` bytes) with `setup`.
pub fn encode(dsd: &[u8], channels: usize, setup: &Setup) -> Vec<u8> {
    let bits_per_frame = dsd.len() / channels * 8;
    let mut out = BitWriter::default();
    out.bit(true); // coded
    out.bits(0b111, 3); // one segment, shared by filters and probabilities
    out.bit(setup.probability_of.is_none());
    mapping(&mut out, &setup.filter_of);
    if let Some(of) = &setup.probability_of {
        mapping(&mut out, of);
    }
    for &half in &setup.half_probability {
        out.bit(half);
    }
    tables(
        &mut out,
        &setup.filters,
        setup.filter_coding,
        7,
        9,
        true,
        FILTER_PREDICTORS,
    );
    tables(
        &mut out,
        &setup.probabilities,
        setup.probability_coding,
        6,
        7,
        false,
        PROBABILITY_PREDICTORS,
    );
    out.bit(false);

    let probability_of = setup.probability_of.as_ref().unwrap_or(&setup.filter_of);
    let mut coder = ArithmeticEncoder::new();
    let first = (setup.filters[0][0] & 127) as u8;
    coder.encode(false, u32::from(first.reverse_bits() >> 1) + 1);
    let mut history = [u128::from_le_bytes([0xAA; 16]); 6];
    for bit in 0..bits_per_frame {
        for channel in 0..channels {
            let taps = &setup.filters[setup.filter_of[channel]];
            let sum: i32 = taps
                .iter()
                .enumerate()
                .map(|(t, &tap)| {
                    if history[channel] >> t & 1 == 1 {
                        tap
                    } else {
                        -tap
                    }
                })
                .sum();
            let prediction = sum as i16;
            let value = dsd[bit / 8 * channels + channel] >> (7 - bit % 8) & 1 == 1;
            let residual = value != (prediction < 0);
            let probability = if setup.half_probability[channel] && bit < taps.len() {
                128
            } else {
                let table = &setup.probabilities[probability_of[channel]];
                let index = (i32::from(prediction).unsigned_abs() >> 3) as usize;
                table[index.min(table.len() - 1)] as u32
            };
            coder.encode(residual, probability);
            history[channel] = history[channel] << 1 | u128::from(value);
        }
    }
    // The arithmetic code follows the side information without byte alignment.
    out.bits.extend_from_slice(&coder.code);
    out.bytes()
}

/// `bytes_per_channel` bytes of each of `channels` channels of DSD: a first-order
/// sigma-delta modulation of a sine per channel (its frequency in cycles per 1000 bits),
/// interleaved by channel, MSB first.
pub fn sigma_delta(channels: usize, bytes_per_channel: usize, start_bit: usize) -> Vec<u8> {
    let mut out = vec![0u8; channels * bytes_per_channel];
    for channel in 0..channels {
        let mut integrator = 0.0f64;
        let cycles = 1.0 + channel as f64;
        for bit in 0..bytes_per_channel * 8 {
            let t = (start_bit + bit) as f64;
            let x = 0.5 * (t * cycles / 1000.0 * std::f64::consts::TAU).sin();
            let y = if integrator >= 0.0 { 1.0 } else { -1.0 };
            integrator += x - y;
            if y > 0.0 {
                out[bit / 8 * channels + channel] |= 1 << (7 - bit % 8);
            }
        }
    }
    out
}

//! Decoding of DST, Direct Stream Transfer: the lossless compression of 1-bit DSD audio
//! used on SACDs and in DSDIFF (`.dff`) files whose sound data is a `DST ` chunk.
//!
//! A DST stream is a series of frames, each 1/75 of a second of every channel. A
//! [`Decoder`] turns one frame into the plain DSD bytes it stands for, laid out as in an
//! uncompressed DSDIFF file: interleaved by channel one byte at a time, the earliest bit of
//! each byte its most significant.
//!
//! Each frame is either stored plainly or coded: a prediction filter per channel guesses the
//! next bit from the last 128, and an arithmetic decoder, driven by a probability table
//! indexed by how sure that guess is, says where the guess was wrong. Frames are independent
//! of each other, so decoding may start at any frame (seeking).
//!
//! The frames themselves come from the container: in DSDIFF, the `DSTF` chunks inside the
//! `DST ` chunk, one frame each.
//!
//! # Example
//!
//! ```
//! use dsd_dst::{Decoder, DSD64_RATE};
//!
//! let mut decoder = Decoder::new(DSD64_RATE, 2)?;
//! assert_eq!(decoder.frame_bytes(), 9408);
//!
//! // A frame stored plainly: one header byte, then the DSD bytes as they are.
//! let mut frame = vec![0x00];
//! frame.extend(std::iter::repeat(0x69).take(9408));
//! let mut dsd = vec![0; decoder.frame_bytes()];
//! decoder.decode(&frame, &mut dsd)?;
//! assert!(dsd.iter().all(|&byte| byte == 0x69));
//! # Ok::<(), dsd_dst::Error>(())
//! ```
//!
//! # What it does not do
//!
//! - **Segmented frames.** DST lets a frame switch filters or probability tables part way
//!   through a channel. Encoders in practice send one segment per channel; a frame with more
//!   is refused with [`Error::Unsupported`].
//! - **Containers.** Reading DSDIFF chunks or SACD sectors is the caller's part.
//! - **Checksums.** DSDIFF's optional `DSTC` chunks (a CRC per frame) are not checked.

#![cfg_attr(not(test), deny(clippy::unwrap_used, clippy::expect_used))]

mod bits;
mod coder;
mod tables;

use std::fmt;

use bits::BitReader;
use coder::ArithmeticDecoder;
use tables::{Tables, FILTERS, MAX_ELEMENTS, PROBABILITIES};

/// The DSD64 rate (64 × 44.1 kHz), in Hz.
pub const DSD64_RATE: u32 = 2_822_400;
/// Frames per second of a DST stream.
pub const FRAMES_PER_SECOND: u32 = 75;
/// DSD silence (`01101001`): the byte a short plainly stored frame is padded with.
pub const DSD_SILENCE: u8 = 0x69;
/// The most channels a DST stream may carry.
pub const MAX_CHANNELS: usize = 6;

/// Errors of [`Decoder::new`] and [`Decoder::decode`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// The channel count is 0 or above [`MAX_CHANNELS`].
    UnsupportedChannels(usize),
    /// The rate does not split into whole bytes per frame (it must be a multiple of 600 Hz).
    UnsupportedRate(u32),
    /// The output slice is not [`Decoder::frame_bytes`] long.
    OutputSize {
        /// The length the decoder needs.
        expected: usize,
        /// The length passed.
        actual: usize,
    },
    /// The frame is empty or ends inside its side information.
    Truncated,
    /// The frame breaks DST's rules (a reserved bit set, a table out of range, …).
    Invalid(&'static str),
    /// The frame uses a part of DST this decoder does not handle (segmentation).
    Unsupported(&'static str),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnsupportedChannels(channels) => {
                write!(f, "{channels} channels (DST carries 1 to {MAX_CHANNELS})")
            }
            Self::UnsupportedRate(rate) => {
                write!(
                    f,
                    "a DSD rate of {rate} Hz gives no whole bytes per DST frame"
                )
            }
            Self::OutputSize { expected, actual } => {
                write!(f, "output of {actual} bytes for a frame of {expected}")
            }
            Self::Truncated => f.write_str("DST frame cut off"),
            Self::Invalid(what) => write!(f, "invalid DST frame: {what}"),
            Self::Unsupported(what) => write!(f, "unsupported DST frame: {what}"),
        }
    }
}

impl std::error::Error for Error {}

/// Filter taps folded into one lookup per 8 taps: entry `[table][group][history byte]` is the
/// sum of the group's 8 taps, each signed by its bit of the history (1 = +, 0 = −).
type FilterLookup = [[[i16; 256]; 16]; MAX_ELEMENTS];

/// A DST decoder for one stream: its rate and channel count fix the frame size.
pub struct Decoder {
    channels: usize,
    /// Bits per channel and frame.
    bits_per_frame: usize,
    filters: Tables,
    probabilities: Tables,
    lookup: Box<FilterLookup>,
}

impl fmt::Debug for Decoder {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Decoder")
            .field("channels", &self.channels)
            .field("bits_per_frame", &self.bits_per_frame)
            .finish_non_exhaustive()
    }
}

impl Decoder {
    /// A decoder for `channels` channels of DSD at `dsd_rate` Hz (2 822 400 for DSD64).
    ///
    /// # Errors
    ///
    /// [`Error::UnsupportedChannels`] for 0 or more than [`MAX_CHANNELS`] channels,
    /// [`Error::UnsupportedRate`] for a rate that does not split into whole bytes per frame.
    pub fn new(dsd_rate: u32, channels: usize) -> Result<Self, Error> {
        if !(1..=MAX_CHANNELS).contains(&channels) {
            return Err(Error::UnsupportedChannels(channels));
        }
        if dsd_rate == 0 || !dsd_rate.is_multiple_of(FRAMES_PER_SECOND * 8) {
            return Err(Error::UnsupportedRate(dsd_rate));
        }
        Ok(Self {
            channels,
            bits_per_frame: (dsd_rate / FRAMES_PER_SECOND) as usize,
            filters: Tables::new(),
            probabilities: Tables::new(),
            lookup: Box::new([[[0; 256]; 16]; MAX_ELEMENTS]),
        })
    }

    /// The channel count.
    pub fn channels(&self) -> usize {
        self.channels
    }

    /// DSD bytes per channel in one frame (4704 for DSD64).
    pub fn bytes_per_channel(&self) -> usize {
        self.bits_per_frame / 8
    }

    /// DSD bytes one frame decodes to, all channels (9408 for stereo DSD64).
    pub fn frame_bytes(&self) -> usize {
        self.bytes_per_channel() * self.channels
    }

    /// Decodes one frame into `out`, [`Decoder::frame_bytes`] long: the DSD bytes interleaved
    /// by channel, the earliest bit of each byte its most significant. A plainly stored frame
    /// shorter than that is padded with DSD silence ([`DSD_SILENCE`]), as FFmpeg does: zero
    /// bytes would be a full negative excursion, a click at the end of a track.
    ///
    /// # Errors
    ///
    /// [`Error::OutputSize`] for an `out` of the wrong length, [`Error::Truncated`],
    /// [`Error::Invalid`] or [`Error::Unsupported`] for a frame that cannot be decoded; `out`
    /// is then left in an unspecified state.
    pub fn decode(&mut self, frame: &[u8], out: &mut [u8]) -> Result<(), Error> {
        let expected = self.frame_bytes();
        if out.len() != expected {
            return Err(Error::OutputSize {
                expected,
                actual: out.len(),
            });
        }
        let mut reader = BitReader::new(frame);
        if frame.is_empty() {
            return Err(Error::Truncated);
        }
        if !reader.bit() {
            // Stored plainly: a reserved bit, six zero bits, then the bytes.
            reader.bit();
            if reader.bits(6) != 0 {
                return Err(Error::Invalid("reserved bits set"));
            }
            let stored = &frame[1..];
            let used = stored.len().min(expected);
            out[..used].copy_from_slice(&stored[..used]);
            out[used..].fill(DSD_SILENCE);
            return Ok(());
        }
        self.read_side_info(&mut reader)?;
        self.decode_bits(&mut reader, out)
    }

    /// Segmentation, mapping, the half-probability flags (returned through `self`) and the
    /// tables.
    fn read_side_info(&mut self, reader: &mut BitReader<'_>) -> Result<(), Error> {
        // Filters and probabilities share one segmentation, every channel has the same, and
        // it is one segment: the channel's end.
        if !reader.bit() {
            return Err(Error::Unsupported("separate segmentation of probabilities"));
        }
        if !reader.bit() {
            return Err(Error::Unsupported("segmentation per channel"));
        }
        if !reader.bit() {
            return Err(Error::Unsupported("several segments in a channel"));
        }
        let same_mapping = reader.bit();
        self.filters.read_mapping(reader, self.channels)?;
        if same_mapping {
            self.probabilities.count = self.filters.count;
            self.probabilities.of_channel = self.filters.of_channel;
        } else {
            self.probabilities.read_mapping(reader, self.channels)?;
        }
        reader.overrun()
    }

    fn decode_bits(&mut self, reader: &mut BitReader<'_>, out: &mut [u8]) -> Result<(), Error> {
        let channels = self.channels;
        let mut half_probability = [false; MAX_CHANNELS];
        for flag in half_probability.iter_mut().take(channels) {
            *flag = reader.bit();
        }
        self.filters.read(reader, &FILTERS)?;
        self.probabilities.read(reader, &PROBABILITIES)?;
        if reader.bit() {
            return Err(Error::Invalid("arithmetic code starts with a set bit"));
        }
        reader.overrun()?;
        self.build_lookup();

        let mut coder = ArithmeticDecoder::start(reader);
        // The first symbol is a fixed one the encoder spends to start up; its value is unused.
        coder.decode(reader, start_probability(self.filters.values[0][0]));

        // The last 128 bits of each channel, the newest in bit 0, started as 1010… (0xAA).
        let mut history = [u128::from_le_bytes([0xAA; 16]); MAX_CHANNELS];
        // Lookup groups in use per filter: the taps past a filter's length are zero.
        let mut groups = [0usize; MAX_ELEMENTS];
        for (table, used) in groups.iter_mut().enumerate().take(self.filters.count) {
            *used = self.filters.lengths[table].div_ceil(8);
        }
        out.fill(0);
        for bit in 0..self.bits_per_frame {
            let byte = bit / 8 * channels;
            let shift = 7 - bit % 8;
            for channel in 0..channels {
                let filter = self.filters.of_channel[channel];
                let lookup = &self.lookup[filter];
                let past = history[channel];
                let sum: i32 = (0..groups[filter])
                    .map(|group| i32::from(lookup[group][(past >> (8 * group)) as u8 as usize]))
                    .sum();
                // DST keeps the prediction in 16 bits.
                let prediction = sum as i16;
                let probability = if half_probability[channel] && bit < self.filters.lengths[filter]
                {
                    128
                } else {
                    let table = self.probabilities.of_channel[channel];
                    let index = (i32::from(prediction).unsigned_abs() >> 3) as usize;
                    let last = self.probabilities.lengths[table] - 1;
                    self.probabilities.values[table][index.min(last)] as u32
                };
                let residual = coder.decode(reader, probability);
                let value = (prediction < 0) != residual;
                out[byte + channel] |= u8::from(value) << shift;
                history[channel] = (past << 1) | u128::from(value);
            }
        }
        Ok(())
    }

    /// Folds the filters' taps into [`FilterLookup`] tables.
    fn build_lookup(&mut self) {
        for table in 0..self.filters.count {
            let taps = &self.filters.values[table];
            let length = self.filters.lengths[table];
            for (group, entries) in self.lookup[table].iter_mut().enumerate() {
                let start = group * 8;
                let end = length.clamp(start, start + 8);
                for (history, entry) in entries.iter_mut().enumerate() {
                    let sum: i32 = (start..end)
                        .map(|tap| {
                            if history >> (tap - start) & 1 == 1 {
                                taps[tap]
                            } else {
                                -taps[tap]
                            }
                        })
                        .sum();
                    // At most 8 taps of 9 bits: always within 16 bits.
                    *entry = sum as i16;
                }
            }
        }
    }
}

/// The probability of the start-up symbol, from the first tap of the first filter.
fn start_probability(first_tap: i32) -> u32 {
    u32::from(((first_tap & 127) as u8).reverse_bits() >> 1) + 1
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rates_and_channels() {
        assert_eq!(Decoder::new(DSD64_RATE, 2).unwrap().frame_bytes(), 9408);
        assert_eq!(
            Decoder::new(DSD64_RATE * 4, 6).unwrap().bytes_per_channel(),
            18816
        );
        assert_eq!(
            Decoder::new(3_072_000, 1).unwrap().bytes_per_channel(),
            5120
        );
        assert_eq!(
            Decoder::new(DSD64_RATE, 0).unwrap_err(),
            Error::UnsupportedChannels(0)
        );
        assert_eq!(
            Decoder::new(DSD64_RATE, 7).unwrap_err(),
            Error::UnsupportedChannels(7)
        );
        assert_eq!(
            Decoder::new(44_100, 2).unwrap_err(),
            Error::UnsupportedRate(44_100)
        );
    }

    #[test]
    fn start_probability_reverses_the_low_seven_bits() {
        assert_eq!(start_probability(0), 1);
        assert_eq!(start_probability(1), 64 + 1);
        assert_eq!(start_probability(-1), 127 + 1);
    }

    #[test]
    fn plain_frames_and_bad_input() {
        let mut decoder = Decoder::new(DSD64_RATE, 1).unwrap();
        let mut out = vec![0xFF; decoder.frame_bytes()];
        decoder.decode(&[0x40, 1, 2, 3], &mut out).unwrap();
        assert_eq!(&out[..4], &[1, 2, 3, DSD_SILENCE]);
        assert!(
            out[3..].iter().all(|&b| b == DSD_SILENCE),
            "padded with DSD silence"
        );
        assert_eq!(decoder.decode(&[], &mut out), Err(Error::Truncated));
        assert_eq!(
            decoder.decode(&[0x01, 1], &mut out),
            Err(Error::Invalid("reserved bits set"))
        );
        assert_eq!(
            decoder.decode(&[0x00], &mut out[1..]),
            Err(Error::OutputSize {
                expected: 4704,
                actual: 4703
            })
        );
        // Coded, but with segments: refused.
        assert_eq!(
            decoder.decode(&[0b1000_0000, 0], &mut out),
            Err(Error::Unsupported("separate segmentation of probabilities"))
        );
        // Coded and cut off inside the tables.
        assert_eq!(
            decoder.decode(&[0b1111_1000], &mut out),
            Err(Error::Truncated)
        );
    }
}

// The README's examples run as doctests, so they stay correct.
#[cfg(doctest)]
#[doc = include_str!("../README.md")]
struct ReadmeDoctests;

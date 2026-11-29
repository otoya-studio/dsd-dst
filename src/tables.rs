//! A frame's side information: which channels share a filter or probability table (the
//! mapping), and the tables themselves, sent plainly or as Rice-coded prediction residuals.

use crate::bits::BitReader;
use crate::{Error, MAX_CHANNELS};

/// The most distinct filters or probability tables a frame may hold.
pub(crate) const MAX_ELEMENTS: usize = 2 * MAX_CHANNELS;
/// The longest prediction filter (taps).
pub(crate) const MAX_FILTER_LENGTH: usize = 128;
/// The longest probability table (entries).
pub(crate) const MAX_PROBABILITY_LENGTH: usize = 64;

/// A set of tables, each of its own length, and which channel uses which.
pub(crate) struct Tables {
    /// The tables (the first `count` are in use), each `lengths[i]` long.
    pub(crate) values: [[i32; MAX_FILTER_LENGTH]; MAX_ELEMENTS],
    pub(crate) lengths: [usize; MAX_ELEMENTS],
    pub(crate) count: usize,
    /// The table of each channel.
    pub(crate) of_channel: [usize; MAX_CHANNELS],
}

impl Tables {
    pub(crate) fn new() -> Self {
        Self {
            values: [[0; MAX_FILTER_LENGTH]; MAX_ELEMENTS],
            lengths: [0; MAX_ELEMENTS],
            count: 1,
            of_channel: [0; MAX_CHANNELS],
        }
    }

    /// Reads the mapping: one bit for "every channel uses table 0", else the table of each
    /// channel after the first, each either an earlier one or the next new one.
    pub(crate) fn read_mapping(
        &mut self,
        reader: &mut BitReader<'_>,
        channels: usize,
    ) -> Result<(), Error> {
        self.count = 1;
        self.of_channel = [0; MAX_CHANNELS];
        if reader.bit() {
            return Ok(());
        }
        for channel in 1..channels {
            // Enough bits for every table so far and one new one.
            let width = usize::BITS - self.count.leading_zeros();
            let table = reader.bits(width) as usize;
            if table == self.count {
                self.count += 1;
                if self.count >= MAX_ELEMENTS {
                    return Err(Error::Invalid("too many tables"));
                }
            } else if table > self.count {
                return Err(Error::Invalid("mapping names a table out of order"));
            }
            self.of_channel[channel] = table;
        }
        Ok(())
    }

    /// Reads the tables the mapping names. `kind` gives their field widths and how their
    /// coded form predicts each value from the ones before.
    pub(crate) fn read(&mut self, reader: &mut BitReader<'_>, kind: &Kind) -> Result<(), Error> {
        for table in 0..self.count {
            let length = reader.bits(kind.length_bits) as usize + 1;
            if length > kind.max_length {
                return Err(Error::Invalid("table too long"));
            }
            self.lengths[table] = length;
            let values = &mut self.values[table];
            if !reader.bit() {
                for value in values.iter_mut().take(length) {
                    *value = kind.plain(reader);
                }
                continue;
            }
            let method = reader.bits(2) as usize;
            let weights = kind
                .predictors
                .get(method)
                .ok_or(Error::Invalid("unknown table coding"))?;
            // The predictor's start values are sent in full even when the table is shorter
            // (as FFmpeg reads them), so the next field starts where the encoder put it.
            let order = weights.len();
            for value in values.iter_mut().take(order) {
                *value = kind.plain(reader);
            }
            let low_bits = reader.bits(3);
            for at in order..length {
                let prediction: i32 = weights
                    .iter()
                    .enumerate()
                    .map(|(k, weight)| weight * values[at - k - 1])
                    .sum();
                let mut value = reader.rice(low_bits)?;
                if prediction >= 0 {
                    value -= (prediction + 4) / 8;
                } else {
                    value += (-prediction + 3) / 8;
                }
                if !kind.in_range(value) {
                    return Err(Error::Invalid("table value out of range"));
                }
                values[at] = value;
            }
        }
        reader.overrun()
    }
}

/// The field widths and predictors of one kind of table.
pub(crate) struct Kind {
    /// Width of the length field (the length less one).
    pub(crate) length_bits: u32,
    pub(crate) max_length: usize,
    /// Width of a value sent plainly.
    pub(crate) value_bits: u32,
    /// Values are two's complement (filters) or unsigned plus one (probabilities).
    pub(crate) signed: bool,
    /// The weights (in eighths) of the coded form's three predictors, newest value first.
    pub(crate) predictors: [&'static [i32]; 3],
}

impl Kind {
    fn plain(&self, reader: &mut BitReader<'_>) -> i32 {
        if self.signed {
            reader.signed(self.value_bits)
        } else {
            reader.bits(self.value_bits) as i32 + 1
        }
    }

    fn in_range(&self, value: i32) -> bool {
        let span = 1i32 << self.value_bits;
        if self.signed {
            (-span / 2..span / 2).contains(&value)
        } else {
            (1..=span).contains(&value)
        }
    }
}

/// Prediction filters: up to 128 taps of 9 bits.
pub(crate) const FILTERS: Kind = Kind {
    length_bits: 7,
    max_length: MAX_FILTER_LENGTH,
    value_bits: 9,
    signed: true,
    predictors: [&[-8], &[-16, 8], &[-9, -5, 6]],
};

/// Probability tables: up to 64 entries of 1 to 128 (in 1/256).
pub(crate) const PROBABILITIES: Kind = Kind {
    length_bits: 6,
    max_length: MAX_PROBABILITY_LENGTH,
    value_bits: 7,
    signed: false,
    predictors: [&[-8], &[-16, 8], &[-24, 24, -8]],
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_coded_table_shorter_than_its_order_reads_every_start_value() {
        // Length 1 (0000000), coded (1), method 2 (10): three start values of 9 bits, then the
        // 3-bit Rice width: 7 + 1 + 2 + 27 + 3 = 40 bits.
        let mut bits = String::from("0000000110");
        bits.push_str("000000101"); // 5
        bits.push_str("111111111"); // -1
        bits.push_str("000000011"); // 3
        bits.push_str("010");
        let bytes: Vec<u8> = bits
            .as_bytes()
            .chunks(8)
            .map(|c| u8::from_str_radix(std::str::from_utf8(c).unwrap(), 2).unwrap())
            .collect();
        let mut tables = Tables::new();
        let mut reader = BitReader::new(&bytes);
        tables.read(&mut reader, &FILTERS).unwrap();
        assert_eq!(tables.lengths[0], 1);
        assert_eq!(tables.values[0][0], 5);
        assert_eq!(reader.left(), 0, "all 40 bits read");
    }
}

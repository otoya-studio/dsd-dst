//! Reading a frame bit by bit, most significant bit of each byte first.

use crate::Error;

/// A reader over one frame's bytes. Past the end it reads zeros, as the arithmetic decoder
/// may look a few bits beyond the last byte the encoder wrote; the header fields check
/// [`BitReader::overrun`] instead.
pub(crate) struct BitReader<'a> {
    data: &'a [u8],
    /// Position in bits from the start of `data`.
    pos: usize,
}

impl<'a> BitReader<'a> {
    pub(crate) fn new(data: &'a [u8]) -> Self {
        Self { data, pos: 0 }
    }

    /// One bit.
    pub(crate) fn bit(&mut self) -> bool {
        let byte = self.data.get(self.pos / 8).copied().unwrap_or(0);
        let bit = (byte >> (7 - self.pos % 8)) & 1 == 1;
        self.pos += 1;
        bit
    }

    /// `n` bits (at most 32) as an unsigned number, the first bit read the most significant.
    pub(crate) fn bits(&mut self, n: u32) -> u32 {
        if n == 0 {
            return 0;
        }
        let first = self.pos / 8;
        let mut window = [0u8; 8];
        if let Some(rest) = self.data.get(first..) {
            let take = rest.len().min(8);
            window[..take].copy_from_slice(&rest[..take]);
        }
        let value = u64::from_be_bytes(window) << (self.pos % 8);
        self.pos += n as usize;
        (value >> (64 - n)) as u32
    }

    /// `n` bits (1 to 32) as a two's complement number.
    pub(crate) fn signed(&mut self, n: u32) -> i32 {
        let value = self.bits(n);
        let shift = 32 - n;
        ((value << shift) as i32) >> shift
    }

    /// Bits left before the end of the data (0 once past it).
    pub(crate) fn left(&self) -> usize {
        (self.data.len() * 8).saturating_sub(self.pos)
    }

    /// [`Error::Truncated`] once a read went past the end of the data.
    pub(crate) fn overrun(&self) -> Result<(), Error> {
        if self.pos > self.data.len() * 8 {
            Err(Error::Truncated)
        } else {
            Ok(())
        }
    }

    /// A Rice code with `k` low bits: a run of zeros ended by a one (the high part), then `k`
    /// bits; a value other than zero is followed by its sign (1 = negative).
    pub(crate) fn rice(&mut self, k: u32) -> Result<i32, Error> {
        let mut high = 0u32;
        while !self.bit() {
            high += 1;
            if self.left() == 0 {
                return Err(Error::Truncated);
            }
        }
        let value = high
            .checked_shl(k)
            .and_then(|high| i32::try_from(high | self.bits(k)).ok())
            .ok_or(Error::Invalid("coefficient code too long"))?;
        Ok(if value != 0 && self.bit() {
            -value
        } else {
            value
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_msb_first_and_zeros_past_the_end() {
        let mut reader = BitReader::new(&[0b1010_0000, 0xFF]);
        assert!(reader.bit());
        assert_eq!(reader.bits(3), 0b010);
        assert_eq!(reader.bits(8), 0b0000_1111);
        assert_eq!(reader.left(), 4);
        assert_eq!(reader.bits(8), 0b1111_0000);
        assert_eq!(reader.overrun(), Err(Error::Truncated));
    }

    #[test]
    fn signed_numbers() {
        assert_eq!(BitReader::new(&[0b1111_1111, 0b1000_0000]).signed(9), -1);
        assert_eq!(BitReader::new(&[0b1000_0000, 0]).signed(9), -256);
        assert_eq!(BitReader::new(&[0b0111_1111, 0b1000_0000]).signed(9), 255);
    }

    #[test]
    fn rice_codes() {
        // 001 (high 2), 01 (low 1) with k = 2 → 9, then the sign 1 → −9; then 1 → 0, no sign.
        let mut reader = BitReader::new(&[0b0010_1110, 0]);
        assert_eq!(reader.rice(2), Ok(-9));
        assert_eq!(reader.rice(0), Ok(0));
        assert_eq!(BitReader::new(&[0, 0]).rice(1), Err(Error::Truncated));
    }
}

//! DST's arithmetic decoder: a 12-bit range coder that decodes one bit at a time, each with
//! its own probability in 1/256 steps.

use crate::bits::BitReader;

/// The range of a freshly started coder.
const FULL: u32 = 4095;
/// The range is renormalised once it falls below this.
const HALF: u32 = 2048;

/// The decoder's state: the range `a` and the code value `c` inside it.
pub(crate) struct ArithmeticDecoder {
    a: u32,
    c: u32,
}

impl ArithmeticDecoder {
    /// Starts at the reader's position (reads the first 12 bits).
    pub(crate) fn start(reader: &mut BitReader<'_>) -> Self {
        Self {
            a: FULL,
            c: reader.bits(12),
        }
    }

    /// Decodes one bit; `p` (1 to 128) is the probability, in 1/256, that it is `false`.
    pub(crate) fn decode(&mut self, reader: &mut BitReader<'_>, p: u32) -> bool {
        let k = (self.a >> 8) | ((self.a >> 7) & 1);
        let q = k * p;
        let rest = self.a - q;
        let bit = self.c < rest;
        if bit {
            self.a = rest;
        } else {
            self.a = q;
            self.c -= rest;
        }
        if self.a < HALF {
            let n = 11 - (31 - self.a.leading_zeros());
            self.a <<= n;
            self.c = (self.c << n) | reader.bits(n);
        }
        bit
    }
}

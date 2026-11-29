# dsd-dst

`dsd-dst` decodes DST (Direct Stream Transfer), the lossless compression of 1-bit DSD audio
used on SACDs and in DSDIFF (`.dff`) files whose sound data is a `DST ` chunk. It turns each
frame back into the plain DSD bytes it was made from.

```rust
use dsd_dst::{Decoder, DSD64_RATE};

fn main() -> Result<(), dsd_dst::Error> {
    let mut decoder = Decoder::new(DSD64_RATE, 2)?;
    let mut dsd = vec![0; decoder.frame_bytes()];
    // One frame: in a DSDIFF file, the body of a `DSTF` chunk.
    let frame = [&[0x00][..], &[0x69; 9408][..]].concat();
    decoder.decode(&frame, &mut dsd)?;
    // `dsd` now holds 1/75 s of both channels, interleaved byte by byte, MSB first.
    assert_eq!(dsd[0], 0x69);
    Ok(())
}
```

## What it does

| | |
|---|---|
| Frames | 1/75 s each, independent of each other (decoding may start at any frame) |
| Rates | any DSD rate that splits into whole bytes per frame (a multiple of 600 Hz): DSD64 to DSD512, 44.1 kHz and 48 kHz families |
| Channels | 1 to 6 |
| Output | DSD bytes interleaved by channel, the earliest bit of each byte its most significant: the layout of an uncompressed DSDIFF file |
| Frame kinds | coded (prediction filters, probability tables and the arithmetic code) and stored plainly |
| Tables | shared by all channels or one per channel, sent plainly or as Rice-coded prediction residuals |

Each channel's next bit is guessed by a prediction filter of up to 128 taps over the last
128 bits; an arithmetic decoder, with a probability picked by how sure the guess is, says
where it was wrong. The filter's taps are folded into lookup tables of 8 taps each, so a bit
costs one lookup per 8 taps of its filter.

The output was checked bit for bit against an independent decoder on a recorded DST file.
The tests run frames from a small encoder of their own (`tests/support/`) through every way
a frame may describe its tables, and damaged frames, which must fail or decode without
panicking.

## Speed

Stereo decoding with a 32-tap filter on one core of a 2.1 GHz Xeon (a cloud VM), as a
multiple of real time:

| Input | Speed |
|---|---|
| DSD64 | 14× |
| DSD128 | 7× |
| DSD256 | 3.6× |

The arithmetic code is one stream for all channels, decoded one bit at a time, so the work
grows with the rate and the channel count. `cargo bench` measures it on your machine.

## What it does not do

- **Segmented frames.** DST lets a frame switch filters or probability tables part way
  through a channel. Encoders in practice send one segment per channel; a frame with more is
  refused with `Error::Unsupported`.
- **Containers.** Reading DSDIFF chunks or SACD sectors is the caller's part;
  `examples/dff_to_dsd.rs` shows a minimal DSDIFF reader.
- **Checksums.** DSDIFF's optional `DSTC` chunks (a CRC per frame) are not checked.
- **Encoding.** It only decodes.

## Example

```text
cargo run --example dff_to_dsd -- input.dff output.dsd
```

## License

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or
[MIT license](LICENSE-MIT) at your option.

Unless you explicitly state otherwise, any contribution intentionally submitted for inclusion
in this crate by you, as defined in the Apache-2.0 license, shall be dual licensed as above,
without any additional terms or conditions.

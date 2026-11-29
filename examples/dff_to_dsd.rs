//! Decodes the DST frames of a DSDIFF file into raw DSD bytes (interleaved by channel, MSB
//! first), the sound data an uncompressed DSDIFF file would hold.
//!
//! ```text
//! cargo run --example dff_to_dsd -- input.dff output.dsd
//! ```
//!
//! The DSDIFF reading is kept to what the example needs: the `PROP` chunk's rate and channel
//! count and the `DSTF` chunks inside the `DST ` chunk.

use std::error::Error;
use std::fs;

use dsd_dst::Decoder;

/// Big-endian chunks: ID, 64-bit size, body (padded to an even length).
fn chunks(mut data: &[u8]) -> impl Iterator<Item = ([u8; 4], &[u8])> {
    std::iter::from_fn(move || {
        let id: [u8; 4] = data.get(..4)?.try_into().ok()?;
        let size = u64::from_be_bytes(data.get(4..12)?.try_into().ok()?);
        let size = usize::try_from(size).ok()?;
        let body = data.get(12..12usize.checked_add(size)?)?;
        data = data.get(12 + size + size % 2..).unwrap_or(&[]);
        Some((id, body))
    })
}

fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<String> = std::env::args().collect();
    let [_, input, output] = args.as_slice() else {
        return Err("usage: dff_to_dsd input.dff output.dsd".into());
    };
    let file = fs::read(input)?;
    let (id, form) = chunks(&file).next().ok_or("empty file")?;
    if &id != b"FRM8" || form.get(..4) != Some(b"DSD ".as_slice()) {
        return Err("not a DSDIFF file".into());
    }
    let (mut rate, mut channels) = (0u32, 0usize);
    let mut out = Vec::new();
    for (id, body) in chunks(&form[4..]) {
        match &id {
            b"PROP" => {
                for (id, prop) in chunks(&body[4..]) {
                    match &id {
                        b"FS  " => rate = u32::from_be_bytes(prop[..4].try_into()?),
                        b"CHNL" => {
                            channels = usize::from(u16::from_be_bytes(prop[..2].try_into()?))
                        }
                        _ => {}
                    }
                }
            }
            b"DST " => {
                let mut decoder = Decoder::new(rate, channels)?;
                let mut dsd = vec![0; decoder.frame_bytes()];
                for (id, frame) in chunks(body) {
                    if &id == b"DSTF" {
                        decoder.decode(frame, &mut dsd)?;
                        out.extend_from_slice(&dsd);
                    }
                }
            }
            _ => {}
        }
    }
    fs::write(output, &out)?;
    println!(
        "{} bytes of DSD ({rate} Hz, {channels} channels)",
        out.len()
    );
    Ok(())
}

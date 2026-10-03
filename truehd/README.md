# truehd

A low-level parser and decoder for Dolby TrueHD audio bitstreams, implemented in Rust.

> ⚠️ **Experimental**: 
> 
> This crate is designed for research and development purposes.  
> It is not intended for production environments or consumer playback systems.

## Usage

```toml
[dependencies]
truehd = "0.8.1"
```

Requires Rust 1.89.0 or later.

Decoding runs in three stages: an `Extractor` finds frames in a byte stream, a
`Parser` turns each frame into an access unit, and a `Decoder` renders access
units to PCM. See the [crate documentation](https://docs.rs/truehd) for a
worked example.

`process::stream::StreamDecoder` runs the three stages as one. It takes the
stream in fragments of any size and returns each decoded access unit with its
sample position:

```rust,no_run
use truehd::process::stream::StreamDecoder;

fn decode(input: &[u8]) -> Result<(), Box<dyn std::error::Error>> {
    let mut decoder = StreamDecoder::for_presentation(3)?;
    for chunk in input.chunks(4096) {
        for frame in decoder.push_bytes(chunk)? {
            for presentation in frame.presentations.iter() {
                let decoded = presentation.decoded;
                if decoded.is_duplicate {
                    continue;
                }
                let pcm = &decoded.pcm_data[..decoded.sample_length];
                println!("{} samples at {}", pcm.len(), presentation.position.absolute_sample);
            }
        }
    }
    decoder.finish()?;
    Ok(())
}
```

An error is final until `reset`, and a change of layout or sample rate starts a
new epoch of the timeline.

On damaged input, `Parser::reset_for_next_major_sync` and
`Decoder::reset_for_next_major_sync` drop stream state so decoding can resume
at the next major sync. Call both at the same point in the frame sequence, or
the two stages will disagree about the stream.

`process::describe::StreamDescription` says what a stream is without decoding
it: the format and, for each presentation, its channels, layout and levels.
`from_bytes` reads it from the first bytes of a stream:

```rust,no_run
use truehd::process::describe::StreamDescription;

fn atmos(head: &[u8]) -> Result<bool, Box<dyn std::error::Error>> {
    Ok(StreamDescription::from_bytes(head)?
        .is_some_and(|stream| stream.has_object_presentation))
}
```

## Development Status


| Category        | Feature                       | Status | Priority | Criticality  | Notes                         |
|-----------------|-------------------------------|--------|----------|--------------|-------------------------------|
| **Parser**      | FBA sync bitstream (Dolby)    | 🟢     | High     | Essential    |                               |
|                 | FBB sync bitstream (Meridian) | 🟢     | Low      | Nice-to-have | DVD-Audio / MLP               |
|                 | Evolution frame               | 🟢     | High     | Essential    |                               |
|                 | CRC and parity validation     | 🟢     | High     | Essential    |                               |
|                 | SMPTE timestamp               | 🟢     | Medium   | Optional     |                               |
|                 | FBA hires output timing       | 🟢     | Medium   | Optional     |                               |
|                 | Object audio metadata         | 🟢     | High     | Essential    | Bed object element skipped    |
|                 | FIFO conformance tests        | 🟢     | Medium   | Optional     |                               |
|                 | FBA bitstream seeking         | 🔴     | Low      | Nice-to-have | Yes, it's possible            |
| **Decoder**     | 31EA / 31EB sync substream    | 🟢     | High     | Essential    |                               |
|                 | 31EC sync substream           | 🟢     | High     | Essential    | 4th / 16ch presentation       |
|                 | Lossless check                | 🟢     | High     | Essential    |                               |
|                 | Optimize DSP performance      | 🔴     | Medium   | Important    |                               |
|                 | Dynamic range control         | 🔴     | Low      | Optional     | State parsed, not applied     |
|                 | Intermediate spatial format   | 🔴     | Low      | Out-of-scope | I have no idea                |
| **Other TODOs** | Documentation                 | 🟢     | High     | Essential    | With kind support from Claude |
|                 | Unit tests                    | 🟢     | High     | Essential    |                               |
|                 | Benchmarking                  | 🔴     | Medium   | Important    |                               |
|                 | Metadata interpolation        | 🔴     | Low      | Nice-to-have |                               |
|                 | Bitstream editing             | 🔴     | Low      | Nice-to-have |                               |
|                 | Encoding                      | 🔴     | Low      | Nice-to-have |                               |
|                 | Object audio rendering        | 🔴     | Low      | Out-of-scope |                               |

**Legend:** 🟢 Completed • 🟡 In Progress • 🔴 Not Started

---

## License

Licensed under the Apache License, Version 2.0. See [LICENSE](https://github.com/truehdd/truehdd/blob/main/truehd/LICENSE) and [NOTICE](https://github.com/truehdd/truehdd/blob/main/truehd/NOTICE) for details.

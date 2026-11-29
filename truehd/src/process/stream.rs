//! Incremental TrueHD decoding.
//!
//! [`StreamDecoder`](crate::process::stream::StreamDecoder) owns the extractor, parser and audio
//! decoder as one state machine. Each call to
//! [`push_bytes`](crate::process::stream::StreamDecoder::push_bytes) accepts an arbitrary fragment
//! and returns every complete access unit made available by that fragment. PCM and typed OAMD stay
//! together in a [`StreamPresentation`](crate::process::stream::StreamPresentation) carrying the
//! accepted-sample position they belong to.
//!
//! ```
//! use truehd::process::EXAMPLE_DATA;
//! use truehd::process::stream::{StreamDecoder, StreamDecoderConfig};
//!
//! let config = StreamDecoderConfig::for_presentation(0)?;
//! let mut decoder = StreamDecoder::new(config);
//!
//! for chunk in EXAMPLE_DATA.chunks(7) {
//!     for frame in decoder.push_bytes(chunk)? {
//!         for presentation in frame.presentations.iter() {
//!             if presentation.decoded.is_duplicate {
//!                 continue;
//!             }
//!             let pcm = &presentation.decoded.pcm_data
//!                 [..presentation.decoded.sample_length];
//!             assert!(!pcm.is_empty());
//!         }
//!     }
//! }
//! decoder.finish()?;
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```

use crate::process::MAX_PRESENTATIONS;
use crate::process::decode::{DecodedAccessUnit, Decoder};
use crate::process::extract::Extractor;
use crate::process::parse::{Branch, Parser};
use crate::structs::channel::ChannelLabel;
use crate::structs::timestamp::Timestamp;
use crate::utils::errors::ExtractError;
use log::Level;

/// Configuration retained when a [`StreamDecoder`] is reset.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StreamDecoderConfig {
    required_presentations: [bool; MAX_PRESENTATIONS],
    fail_level: Level,
    check_fifo: bool,
}

impl Default for StreamDecoderConfig {
    /// Requests the highest TrueHD presentation, matching the command-line decoder, and disables
    /// the authoring-oriented FIFO model for lower overhead in a long-running decoder.
    fn default() -> Self {
        Self {
            required_presentations: [false, false, false, true],
            fail_level: Level::Error,
            check_fifo: false,
        }
    }
}

impl StreamDecoderConfig {
    /// Creates a configuration for one presentation index.
    pub fn for_presentation(presentation: usize) -> Result<Self, StreamError> {
        if presentation >= MAX_PRESENTATIONS {
            return Err(StreamError::InvalidPresentation(presentation));
        }

        let mut required_presentations = [false; MAX_PRESENTATIONS];
        required_presentations[presentation] = true;
        Ok(Self {
            required_presentations,
            ..Self::default()
        })
    }

    /// Creates a configuration for an explicit set of presentations.
    pub fn for_presentations(
        required_presentations: [bool; MAX_PRESENTATIONS],
    ) -> Result<Self, StreamError> {
        if !required_presentations.iter().any(|&required| required) {
            return Err(StreamError::NoPresentations);
        }

        Ok(Self {
            required_presentations,
            ..Self::default()
        })
    }

    /// Makes checks at `level` and above fatal in both parser and decoder.
    pub fn with_fail_level(mut self, level: Level) -> Self {
        self.fail_level = level;
        self
    }

    /// Enables or disables the byte-domain FIFO conformance model.
    ///
    /// It is disabled by default because it answers whether a stream is authorable rather than
    /// changing its decoded samples. Verification tools can enable it explicitly.
    pub fn with_fifo_checking(mut self, enabled: bool) -> Self {
        self.check_fifo = enabled;
        self
    }

    /// Presentations requested from the underlying decoder.
    pub fn required_presentations(&self) -> &[bool; MAX_PRESENTATIONS] {
        &self.required_presentations
    }
}

/// Position of an access unit on the accepted audio timeline.
///
/// Duplicate access units do not advance either sample counter. A configuration change starts a
/// new epoch but does not reset `absolute_sample`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct StreamPosition {
    /// Configuration generation, starting at zero.
    pub epoch: u64,
    /// Accepted samples since the start of this effective presentation.
    pub absolute_sample: u64,
    /// Accepted samples since the start of this configuration epoch.
    pub epoch_sample: u64,
}

/// Borrowed decoded presentation and the timeline position shared by its PCM and OAMD.
#[derive(Debug, Clone, Copy)]
pub struct StreamPresentation<'a> {
    /// Effective presentation emitted by the decoder. It can differ from the requested index when
    /// a stream does not carry that presentation and resolves it to the highest available one.
    pub presentation: usize,
    /// Start of this access unit on the effective presentation's accepted-audio timeline.
    pub position: StreamPosition,
    /// Native integer PCM, channel identity, flags, and typed OAMD from the decoder.
    pub decoded: &'a DecodedAccessUnit,
}

/// Decoded presentations from one access unit, retained in the allocation produced by the audio
/// decoder. Iteration yields views that cannot separate a result from its timeline position.
#[derive(Debug, Clone)]
pub struct StreamPresentations {
    positions: [Option<StreamPosition>; MAX_PRESENTATIONS],
    decoded: Box<[Option<DecodedAccessUnit>; MAX_PRESENTATIONS]>,
}

impl StreamPresentations {
    /// Returns the effective presentation at `presentation`, when decoded for this access unit.
    pub fn get(&self, presentation: usize) -> Option<StreamPresentation<'_>> {
        let position = self.positions.get(presentation).copied().flatten()?;
        let decoded = self.decoded.get(presentation)?.as_ref()?;
        Some(StreamPresentation {
            presentation,
            position,
            decoded,
        })
    }

    /// Iterates decoded effective presentations in index order.
    pub fn iter(&self) -> impl Iterator<Item = StreamPresentation<'_>> {
        (0..MAX_PRESENTATIONS).filter_map(|presentation| self.get(presentation))
    }

    /// Number of effective presentations decoded for this access unit.
    pub fn len(&self) -> usize {
        self.decoded.iter().flatten().count()
    }

    /// Whether the access unit produced no presentation.
    pub fn is_empty(&self) -> bool {
        self.decoded.iter().all(Option::is_none)
    }
}

/// A source branch point with its position on each decoded presentation's accepted timeline.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StreamBranch {
    /// Parser information in the source access-unit domain.
    ///
    /// In particular, `source.sample` counts source access units using the current access-unit
    /// sample length. Use [`position`](Self::position) for an accepted-sample position that
    /// accounts for duplicates, trimmed samples, and configuration epochs.
    pub source: Branch,
    positions: [Option<StreamPosition>; MAX_PRESENTATIONS],
}

impl StreamBranch {
    /// Returns the accepted-sample cursor immediately before this branch's access unit.
    ///
    /// The index names an effective presentation, as in [`StreamPresentations::get`]. The
    /// position equals that presentation's position in the containing [`StreamFrame`], including
    /// its configuration epoch. Returns `None` for a presentation not decoded in this frame or
    /// an index outside `0..MAX_PRESENTATIONS`.
    pub fn position(&self, presentation: usize) -> Option<StreamPosition> {
        self.positions.get(presentation).copied().flatten()
    }
}

/// Everything decoded from one source access unit.
#[derive(Debug, Clone)]
pub struct StreamFrame {
    /// Zero-based source access-unit index.
    pub frame_index: u64,
    /// Byte offset of the access unit from the start of the pushed stream.
    pub byte_offset: u64,
    /// SMPTE timestamp preceding the access unit, when present.
    pub timestamp: Option<Timestamp>,
    /// Whether this frame starts a new configuration epoch because the substream map or a decoded
    /// presentation's sample rate, channel count, labels, or effective presence changed.
    pub configuration_changed: bool,
    /// Branch points, retaining their source information and accepted positions per presentation.
    /// Taking them here keeps parser memory bounded for a decoder that runs indefinitely.
    pub branches: Vec<StreamBranch>,
    /// Effective presentations, their native PCM/OAMD, and their accepted-sample positions.
    pub presentations: StreamPresentations,
}

/// Terminal processing errors for the incremental pipeline.
///
/// After a processing error the decoder is failed and rejects more input until
/// [`StreamDecoder::reset`] is called. [`ExtractError::InsufficientData`] is not an error here; it
/// only means another input fragment is needed.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum StreamError {
    #[error("presentation index {0} is outside 0..{MAX_PRESENTATIONS}")]
    InvalidPresentation(usize),

    #[error("at least one presentation must be requested")]
    NoPresentations,

    #[error("the stream has already been finished")]
    AlreadyFinished,

    #[error("the stream is failed; call reset before decoding another stream")]
    Failed,

    #[error("frame extraction failed")]
    Extract(#[source] ExtractError),

    #[error("failed to parse access unit {frame_index} at byte {byte_offset}")]
    Parse {
        frame_index: u64,
        byte_offset: u64,
        #[source]
        source: anyhow::Error,
    },

    #[error("failed to decode access unit {frame_index} at byte {byte_offset}")]
    Decode {
        frame_index: u64,
        byte_offset: u64,
        #[source]
        source: anyhow::Error,
    },

    #[error("access unit {frame_index} produced no decoded presentation")]
    NoDecodedPresentation { frame_index: u64 },

    #[error("incomplete input: consumed {consumed} of {received} bytes")]
    IncompleteInput { consumed: u64, received: u64 },
}

/// What a consumer has to reopen its output for.
#[derive(Debug, Clone)]
struct AudioConfiguration {
    sampling_frequency: u32,
    channel_count: usize,
    channel_labels: Vec<ChannelLabel>,
}

impl From<&DecodedAccessUnit> for AudioConfiguration {
    fn from(decoded: &DecodedAccessUnit) -> Self {
        Self {
            sampling_frequency: decoded.sampling_frequency,
            channel_count: decoded.channel_count,
            channel_labels: decoded.channel_labels.clone(),
        }
    }
}

impl AudioConfiguration {
    fn matches(&self, decoded: &DecodedAccessUnit) -> bool {
        self.sampling_frequency == decoded.sampling_frequency
            && self.channel_count == decoded.channel_count
            && self.channel_labels == decoded.channel_labels
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Lifecycle {
    Active,
    Failed,
    Finished,
}

/// Stateful, single-threaded incremental TrueHD decoder.
pub struct StreamDecoder {
    config: StreamDecoderConfig,
    extractor: Extractor,
    parser: Parser,
    decoder: Decoder,
    lifecycle: Lifecycle,
    bytes_received: u64,
    next_samples: [u64; MAX_PRESENTATIONS],
    epoch: u64,
    epoch_start_samples: [u64; MAX_PRESENTATIONS],
    output_configurations: Option<[Option<AudioConfiguration>; MAX_PRESENTATIONS]>,
}

impl Default for StreamDecoder {
    fn default() -> Self {
        Self::new(StreamDecoderConfig::default())
    }
}

impl StreamDecoder {
    /// Creates a fresh decoder with explicit presentation and validation policy.
    pub fn new(config: StreamDecoderConfig) -> Self {
        let mut parser = Parser::default();
        parser.set_required_presentations(&config.required_presentations);
        parser.set_fail_level(config.fail_level);
        parser.set_check_fifo(config.check_fifo);

        let mut decoder = Decoder::default();
        decoder.set_fail_level(config.fail_level);

        Self {
            config,
            extractor: Extractor::default(),
            parser,
            decoder,
            lifecycle: Lifecycle::Active,
            bytes_received: 0,
            next_samples: [0; MAX_PRESENTATIONS],
            epoch: 0,
            epoch_start_samples: [0; MAX_PRESENTATIONS],
            output_configurations: None,
        }
    }

    /// Convenience constructor for one requested presentation.
    pub fn for_presentation(presentation: usize) -> Result<Self, StreamError> {
        Ok(Self::new(StreamDecoderConfig::for_presentation(
            presentation,
        )?))
    }

    /// Total bytes accepted through [`push_bytes`](Self::push_bytes) and
    /// [`push_bytes_with`](Self::push_bytes_with).
    pub fn bytes_received(&self) -> u64 {
        self.bytes_received
    }

    /// Bytes assigned to complete access units or skipped while finding the first sync.
    pub fn bytes_consumed(&self) -> u64 {
        self.extractor.stream_position()
    }

    fn next_sample_position(&self, presentation: usize) -> StreamPosition {
        StreamPosition {
            epoch: self.epoch,
            absolute_sample: self.next_samples[presentation],
            epoch_sample: self.next_samples[presentation] - self.epoch_start_samples[presentation],
        }
    }

    /// Accepts one arbitrary fragment and returns all newly completed access units.
    ///
    /// If a later access unit in this fragment fails, the collected prefix is discarded.
    /// Use the callback variant when successful prefix frames must be delivered.
    /// For a hot path that wants to avoid allocating the returned `Vec`, use
    /// [`push_bytes_with`](Self::push_bytes_with).
    pub fn push_bytes(&mut self, data: &[u8]) -> Result<Vec<StreamFrame>, StreamError> {
        let mut frames = Vec::new();
        self.push_bytes_with(data, |frame| {
            frames.push(frame);
            Ok::<_, StreamError>(())
        })?;
        Ok(frames)
    }

    /// Accepts one arbitrary fragment and emits complete access units directly to `on_frame`.
    ///
    /// No PCM or OAMD is copied beyond the owned [`DecodedAccessUnit`] produced by the decoder.
    /// A callback error is returned unchanged and stops before decoding the next access unit.
    /// Both callback and decoder errors make the session terminal until [`reset`](Self::reset).
    /// Already delivered frames stay delivered; any remaining input is discarded on reset.
    /// Use `StreamError` for an infallible consumer or an error type such as `anyhow::Error`
    /// that can represent both processing and consumer failures.
    pub fn push_bytes_with<E: From<StreamError>>(
        &mut self,
        data: &[u8],
        mut on_frame: impl FnMut(StreamFrame) -> Result<(), E>,
    ) -> Result<(), E> {
        match self.lifecycle {
            Lifecycle::Finished => return Err(StreamError::AlreadyFinished.into()),
            Lifecycle::Failed => return Err(StreamError::Failed.into()),
            Lifecycle::Active => {}
        }
        if data.is_empty() {
            return Ok(());
        }

        self.bytes_received += data.len() as u64;
        self.extractor.push_bytes(data);

        let result = self.drain(&mut on_frame);
        if result.is_err() {
            self.lifecycle = Lifecycle::Failed;
        }
        result
    }

    /// Declares EOF and verifies that no partial access unit remains buffered.
    ///
    /// Every complete access unit is emitted synchronously by `push_bytes`, so `finish` never
    /// discards output. Calling it more than once is harmless.
    pub fn finish(&mut self) -> Result<(), StreamError> {
        match self.lifecycle {
            Lifecycle::Finished => return Ok(()),
            Lifecycle::Failed => return Err(StreamError::Failed),
            Lifecycle::Active => {}
        }

        let consumed = self.extractor.stream_position();
        if consumed != self.bytes_received {
            self.lifecycle = Lifecycle::Failed;
            return Err(StreamError::IncompleteInput {
                consumed,
                received: self.bytes_received,
            });
        }

        self.lifecycle = Lifecycle::Finished;
        Ok(())
    }

    /// Clears all stream, timeline and failure state while retaining the configuration.
    pub fn reset(&mut self) {
        *self = Self::new(self.config);
    }

    fn drain<E: From<StreamError>>(
        &mut self,
        on_frame: &mut impl FnMut(StreamFrame) -> Result<(), E>,
    ) -> Result<(), E> {
        loop {
            let frame = match self.extractor.next() {
                Some(Ok(frame)) => frame,
                Some(Err(ExtractError::InsufficientData)) | None => return Ok(()),
                Some(Err(error)) => return Err(StreamError::Extract(error).into()),
            };
            let frame_index = frame.index;
            let byte_offset = frame.offset;

            let access_unit = self
                .parser
                .parse(&frame)
                .map_err(|source| StreamError::Parse {
                    frame_index,
                    byte_offset,
                    source,
                })?;
            let branches = self.parser.take_branches();
            let decoded = self
                .decoder
                .decode_presentations(&access_unit, &self.config.required_presentations)
                .map_err(|source| StreamError::Decode {
                    frame_index,
                    byte_offset,
                    source,
                })?;

            if decoded.iter().all(Option::is_none) {
                return Err(StreamError::NoDecodedPresentation { frame_index }.into());
            }
            let output_changed = self.observe_output_configurations(&decoded);
            let configuration_changed = output_changed
                || decoded
                    .iter()
                    .flatten()
                    .any(|decoded| decoded.substream_info_changed);
            if configuration_changed {
                self.epoch += 1;
                self.epoch_start_samples = self.next_samples;
            }

            let mut positions = [None; MAX_PRESENTATIONS];
            for (presentation, decoded) in decoded.iter().enumerate() {
                let Some(decoded) = decoded else { continue };
                positions[presentation] = Some(self.next_sample_position(presentation));
                if !decoded.is_duplicate {
                    self.next_samples[presentation] += decoded.sample_length as u64;
                }
            }
            on_frame(StreamFrame {
                frame_index,
                byte_offset,
                timestamp: frame.timestamp,
                configuration_changed,
                branches: branches
                    .into_iter()
                    .map(|source| StreamBranch { source, positions })
                    .collect(),
                presentations: StreamPresentations { positions, decoded },
            })?;
        }
    }

    fn observe_output_configurations(
        &mut self,
        decoded: &[Option<DecodedAccessUnit>; MAX_PRESENTATIONS],
    ) -> bool {
        let changed = self.output_configurations.as_ref().is_some_and(|current| {
            current.iter().zip(decoded).any(|pair| match pair {
                (Some(current), Some(decoded)) => !current.matches(decoded),
                (None, None) => false,
                _ => true,
            })
        });

        if changed || self.output_configurations.is_none() {
            self.output_configurations = Some(core::array::from_fn(|presentation| {
                decoded[presentation].as_ref().map(AudioConfiguration::from)
            }));
        }
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::process::EXAMPLE_DATA;

    #[test]
    fn an_extraction_error_is_final_until_reset() {
        let mut corrupt = EXAMPLE_DATA[16..100].to_vec();
        corrupt[30] ^= 1;

        let mut decoder = StreamDecoder::default();
        assert!(matches!(
            decoder.push_bytes(&corrupt),
            Err(StreamError::Extract(ExtractError::ParityCheckFailed))
        ));
        assert!(matches!(decoder.finish(), Err(StreamError::Failed)));
        assert!(matches!(
            decoder.push_bytes(EXAMPLE_DATA),
            Err(StreamError::Failed)
        ));

        decoder.reset();
        assert_eq!(decoder.push_bytes(EXAMPLE_DATA).unwrap().len(), 2);
        decoder.finish().unwrap();
    }

    #[test]
    fn one_byte_fragments_decode_on_one_timeline() {
        let mut decoder = StreamDecoder::new(
            StreamDecoderConfig::for_presentations([true; MAX_PRESENTATIONS]).unwrap(),
        );
        let mut frames = Vec::new();
        for byte in EXAMPLE_DATA {
            frames.extend(decoder.push_bytes(std::slice::from_ref(byte)).unwrap());
        }
        decoder.finish().unwrap();

        assert_eq!(frames.len(), 2);
        let first = frames[0].presentations.iter().next().unwrap();
        let second = frames[1].presentations.get(first.presentation).unwrap();
        assert_eq!(first.position, StreamPosition::default());
        assert_eq!(
            second.position.absolute_sample,
            first.decoded.sample_length as u64
        );
        assert_eq!(decoder.bytes_consumed(), EXAMPLE_DATA.len() as u64);
    }

    #[test]
    fn consumer_failure_stops_immediately_and_requires_reset() {
        let mut decoder = StreamDecoder::default();
        let mut delivered = 0;
        let error = decoder
            .push_bytes_with(EXAMPLE_DATA, |_| -> anyhow::Result<()> {
                delivered += 1;
                Err(std::io::Error::new(std::io::ErrorKind::BrokenPipe, "receiver closed").into())
            })
            .unwrap_err();
        assert_eq!(
            error.downcast_ref::<std::io::Error>().unwrap().kind(),
            std::io::ErrorKind::BrokenPipe
        );
        assert_eq!(delivered, 1);
        assert!(matches!(decoder.push_bytes(&[]), Err(StreamError::Failed)));
        decoder.reset();
        assert_eq!(decoder.push_bytes(EXAMPLE_DATA).unwrap().len(), 2);
    }

    #[test]
    fn finish_rejects_a_partial_access_unit() {
        let mut decoder = StreamDecoder::default();
        decoder
            .push_bytes(&EXAMPLE_DATA[..EXAMPLE_DATA.len() - 1])
            .unwrap();
        assert!(matches!(
            decoder.finish(),
            Err(StreamError::IncompleteInput { .. })
        ));
    }

    #[test]
    fn finish_is_idempotent_but_more_input_is_rejected() {
        let mut decoder = StreamDecoder::default();
        decoder.push_bytes(EXAMPLE_DATA).unwrap();
        decoder.finish().unwrap();
        decoder.finish().unwrap();
        assert!(matches!(
            decoder.push_bytes(&[]),
            Err(StreamError::AlreadyFinished)
        ));
    }
}

use super::handler::{DecodeHandler, SegmentSummary};
use super::progress::{Progress, ProgressRecords};
use crate::cli::command::{AudioFormat, DecodeArgs, FrameRate, WarpMode};
use crate::cli::evo::{EvoKey, EvoVerifier};
use crate::code::{self, Coded};
use crate::damf::BedInstance;
use crate::input::InputReader;
use anyhow::{Result, anyhow};
use crossbeam::channel::{Receiver, Sender, bounded};
use crossbeam::thread::scope;
use indicatif::ProgressBar;
use log::{Level, debug, info, warn};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;
use truehd::process::MAX_PRESENTATIONS;
use truehd::process::decode::{DecodedAccessUnit, Decoder};
use truehd::process::extract::{Extractor, Frame};
use truehd::process::parse::Parser;
use truehd::structs::access_unit::AccessUnit;
use truehd::structs::evolution::EvoProtectionStatus;
use truehd::structs::sync::{BASE_SAMPLES_PER_AU, BASE_SAMPLING_RATE_CD};
use truehd::utils::diagnostic::Rule;

#[derive(Debug)]
pub enum PipelineError {
    Input(anyhow::Error),
    Parse(anyhow::Error),
    Decode(anyhow::Error),
    Write(anyhow::Error),
}

impl PipelineError {
    /// The error under the name of its stage, with its cause still to be found in it.
    pub fn into_error(self) -> anyhow::Error {
        match self {
            PipelineError::Input(e) => e.context("Input error"),
            PipelineError::Parse(e) => e.context("Parse error"),
            PipelineError::Decode(e) => e.context("Decode error"),
            PipelineError::Write(e) => e.context("Write error"),
        }
    }

    pub fn exit_code(&self) -> i32 {
        match self {
            PipelineError::Input(_) => crate::exit::INPUT,
            PipelineError::Parse(_) => crate::exit::PARSE,
            PipelineError::Decode(_) => crate::exit::DECODE,
            PipelineError::Write(_) => crate::exit::WRITE,
        }
    }
}

/// Aggregated results for the final report.
pub struct DecodeSummary {
    pub skipped_frames: u64,
    pub concealed_frames: u64,
    pub branches: u64,
    pub invalid_branches: u64,
    pub evo_checked: u64,
    pub evo_failed: u64,
    pub decoded_frames: u64,
    pub total_samples: u64,
    /// The samples of `total_samples` that `--fill-gaps` wrote as silence, once for the
    /// stream and not for each presentation.
    pub filled_samples: u64,
    pub final_sample_rate: u32,
    pub start_time: Instant,
    pub presentations: Vec<PresentationSummary>,
}

/// Stream statistics the parser thread reports back while it runs.
struct ParserCounters {
    branches: Arc<AtomicU64>,
    invalid_branches: Arc<AtomicU64>,
    evo_checked: Arc<AtomicU64>,
    evo_failed: Arc<AtomicU64>,
}

/// What a single presentation wrote.
pub struct PresentationSummary {
    pub index: usize,
    pub format: &'static str,
    pub channels: Option<usize>,
    pub files: Vec<PathBuf>,
    pub segments: Vec<SegmentSummary>,
}

// Control messages travel in-band on the data channels, in order with the
// frames they relate to. A stage that hits a fatal error forwards it
// downstream and exits; the writer finalizes output files before reporting.
enum ExtractMsg {
    Frame(u64, Frame),
    Fatal(PipelineError),
}

enum ParseMsg {
    Au(u64, Box<AccessUnit>, bool),
    // Parser lost stream state; the decoder must reset in lockstep.
    Resync,
    // A frame the parser could not read; the decoder writes silence in its place.
    Lost(u64),
    Fatal(PipelineError),
}

enum DecodeMsg {
    // One entry per presentation; substreams are decoded once and shared
    Decoded(Box<[Option<DecodedAccessUnit>; MAX_PRESENTATIONS]>),
    // The bed a major sync names for the objects it declares, sent when it changes
    DeclaredBed(Option<Vec<usize>>),
    Fatal(PipelineError),
}

pub fn run_threaded_pipeline(
    args: &DecodeArgs,
    fail_level: Level,
    strict_mode: bool,
    pb: Option<&ProgressBar>,
    records: Option<ProgressRecords>,
) -> Result<DecodeSummary, PipelineError> {
    // Payloads are boxed, so capacity is a plain backpressure knob.
    let (tx_extract, rx_extract) = bounded::<ExtractMsg>(32);
    let (tx_parse, rx_parse) = bounded::<ParseMsg>(32);
    let (tx_decode, rx_decode) = bounded::<DecodeMsg>(32);

    let required_presentations = args.presentation.to_required_presentations();
    let skipped_frames = Arc::new(AtomicU64::new(0));
    let concealed_frames = Arc::new(AtomicU64::new(0));
    let branches = Arc::new(AtomicU64::new(0));
    let invalid_branches = Arc::new(AtomicU64::new(0));
    let evo_checked = Arc::new(AtomicU64::new(0));
    let evo_failed = Arc::new(AtomicU64::new(0));

    let mut outputs = PresentationOutputs {
        handlers: core::array::from_fn(|_| None),
        base_path: args.output_path.clone(),
        requested_format: args.format,
        single_output: args.presentation.is_single_output(),
        bed_conform: args.bed_conform,
        metadata_only: args.metadata_only,
        fill_gaps: args.fill_gaps,
        filled_samples: 0,
        warp_mode: args.warp_mode,
        frame_rate: args.frame_rate,
        probe_range: args.probe_range,
        declared_bed: None,
        start_time: Instant::now(),
    };

    scope(|s| {
        let input_path = args.input.clone();

        let skipped = Arc::clone(&skipped_frames);
        s.spawn(move |_| run_extractor_thread(input_path, tx_extract, strict_mode, skipped));

        let counters = ParserCounters {
            branches: Arc::clone(&branches),
            invalid_branches: Arc::clone(&invalid_branches),
            evo_checked: Arc::clone(&evo_checked),
            evo_failed: Arc::clone(&evo_failed),
        };
        let evo_key = args.evo_key.clone();
        s.spawn(move |_| {
            run_parser_thread(
                rx_extract,
                tx_parse,
                fail_level,
                required_presentations,
                strict_mode,
                counters,
                evo_key,
            )
        });

        let concealment = Concealment::new(Arc::clone(&concealed_frames));
        s.spawn(move |_| {
            run_decoder_thread(
                rx_parse,
                tx_decode,
                fail_level,
                required_presentations,
                strict_mode,
                concealment,
            )
        });

        match run_writer_main(rx_decode, &mut outputs, pb, records) {
            Ok(()) if outputs.summary().decoded_frames == 0 => Err(PipelineError::Parse(anyhow!(
                "no access unit in the stream could be decoded"
            ))),
            Ok(()) => Ok(DecodeSummary {
                skipped_frames: skipped_frames.load(Ordering::Relaxed),
                concealed_frames: concealed_frames.load(Ordering::Relaxed),
                branches: branches.load(Ordering::Relaxed),
                invalid_branches: invalid_branches.load(Ordering::Relaxed),
                evo_checked: evo_checked.load(Ordering::Relaxed),
                evo_failed: evo_failed.load(Ordering::Relaxed),
                ..outputs.summary()
            }),
            Err(e) => Err(e),
        }
    })
    .unwrap() // scope().unwrap() is safe here as we handle errors internally
}

fn run_extractor_thread(
    input_path: PathBuf,
    tx: Sender<ExtractMsg>,
    strict_mode: bool,
    skipped_frames: Arc<AtomicU64>,
) {
    let mut extractor = Extractor::default();
    let mut frame_index = 0u64;

    let mut input_reader = match InputReader::new(&input_path) {
        Ok(reader) => reader,
        Err(e) => {
            let _ = tx.send(ExtractMsg::Fatal(PipelineError::Input(e)));
            return;
        }
    };

    let mut supplied = 0u64;
    let mut stopped = false;

    let result = input_reader.process_chunks(64 * 1024, |chunk| {
        supplied += chunk.len() as u64;
        extractor.push_bytes(chunk);

        while let Some(frame_result) = extractor.next() {
            match frame_result {
                Ok(frame) => {
                    if tx.send(ExtractMsg::Frame(frame_index, frame)).is_err() {
                        // Downstream exited; stop reading
                        stopped = true;
                        return Ok(false);
                    }
                    frame_index += 1;
                }
                Err(truehd::utils::errors::ExtractError::InsufficientData) => break,
                Err(e) => {
                    skipped_frames.store(extractor.error_count() as u64, Ordering::Relaxed);
                    if strict_mode {
                        let _ = tx.send(ExtractMsg::Fatal(PipelineError::Parse(
                            anyhow::Error::new(e).context(Coded {
                                code: code::EXTRACT_ERROR,
                                message: "Extract error".into(),
                            }),
                        )));
                        stopped = true;
                        return Ok(false);
                    }
                    // The extractor resyncs on the next call; the frames up to there are lost
                    warn!(code = code::EXTRACT_ERROR, rule:% = e.rule_id(); "Extract error: {e}");
                }
            }
        }

        Ok(true)
    });

    if let Err(e) = result {
        let _ = tx.send(ExtractMsg::Fatal(PipelineError::Input(e)));
        return;
    }

    let trailing = supplied.saturating_sub(extractor.stream_position());
    if trailing > 0 && !stopped {
        let message =
            format!("{trailing} byte(s) at the end of the input are not a complete frame");
        if strict_mode {
            let _ = tx.send(ExtractMsg::Fatal(PipelineError::Parse(anyhow::Error::msg(
                Coded {
                    code: code::TRAILING_BYTES,
                    message,
                },
            ))));
        } else {
            warn!(code = code::TRAILING_BYTES; "{message}");
        }
    }
}

fn run_parser_thread(
    rx: Receiver<ExtractMsg>,
    tx: Sender<ParseMsg>,
    fail_level: Level,
    required_presentations: [bool; MAX_PRESENTATIONS],
    strict_mode: bool,
    counters: ParserCounters,
    evo_key: Option<EvoKey>,
) {
    let ParserCounters {
        branches,
        invalid_branches,
        evo_checked,
        evo_failed,
    } = counters;
    let mut parser = Parser::default();
    parser.set_fail_level(fail_level);
    parser.set_required_presentations(&required_presentations);
    let mut segment_detector = SegmentDetector::new();
    let mut resyncing = false;
    let mut verifier = evo_key.map(EvoVerifier::new);

    for msg in rx {
        match msg {
            ExtractMsg::Frame(index, frame) => match parser.parse(&frame) {
                Ok(au) => {
                    if resyncing {
                        info!("Recovered parsing at frame {index}");
                        resyncing = false;
                    }
                    if let Some(verifier) = &mut verifier {
                        let status = verifier.check(&au, frame.as_ref());
                        evo_checked.store(verifier.checked() as u64, Ordering::Relaxed);
                        evo_failed.store(verifier.failed() as u64, Ordering::Relaxed);

                        if matches!(status, EvoProtectionStatus::Mismatch { .. }) {
                            let message = format!("Evolution protection mismatch at frame {index}");
                            if strict_mode {
                                let _ = tx.send(ParseMsg::Fatal(PipelineError::Parse(
                                    anyhow::Error::msg(Coded {
                                        code: code::PROTECTION_MISMATCH,
                                        message,
                                    }),
                                )));
                                return;
                            }
                            warn!(code = code::PROTECTION_MISMATCH; "{message}");
                        }
                    }

                    let stream_changed = segment_detector.check(&au);
                    // The flag also covers substream_info changes, which the
                    // segment detector reports separately
                    if au.has_valid_branch && !stream_changed {
                        branches.fetch_add(1, Ordering::Relaxed);
                    }
                    // Taken as they are counted, so the parser's list stays short.
                    let invalid = parser
                        .take_branches()
                        .iter()
                        .filter(|b| !b.is_valid())
                        .count();
                    invalid_branches.fetch_add(invalid as u64, Ordering::Relaxed);
                    if tx
                        .send(ParseMsg::Au(index, Box::new(au), stream_changed))
                        .is_err()
                    {
                        return;
                    }
                }
                Err(e) => {
                    if strict_mode {
                        let _ = tx.send(ParseMsg::Fatal(PipelineError::Parse(e.context(Coded {
                            code: code::PARSE_ERROR,
                            message: format!("Parse error at frame {index}"),
                        }))));
                        return;
                    }
                    if resyncing {
                        debug!("Skipping frame {index} until next major sync: {e}");
                    } else {
                        warn!(
                            code = code::PARSE_ERROR, rule:% = e.rule_id();
                            "Parse error at frame {index}: {e}; resuming at next major sync"
                        );
                        parser.reset_for_next_major_sync();
                        resyncing = true;
                        if tx.send(ParseMsg::Resync).is_err() {
                            return;
                        }
                    }
                    if tx.send(ParseMsg::Lost(index)).is_err() {
                        return;
                    }
                }
            },
            ExtractMsg::Fatal(e) => {
                let _ = tx.send(ParseMsg::Fatal(e));
                return;
            }
        }
    }

    if let Some(verifier) = &verifier
        && verifier.secondary_seen()
    {
        debug!("Secondary Evolution protection words were present but are not verified");
    }
}

fn run_decoder_thread(
    rx: Receiver<ParseMsg>,
    tx: Sender<DecodeMsg>,
    fail_level: Level,
    required_presentations: [bool; MAX_PRESENTATIONS],
    strict_mode: bool,
    mut concealment: Concealment,
) {
    let mut decoder = Decoder::default();
    decoder.set_fail_level(fail_level);
    let mut resyncing = false;
    let mut stream_changed = false;
    let mut declared_bed = None;

    for msg in rx {
        match msg {
            ParseMsg::Au(index, au, changed) => {
                if let Some(major_sync) = &au.major_sync_info {
                    let bed = major_sync
                        .channel_meaning
                        .extra_channel_meaning()
                        .filter(|extra| extra.carries_objects())
                        .map(|extra| BedInstance::channel_ids(&extra.bed_assignment()));
                    if bed != declared_bed {
                        declared_bed = bed.clone();
                        if tx.send(DecodeMsg::DeclaredBed(bed)).is_err() {
                            return;
                        }
                    }
                }

                // Held until an access unit decodes, since one that fails carries nothing on.
                stream_changed |= changed;
                match decoder.decode_presentations(&au, &required_presentations) {
                    Ok(mut decoded) => {
                        if resyncing {
                            info!("Recovered decoding at frame {index}");
                            resyncing = false;
                        }
                        concealment.end_run();
                        concealment.learn(&decoded);
                        if std::mem::take(&mut stream_changed) {
                            for slot in decoded.iter_mut().flatten() {
                                slot.substream_info_changed = true;
                            }
                        }
                        if tx.send(DecodeMsg::Decoded(decoded)).is_err() {
                            return;
                        }
                    }
                    Err(e) => {
                        if strict_mode {
                            let _ = tx.send(DecodeMsg::Fatal(PipelineError::Decode(e.context(
                                Coded {
                                    code: code::DECODE_ERROR,
                                    message: format!("Decode error at frame {index}"),
                                },
                            ))));
                            return;
                        }
                        if resyncing {
                            debug!("Skipping frame {index} until next major sync: {e}");
                        } else {
                            warn!(
                                code = code::DECODE_ERROR, rule:% = e.rule_id();
                                "Decode error at frame {index}: {e}; resuming at next major sync"
                            );
                            resyncing = true;
                        }
                        decoder.reset_for_next_major_sync();
                        if !concealment.conceal(index, &tx) {
                            return;
                        }
                    }
                }
            }
            ParseMsg::Resync => {
                decoder.reset_for_next_major_sync();
                resyncing = true;
            }
            ParseMsg::Lost(index) => {
                if !concealment.conceal(index, &tx) {
                    return;
                }
            }
            ParseMsg::Fatal(e) => {
                let _ = tx.send(DecodeMsg::Fatal(e));
                return;
            }
        }
    }

    concealment.end_run();
}

/// Silence written in place of access units that cannot be decoded.
struct Concealment {
    /// Silence in the layout last decoded.
    silence: Option<Box<[Option<DecodedAccessUnit>; MAX_PRESENTATIONS]>>,
    /// First frame and length of the run being concealed.
    run: Option<(u64, u64)>,
    concealed_frames: Arc<AtomicU64>,
}

impl Concealment {
    fn new(concealed_frames: Arc<AtomicU64>) -> Self {
        Self {
            silence: None,
            run: None,
            concealed_frames,
        }
    }

    /// Rebuilds the silence only when the layout changes, as a `DecodedAccessUnit` is sized
    /// for the largest access unit.
    fn learn(&mut self, decoded: &[Option<DecodedAccessUnit>; MAX_PRESENTATIONS]) {
        let same_layout = self.silence.as_deref().is_some_and(|silence| {
            silence
                .iter()
                .zip(decoded)
                .all(|(silence, decoded)| match (silence, decoded) {
                    (Some(silence), Some(decoded)) => {
                        silence.sampling_frequency == decoded.sampling_frequency
                            && silence.channel_count == decoded.channel_count
                            && silence.channel_labels == decoded.channel_labels
                    }
                    (None, None) => true,
                    _ => false,
                })
        });

        if !same_layout {
            self.silence = Some(Box::new(core::array::from_fn(|slot| {
                decoded[slot].as_ref().map(silence_like)
            })));
        }
    }

    /// Writes silence for frame `index`, or nothing before an access unit has been decoded
    /// to give the layout. Returns false once the writer has gone.
    fn conceal(&mut self, index: u64, tx: &Sender<DecodeMsg>) -> bool {
        let Some(silence) = &self.silence else {
            return true;
        };

        self.run = Some(match self.run {
            Some((first, frames)) => (first, frames + 1),
            None => (index, 1),
        });
        self.concealed_frames.fetch_add(1, Ordering::Relaxed);

        tx.send(DecodeMsg::Decoded(silence.clone())).is_ok()
    }

    fn end_run(&mut self) {
        let Some((first, frames)) = self.run.take() else {
            return;
        };

        let duration_ms = self
            .silence
            .as_deref()
            .and_then(|silence| silence.iter().flatten().next())
            .map_or(0.0, |silence| {
                (frames * silence.sample_length as u64) as f64 * 1000.0
                    / silence.sampling_frequency as f64
            });

        warn!(
            code = code::SILENCE_WRITTEN;
            "Replaced {frames} undecodable frame(s) from frame {first} with {duration_ms:.1} ms of silence"
        );
    }
}

/// Silence in the layout of `decoded`, a whole access unit long even where a terminator
/// shortened `decoded`.
fn silence_like(decoded: &DecodedAccessUnit) -> DecodedAccessUnit {
    // As `FormatInfo::samples_per_au`: 40 at 44.1/48 kHz, 80 at 88.2/96, 160 at 176.4/192.
    let sample_length =
        (decoded.sampling_frequency / BASE_SAMPLING_RATE_CD) as usize * BASE_SAMPLES_PER_AU;
    DecodedAccessUnit {
        sampling_frequency: decoded.sampling_frequency,
        sample_length,
        channel_count: decoded.channel_count,
        pcm_data: vec![[0; 16]; sample_length],
        channel_labels: decoded.channel_labels.clone(),
        oamd: Vec::new(),
        is_duplicate: false,
        gap_before: 0,
        substream_info_changed: false,
    }
}

/// Per-presentation output handlers, created lazily when a presentation
/// first produces audio (the decoder may remap unavailable presentations
/// to lower indices, so which slots fill up is only known at runtime).
struct PresentationOutputs {
    handlers: [Option<DecodeHandler>; MAX_PRESENTATIONS],
    base_path: Option<PathBuf>,
    requested_format: AudioFormat,
    single_output: bool,
    bed_conform: bool,
    metadata_only: bool,
    fill_gaps: bool,
    filled_samples: u64,
    warp_mode: Option<WarpMode>,
    frame_rate: Option<FrameRate>,
    probe_range: u64,
    declared_bed: Option<Vec<usize>>,
    start_time: Instant,
}

impl PresentationOutputs {
    fn handler_for(&mut self, slot: usize) -> &mut DecodeHandler {
        if self.handlers[slot].is_none() {
            let format = if slot == 3 {
                if self.requested_format != AudioFormat::Caf {
                    info!(
                        "Presentation 3 output uses CAF format, ignoring --format {:?}",
                        self.requested_format
                    );
                }
                AudioFormat::Caf
            } else {
                self.requested_format
            };

            let path = self.base_path.as_ref().map(|base| {
                if self.single_output {
                    base.clone()
                } else {
                    path_with_presentation_suffix(base, slot)
                }
            });

            if let Some(ref p) = path {
                info!("Presentation {slot} output: {}", p.display());
            }

            // Bed conformance only applies to the object audio presentation
            let mut handler = DecodeHandler::new(
                path,
                format,
                self.bed_conform && slot == 3,
                self.metadata_only,
                self.warp_mode,
                self.frame_rate,
                self.probe_range,
            );
            handler.start_time = self.start_time;
            if slot == 3 {
                handler.set_declared_bed(self.declared_bed.clone());
            }
            self.handlers[slot] = Some(handler);
        }

        self.handlers[slot].as_mut().unwrap()
    }

    fn finalize_all(&mut self) -> Result<()> {
        for handler in self.handlers.iter_mut().flatten() {
            handler.finalize()?;
        }
        Ok(())
    }

    fn finalize_best_effort(&mut self) {
        // Patch output headers so already-written audio stays playable
        if let Err(e) = self.finalize_all() {
            warn!(code = code::FINALIZE_FAILED; "Failed to finalize output files after error: {e}");
        }
    }

    fn summary(&self) -> DecodeSummary {
        let mut summary = DecodeSummary {
            skipped_frames: 0,
            concealed_frames: 0,
            branches: 0,
            invalid_branches: 0,
            evo_checked: 0,
            evo_failed: 0,
            decoded_frames: 0,
            total_samples: 0,
            filled_samples: self.filled_samples,
            final_sample_rate: 48000,
            start_time: self.start_time,
            presentations: Vec::new(),
        };

        for (index, handler) in self.handlers.iter().enumerate() {
            let Some(handler) = handler else { continue };

            summary.decoded_frames = summary.decoded_frames.max(handler.decoded_frames);
            summary.total_samples = summary.total_samples.max(handler.total_samples);
            summary.final_sample_rate = handler.final_sample_rate;

            summary.presentations.push(PresentationSummary {
                index,
                format: handler.format_name(),
                channels: handler.channel_count(),
                files: handler.produced_files().to_vec(),
                segments: handler.segments().to_vec(),
            });
        }

        summary
    }
}

fn path_with_presentation_suffix(base: &Path, slot: usize) -> PathBuf {
    let mut path = base.as_os_str().to_owned();
    path.push(format!("_p{slot}"));
    PathBuf::from(path)
}

fn run_writer_main(
    rx: Receiver<DecodeMsg>,
    outputs: &mut PresentationOutputs,
    pb: Option<&ProgressBar>,
    mut records: Option<ProgressRecords>,
) -> Result<(), PipelineError> {
    let mut stream_au = 0;
    let mut stream_time = 0.0;
    let mut stream_samples = 0;
    let mut sample_rate = 0;

    for msg in rx {
        match msg {
            DecodeMsg::Decoded(mut slots) => {
                // Every presentation of an access unit lasts the same time, and has the
                // same time missing ahead of it, which none has that restates the one before.
                let first = slots.iter().flatten().find(|decoded| !decoded.is_duplicate);
                let length =
                    first.map(|decoded| (decoded.sample_length as u64, decoded.sampling_frequency));
                let gap = first
                    .filter(|_| outputs.fill_gaps)
                    .map_or(0, |decoded| decoded.gap_before);

                if let (true, Some(decoded)) = (gap > 0, first) {
                    warn!(
                        code = code::GAP_FILLED;
                        "Filled {gap} sample(s) ({:.1} ms) of missing time ahead of access unit {stream_au} with silence",
                        gap as f64 * 1000.0 / decoded.sampling_frequency as f64
                    );
                }

                for slot in 0..MAX_PRESENTATIONS {
                    let Some(decoded) = slots[slot].take() else {
                        continue;
                    };

                    let handler = outputs.handler_for(slot);
                    if let Err(e) = process_frame(handler, decoded, gap, stream_au, stream_time, pb)
                    {
                        outputs.finalize_best_effort();
                        return Err(PipelineError::Write(e));
                    }
                }

                // The silence is time of the stream, and not one of its access units.
                if let Some((_, rate)) = length
                    && gap > 0
                {
                    stream_time += gap as f64 / rate as f64;
                    stream_samples += gap as u64;
                    outputs.filled_samples += gap as u64;
                }

                stream_au += 1;
                if let Some((samples, rate)) = length {
                    stream_time += samples as f64 / rate as f64;
                    stream_samples += samples;
                    sample_rate = rate;
                }
                if let Some(pb) = pb {
                    pb.set_position(stream_au);
                }
                if let Some(records) = &mut records {
                    records.update(Progress {
                        frames: stream_au,
                        samples: stream_samples,
                        sample_rate,
                        time: stream_time,
                    });
                }
            }
            DecodeMsg::DeclaredBed(bed) => {
                if let Some(handler) = &mut outputs.handlers[3] {
                    handler.set_declared_bed(bed.clone());
                }
                outputs.declared_bed = bed;
            }
            DecodeMsg::Fatal(e) => {
                outputs.finalize_best_effort();
                return Err(e);
            }
        }
    }

    outputs
        .finalize_all()
        .map_err(|e| PipelineError::Write(e.context("finalizing output files")))?;

    if let Some(records) = &mut records
        && stream_au > 0
    {
        records.report(Progress {
            frames: stream_au,
            samples: stream_samples,
            sample_rate,
            time: stream_time,
        });
    }
    Ok(())
}

fn process_frame(
    handler: &mut DecodeHandler,
    decoded: DecodedAccessUnit,
    gap: usize,
    stream_au: u64,
    stream_time: f64,
    pb: Option<&ProgressBar>,
) -> Result<()> {
    if decoded.substream_info_changed || handler.segment_cannot_hold(&decoded) {
        handler.handle_stream_restart(stream_au)?;
    }

    handler.handle_decoded_frame(decoded, gap, stream_time, &pb.cloned(), handler.start_time)?;

    Ok(())
}

struct SegmentDetector {
    current_substream_info: Option<u8>,
    current_extended_substream_info: Option<u8>,
}

impl SegmentDetector {
    fn new() -> Self {
        Self {
            current_substream_info: None,
            current_extended_substream_info: None,
        }
    }

    fn check(&mut self, access_unit: &AccessUnit) -> bool {
        if let Some(major_sync) = &access_unit.major_sync_info {
            let substream_changed = match self.current_substream_info {
                Some(current) if current != major_sync.substream_info => {
                    info!(
                        "substream_info changed: {:#04X} -> {:#04X}",
                        current, major_sync.substream_info
                    );
                    true
                }
                None => {
                    self.current_substream_info = Some(major_sync.substream_info);
                    false
                }
                _ => false,
            };

            let extended_changed = match self.current_extended_substream_info {
                Some(current) if current != major_sync.extended_substream_info => {
                    info!(
                        "extended_substream_info changed: {:#04X} -> {:#04X}",
                        current, major_sync.extended_substream_info
                    );
                    true
                }
                None => {
                    self.current_extended_substream_info = Some(major_sync.extended_substream_info);
                    false
                }
                _ => false,
            };

            self.current_substream_info = Some(major_sync.substream_info);
            self.current_extended_substream_info = Some(major_sync.extended_substream_info);

            substream_changed || extended_changed
        } else {
            false
        }
    }
}

fn json_paths(files: &[PathBuf]) -> String {
    let files: Vec<String> = files
        .iter()
        .map(|file| crate::json::escape(&file.to_string_lossy()))
        .collect();
    files.join(",")
}

impl SegmentSummary {
    fn to_json(&self) -> String {
        let (bed_channels, objects) = match self.atmos {
            Some((bed_channels, objects)) => (bed_channels.to_string(), objects.to_string()),
            None => ("null".to_string(), "null".to_string()),
        };
        format!(
            r#"{{"startFrame":{},"startTime":{},"frames":{},"samples":{},"sampleRate":{},"format":{},"channels":{},"bedChannels":{},"objects":{},"files":[{}]}}"#,
            self.start_frame,
            self.start_time,
            self.frames,
            self.samples,
            self.sample_rate,
            crate::json::escape(self.format),
            self.channels,
            bed_channels,
            objects,
            json_paths(&self.files)
        )
    }
}

impl DecodeSummary {
    /// Result summary for callers that drive the CLI as a subprocess.
    pub fn to_json(&self, input: &Path) -> String {
        let presentations: Vec<String> = self
            .presentations
            .iter()
            .map(|presentation| {
                let files = json_paths(&presentation.files);
                let channels = match presentation.channels {
                    Some(channels) => channels.to_string(),
                    None => "null".to_string(),
                };
                let segments: Vec<String> = presentation
                    .segments
                    .iter()
                    .map(SegmentSummary::to_json)
                    .collect();
                format!(
                    r#"{{"index":{},"format":{},"channels":{},"files":[{}],"segments":[{}]}}"#,
                    presentation.index,
                    crate::json::escape(presentation.format),
                    channels,
                    files,
                    segments.join(",")
                )
            })
            .collect();

        format!(
            r#"{{"version":{},"input":{},"frames":{},"skippedFrames":{},"concealedFrames":{},"branches":{},"invalidBranches":{},"evoChecked":{},"evoFailed":{},"samples":{},"filledSamples":{},"sampleRate":{},"presentations":[{}]}}"#,
            crate::json::escape(env!("CARGO_PKG_VERSION")),
            crate::json::escape(&input.to_string_lossy()),
            self.decoded_frames,
            self.skipped_frames,
            self.concealed_frames,
            self.branches,
            self.invalid_branches,
            self.evo_checked,
            self.evo_failed,
            self.total_samples,
            self.filled_samples,
            self.final_sample_rate,
            presentations.join(",")
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{
        Concealment, DecodeMsg, DecodeSummary, DecodedAccessUnit, Extractor, MAX_PRESENTATIONS,
        ParseMsg, PipelineError, PresentationOutputs, run_decoder_thread, run_threaded_pipeline,
        run_writer_main,
    };
    use crate::cli::command::{AudioFormat, Cli, Commands, PresentationSelection};
    use clap::Parser;
    use crossbeam::channel::unbounded;
    use log::Level;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU64, Ordering};
    use tempfile::TempDir;
    use truehd::process::EXAMPLE_DATA;

    /// Six copies of the example stream's two access units.
    const ACCESS_UNITS: u64 = 12;

    fn run(
        bytes: &[u8],
        format: AudioFormat,
        strict: bool,
    ) -> (TempDir, Result<DecodeSummary, PipelineError>) {
        run_with(bytes, &[], format, strict)
    }

    fn run_with(
        bytes: &[u8],
        options: &[&str],
        format: AudioFormat,
        strict: bool,
    ) -> (TempDir, Result<DecodeSummary, PipelineError>) {
        let dir = tempfile::tempdir().unwrap();
        let input = dir.path().join("input.thd");
        std::fs::write(&input, bytes).unwrap();
        let output = dir.path().join("out");

        let cli = Cli::try_parse_from(
            [
                "truehdd".as_ref(),
                "decode".as_ref(),
                input.as_os_str(),
                "--output-path".as_ref(),
                output.as_os_str(),
            ]
            .into_iter()
            .chain(options.iter().map(AsRef::as_ref)),
        )
        .unwrap();
        let Commands::Decode(mut args) = cli.command else {
            unreachable!()
        };
        args.format = format;

        let result = run_threaded_pipeline(&args, Level::Error, strict, None, None);

        (dir, result)
    }

    fn decode(bytes: &[u8]) -> Result<u64, PipelineError> {
        run(bytes, AudioFormat::Caf, false)
            .1
            .map(|summary| summary.decoded_frames)
    }

    fn decode_to_pcm(bytes: &[u8]) -> (DecodeSummary, Vec<u8>) {
        let (_dir, result) = run(bytes, AudioFormat::Pcm, false);
        let summary = result.unwrap_or_else(|e| panic!("{:#}", e.into_error()));
        let pcm = std::fs::read(&summary.presentations[0].files[0]).unwrap();

        (summary, pcm)
    }

    /// The example stream is a 16-byte timestamp and two access units. Repeating only the
    /// access units keeps a single timestamp at the start, so the extractor skips nothing.
    fn example_stream() -> Vec<u8> {
        let mut data = EXAMPLE_DATA.to_vec();

        for _ in 1..6 {
            data.extend_from_slice(&EXAMPLE_DATA[16..]);
        }

        data
    }

    #[test]
    fn a_stream_with_nothing_decodable_is_a_parse_failure() {
        for bytes in [&[][..], &[0x5a; 4096][..]] {
            assert!(matches!(decode(bytes), Err(PipelineError::Parse(_))));
        }
    }

    /// The last access unit cut short. Nothing can be decoded from it, which is a warning
    /// unless the run is strict.
    #[test]
    fn a_strict_decode_fails_on_a_last_frame_cut_short() {
        let stream = example_stream();
        let cut = &stream[..stream.len() - 10];

        assert_eq!(decode(cut).unwrap(), ACCESS_UNITS - 1);
        assert!(matches!(
            run(cut, AudioFormat::Caf, true).1,
            Err(PipelineError::Parse(_))
        ));
    }

    /// A payload byte of the third access unit flipped. The parser rejects it and cannot
    /// read the fourth either, which carries no major sync, so two access units are lost
    /// and decoding resumes at the fifth.
    #[test]
    fn access_units_the_parser_rejects_are_written_as_silence() {
        let clean = example_stream();
        let mut lossy = clean.clone();
        // The third access unit starts where the first copy of the example stream ends.
        lossy[EXAMPLE_DATA.len() + 60] ^= 0xFF;

        let (reference, expected) = decode_to_pcm(&clean);
        let (summary, pcm) = decode_to_pcm(&lossy);

        assert_eq!(reference.skipped_frames, 0);
        assert_eq!(reference.concealed_frames, 0);
        assert_eq!(summary.concealed_frames, 2);
        assert_eq!(
            summary.decoded_frames, ACCESS_UNITS,
            "every access unit is written"
        );
        assert_eq!(
            summary.total_samples, reference.total_samples,
            "the output keeps the length of the stream"
        );
        assert_eq!(pcm.len(), expected.len());

        // Three bytes a sample, so an access unit is 120 bytes a channel.
        let frame = 120 * summary.presentations[0].channels.unwrap();
        let lost = 2 * frame..4 * frame;

        assert!(
            expected[lost.clone()].iter().any(|&byte| byte != 0),
            "the stream carries audio where the loss is, or silence proves nothing"
        );
        assert!(
            pcm[lost.clone()].iter().all(|&byte| byte == 0),
            "the loss is silent"
        );
        assert_eq!(pcm[..lost.start], expected[..lost.start], "before the loss");
        assert_eq!(pcm[lost.end..], expected[lost.end..], "after it, in place");
    }

    /// A stream that turns from 5.1 to Atmos part way through starts a segment whose
    /// object metadata only arrives some access units in. The segment is named after
    /// the access unit it starts at, and its DAMF header has to name the audio and
    /// metadata files as they were written.
    #[test]
    fn a_segment_header_names_the_files_written() {
        let surround = include_bytes!("../../../truehd/tests/assets/fbb_6ch.mlp");
        let segment_start = decode(surround).unwrap();

        let mut bytes = surround.to_vec();
        bytes.extend_from_slice(include_bytes!(
            "../../../truehd/tests/assets/fba_atmos_dimtrim.mlp"
        ));
        let (dir, result) = run_with(&bytes, &["--presentation", "3"], AudioFormat::Caf, false);
        result.unwrap_or_else(|e| panic!("{:#}", e.into_error()));

        let header = dir.path().join(format!("out_{segment_start}.atmos"));
        let header = std::fs::read_to_string(&header).expect("the Atmos segment has a header");
        for key in ["audio: ", "metadata: "] {
            let name = header
                .lines()
                .find_map(|line| line.trim().strip_prefix(key))
                .unwrap();
            assert!(dir.path().join(name).is_file(), "{name} is not written");
        }
    }

    /// Atmos metadata that only arrives once the audio file is open finds its channel
    /// count already stated, so the bed stays as decoded.
    #[test]
    fn metadata_after_the_probe_leaves_the_bed_as_decoded() {
        let mut bytes = include_bytes!("../../../truehd/tests/assets/fba_atmos_cbi.mlp").to_vec();
        bytes.extend_from_slice(include_bytes!(
            "../../../truehd/tests/assets/fba_atmos_obj.mlp"
        ));
        let audio = |options: &[&str]| {
            let (dir, result) = run_with(&bytes, options, AudioFormat::Caf, false);
            result.unwrap_or_else(|e| panic!("{:#}", e.into_error()));
            std::fs::read(dir.path().join("out.atmos.audio")).unwrap()
        };

        let decoded = audio(&["--presentation", "3"]);
        let probed = audio(&["--presentation", "3", "--bed-conform", "--probe-range", "1"]);

        assert!(probed == decoded, "the audio is not the decoded channels");
    }

    /// A probe still waiting for Atmos metadata when the stream ends holds every access
    /// unit decoded so far.
    #[test]
    fn a_stream_shorter_than_the_probe_is_written() {
        let bytes = include_bytes!("../../../truehd/tests/assets/fba_atmos_cbi.mlp");
        let (dir, result) = run_with(
            bytes,
            &["--presentation", "3", "--bed-conform"],
            AudioFormat::Caf,
            false,
        );
        let summary = result.unwrap_or_else(|e| panic!("{:#}", e.into_error()));

        assert_eq!(summary.presentations[0].files, [dir.path().join("out.caf")]);
    }

    /// The object presentation's second segment follows a first of 400 access units, and
    /// its metadata arrives 136 in. That is inside a probe range of 200 counted from the
    /// segment, and outside one that counts the first segment too.
    #[test]
    fn a_later_segment_is_probed_for_the_whole_range() {
        let parts: [&[u8]; 4] = [
            include_bytes!("../../../truehd/tests/assets/fba_atmos_dimtrim.mlp"),
            include_bytes!("../../../truehd/tests/assets/fbb_6ch.mlp"),
            include_bytes!("../../../truehd/tests/assets/fba_atmos_cbi.mlp"),
            include_bytes!("../../../truehd/tests/assets/fba_atmos_obj.mlp"),
        ];
        let (_dir, result) = run_with(
            &parts.concat(),
            &[
                "--presentation",
                "3",
                "--bed-conform",
                "--probe-range",
                "200",
            ],
            AudioFormat::Caf,
            false,
        );
        let summary = result.unwrap_or_else(|e| panic!("{:#}", e.into_error()));
        let objects = summary.presentations.iter().find(|p| p.index == 3);

        // A full 7.1.2 bed and the segment's 15 objects.
        assert_eq!(objects.unwrap().channels, Some(25));
    }

    /// Two streams with the same `substream_info`, of six and of eight channels. One
    /// file states one channel count and layout, so the second stream gets its own,
    /// the same file it decodes to alone.
    #[test]
    fn a_channel_count_change_starts_a_segment() {
        let eight = include_bytes!("../../../truehd/tests/assets/fba_192k_8ch.mlp");
        let mut bytes = include_bytes!("../../../truehd/tests/assets/fba_192k.mlp").to_vec();
        bytes.extend_from_slice(eight);
        let files = |bytes: &[u8]| {
            let (dir, result) = run(bytes, AudioFormat::Caf, false);
            let summary = result.unwrap_or_else(|e| panic!("{:#}", e.into_error()));
            (dir, summary.presentations[0].files.clone())
        };

        let (_spliced_dir, spliced) = files(&bytes);
        let (_alone_dir, alone) = files(eight);

        assert_eq!(spliced.len(), 2);
        assert!(std::fs::read(&spliced[1]).unwrap() == std::fs::read(&alone[0]).unwrap());
    }

    /// The result places each segment in the stream and gives it its own files.
    #[test]
    fn a_segment_is_listed_with_its_place_and_its_files() {
        let six = include_bytes!("../../../truehd/tests/assets/fba_192k.mlp");
        let first = decode(six).unwrap();

        let mut bytes = six.to_vec();
        bytes.extend_from_slice(include_bytes!(
            "../../../truehd/tests/assets/fba_192k_8ch.mlp"
        ));
        let (_dir, result) = run(&bytes, AudioFormat::Caf, false);
        let summary = result.unwrap_or_else(|e| panic!("{:#}", e.into_error()));
        let presentation = &summary.presentations[0];
        let segments = &presentation.segments;

        let listed: Vec<_> = segments
            .iter()
            .map(|segment| (segment.start_frame, segment.channels, &segment.files[..]))
            .collect();
        assert_eq!(
            listed,
            [
                (0, 6, &presentation.files[..1]),
                (first, 8, &presentation.files[1..])
            ]
        );

        // An access unit lasts a 1200th of a second at this rate.
        assert!((segments[1].start_time - first as f64 / 1200.0).abs() < 1e-9);
        assert_eq!(
            segments[0].frames + segments[1].frames,
            summary.decoded_frames
        );
    }

    /// Runs the decoder thread over the example stream. The access units in `rejected`
    /// get a sample the decoder cannot decode, which it finds after taking their major
    /// sync, and those in `changed` are sent as changing the stream.
    fn decode_rejecting(rejected: &[usize], changed: &[usize]) -> (Vec<DecodeMsg>, u64) {
        decode_stream_rejecting(&example_stream(), rejected, changed)
    }

    /// [`decode_rejecting`] over any stream.
    fn decode_stream_rejecting(
        stream: &[u8],
        rejected: &[usize],
        changed: &[usize],
    ) -> (Vec<DecodeMsg>, u64) {
        let mut extractor = Extractor::default();
        extractor.push_bytes(stream);
        let mut parser = truehd::process::parse::Parser::default();
        let (tx_parse, rx_parse) = unbounded();

        for (index, frame) in extractor.map_while(Result::ok).enumerate() {
            let mut au = parser.parse(&frame).unwrap();
            if rejected.contains(&index) {
                // A sample far outside the range a 24-bit substream can decode to.
                au.substream_segment[0].block[0].block_data[0] = [i32::MAX; 16];
            }
            tx_parse
                .send(ParseMsg::Au(
                    index as u64,
                    Box::new(au),
                    changed.contains(&index),
                ))
                .unwrap();
        }
        drop(tx_parse);

        let (tx_decode, rx_decode) = unbounded();
        let concealed_frames = Arc::new(AtomicU64::new(0));
        run_decoder_thread(
            rx_parse,
            tx_decode,
            Level::Error,
            PresentationSelection::Max.to_required_presentations(),
            false,
            Concealment::new(Arc::clone(&concealed_frames)),
        );

        (
            rx_decode.iter().collect(),
            concealed_frames.load(Ordering::Relaxed),
        )
    }

    /// The decoder rejects the third access unit and cannot decode the fourth, which
    /// carries no major sync.
    #[test]
    fn access_units_the_decoder_rejects_are_written_as_silence() {
        let (messages, concealed) = decode_rejecting(&[2], &[]);

        let written = messages
            .iter()
            .filter(|msg| matches!(msg, DecodeMsg::Decoded(_)))
            .count() as u64;
        assert_eq!(written, ACCESS_UNITS, "every access unit is written");
        assert_eq!(concealed, 2);
    }

    /// The access unit that changes the stream is the one the decoder rejects, so the
    /// change has to reach the writer with the next one decoded, the fifth.
    #[test]
    fn a_stream_change_survives_its_access_unit_failing_to_decode() {
        let (messages, _) = decode_rejecting(&[2], &[2]);

        let changes: Vec<usize> = messages
            .iter()
            .enumerate()
            .filter_map(|(index, msg)| match msg {
                DecodeMsg::Decoded(decoded) => decoded
                    .iter()
                    .flatten()
                    .any(|slot| slot.substream_info_changed)
                    .then_some(index),
                _ => None,
            })
            .collect();
        assert_eq!(changes, [4]);
    }

    /// The fifth access unit fails while the decoder is still looking for a major sync
    /// after the third. The sixth carries none, so it cannot be decoded either.
    #[test]
    fn a_failed_major_sync_while_resyncing_leaves_nothing_to_decode_from() {
        let (_, concealed) = decode_rejecting(&[2, 4], &[]);

        assert_eq!(concealed, 4);
    }

    /// The access units of the stereo fixture, with the one ahead of its second major sync
    /// left out: that major sync is dated 40 samples past the end of the one before it.
    fn stereo_with_a_gap() -> Vec<u8> {
        let stereo = include_bytes!("../../../truehd/tests/assets/fba_2ch.mlp");
        let (mut kept, mut at) = (Vec::new(), 0);

        for index in 0.. {
            let Some(head) = stereo.get(at..at + 2) else {
                break;
            };
            let length = (u16::from_be_bytes([head[0], head[1]]) & 0x0FFF) as usize * 2;
            if index != 127 {
                kept.extend_from_slice(&stereo[at..at + length]);
            }
            at += length;
        }

        kept
    }

    fn gaps(messages: &[DecodeMsg]) -> Vec<(usize, usize)> {
        messages
            .iter()
            .enumerate()
            .filter_map(|(index, msg)| match msg {
                DecodeMsg::Decoded(decoded) => decoded
                    .iter()
                    .flatten()
                    .map(|slot| slot.gap_before)
                    .find(|&gap| gap > 0)
                    .map(|gap| (index, gap)),
                _ => None,
            })
            .collect()
    }

    /// The decoder starts over at an access unit it decodes after a failure, and dates
    /// nothing against what it decoded before: the frames written as silence in the
    /// meantime already hold that time.
    #[test]
    fn no_gap_is_reported_after_frames_written_as_silence() {
        let stream = stereo_with_a_gap();

        let (messages, concealed) = decode_stream_rejecting(&stream, &[], &[]);
        assert_eq!(concealed, 0);
        assert_eq!(gaps(&messages), [(127, 40)]);

        // The access unit before the major sync fails, as does what lies between it
        // and the major sync, which carries none.
        let (messages, concealed) = decode_stream_rejecting(&stream, &[124], &[]);
        assert_eq!(concealed, 3);
        assert_eq!(gaps(&messages), []);
        assert_eq!(messages.len(), 151, "every access unit is written");
    }

    fn decoded(channels: usize, gap: usize, duplicate: bool) -> DecodedAccessUnit {
        DecodedAccessUnit {
            sampling_frequency: 48000,
            sample_length: 40,
            channel_count: channels,
            pcm_data: vec![[1; 16]; 40],
            channel_labels: Vec::new(),
            oamd: Vec::new(),
            is_duplicate: duplicate,
            gap_before: gap,
            substream_info_changed: false,
        }
    }

    /// What the writer makes of access units sent as they are, in one file for a layout.
    fn write(units: Vec<DecodedAccessUnit>, fill_gaps: bool) -> (TempDir, DecodeSummary) {
        let dir = tempfile::tempdir().unwrap();
        let mut outputs = PresentationOutputs {
            handlers: core::array::from_fn(|_| None),
            base_path: Some(dir.path().join("out")),
            requested_format: AudioFormat::Pcm,
            single_output: true,
            bed_conform: false,
            metadata_only: false,
            fill_gaps,
            filled_samples: 0,
            warp_mode: None,
            frame_rate: None,
            probe_range: 0,
            declared_bed: None,
            start_time: std::time::Instant::now(),
        };
        let (tx, rx) = unbounded();
        for unit in units {
            let mut slots: [Option<DecodedAccessUnit>; MAX_PRESENTATIONS] =
                core::array::from_fn(|_| None);
            slots[0] = Some(unit);
            tx.send(DecodeMsg::Decoded(Box::new(slots))).unwrap();
        }
        drop(tx);

        run_writer_main(rx, &mut outputs, None, None).unwrap();

        (dir, outputs.summary())
    }

    /// A gap met where the layout changes is the first thing of the segment that
    /// follows, which is named after the access unit and not after the silence.
    #[test]
    fn the_silence_opens_the_segment_a_layout_change_starts() {
        let units = || vec![decoded(2, 0, false), decoded(6, 40, false)];

        let (dir, summary) = write(units(), true);
        let segments = &summary.presentations[0].segments;
        assert_eq!(summary.filled_samples, 40);
        assert_eq!(summary.decoded_frames, 2);
        assert_eq!(segments.len(), 2);
        assert_eq!(segments[1].start_frame, 1);
        assert!((segments[1].start_time - 40.0 / 48000.0).abs() < 1e-12);
        assert_eq!((segments[1].frames, segments[1].samples), (1, 80));
        assert_eq!(summary.total_samples, 120);

        // 40 samples of six channels of silence, and then the access unit.
        let pcm = std::fs::read(dir.path().join("out_1.pcm")).unwrap();
        let silence = 40 * 6 * 3;
        assert_eq!(pcm.len(), 2 * silence);
        assert!(pcm[..silence].iter().all(|&byte| byte == 0));
        assert!(pcm[silence..].chunks(3).all(|sample| sample == [1, 0, 0]));

        // Without the option it is the access unit alone.
        let (_dir, plain) = write(units(), false);
        let segments = &plain.presentations[0].segments;
        assert_eq!(plain.filled_samples, 0);
        assert_eq!((segments[1].frames, segments[1].samples), (1, 40));
        assert!((segments[1].start_time - 40.0 / 48000.0).abs() < 1e-12);
    }

    #[test]
    fn nothing_is_filled_ahead_of_an_access_unit_that_restates_the_one_before() {
        let (_dir, summary) = write(vec![decoded(2, 0, false), decoded(2, 40, true)], true);

        assert_eq!(summary.filled_samples, 0);
        assert_eq!(summary.total_samples, 40);
    }
}

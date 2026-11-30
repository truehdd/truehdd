use anyhow::Result;
use indicatif::{MultiProgress, ProgressBar, ProgressStyle};
use log::Level;

use super::command::{Cli, InfoArgs};
use crate::exit::ExitError;
use crate::input::InputReader;
use crate::out::outln;
use crate::timestamp::time_str;
use truehd::process::{
    PresentationMap, PresentationType,
    extract::{Extractor, Frame},
    parse::Parser,
};
use truehd::structs::access_unit::AccessUnit;
use truehd::structs::channel::{ChannelGroup, ChannelLabel, FbaChannelMeaning};
use truehd::structs::sync::{FormatInfo, MAJOR_SYNC_FBA, MAJOR_SYNC_FBB};
use truehd::utils::errors::ExtractError;

/// How far a quick run reads: ten seconds, an access unit being 1/1200 s at every rate.
const QUICK_ACCESS_UNITS: usize = 12_000;

pub fn cmd_info(args: &InfoArgs, cli: &Cli, multi: Option<&MultiProgress>) -> Result<()> {
    log::info!("Analyzing TrueHD stream: {}", args.input.display());

    let limit = args.quick.then_some(QUICK_ACCESS_UNITS);
    let report = analyze_stream(&args.input, cli, multi, limit, !args.json).map_err(|source| {
        if source.is::<ExitError>() {
            source
        } else {
            ExitError {
                code: crate::exit::INPUT,
                source,
            }
            .into()
        }
    })?;

    if args.json {
        outln!("{}", report.to_json(&args.input));
    } else if report.segments.is_empty() {
        outln!("No TrueHD major sync found in the file.");
        outln!("This doesn't appear to be a valid TrueHD stream.");
    } else {
        report.print_summary();
    }

    Ok(())
}

/// What the analysis found, before any of it is laid out.
#[derive(Default)]
struct Report {
    timestamp: Option<truehd::structs::timestamp::Timestamp>,
    /// The stream as its major syncs describe it. A new entry starts wherever `decode`
    /// would start a new output segment.
    segments: Vec<Segment>,
    trimmed_samples: Option<u32>,
    frames: usize,
    rejected_frames: usize,
    bytes: usize,
    /// Whether the input was read to its end, which a quick run may not do.
    complete: bool,
}

struct Segment {
    start_frame: usize,
    frames: usize,
    samples_per_au: usize,
    stream: StreamInfo,
    presentations: Vec<PresentationInfo>,
}

impl Segment {
    fn describe(start_frame: usize, access_unit: &AccessUnit) -> Result<Option<Self>> {
        let Some(major_sync) = &access_unit.major_sync_info else {
            return Ok(None);
        };

        Ok(Some(Self {
            start_frame,
            frames: 0,
            samples_per_au: major_sync.format_info.samples_per_au()?,
            stream: StreamInfo::from_major_sync(major_sync)?,
            presentations: PresentationBuilder::new(major_sync, access_unit)
                .build_all_presentations(),
        }))
    }

    /// What `decode` splits its output on: the layout fields of the major sync, the
    /// sampling rate and each presentation's channel count.
    fn layout(&self) -> impl PartialEq + '_ {
        (
            &self.stream.format_sync,
            self.stream.sampling_frequency,
            self.stream.substreams,
            self.stream.substream_info,
            self.stream.extended_substream_info,
            self.presentations
                .iter()
                .map(|p| p.channels)
                .collect::<Vec<_>>(),
        )
    }

    fn seconds(&self) -> f64 {
        (self.frames * self.samples_per_au) as f64 / self.stream.sampling_frequency as f64
    }

    fn print(&self) {
        display_stream_info(&self.stream);

        outln!("Presentation Information");
        for presentation in &self.presentations {
            display_presentation_info(presentation);
        }
        outln!();
    }
}

impl Report {
    fn seconds(&self) -> f64 {
        self.segments.iter().fold(0.0, |sum, s| sum + s.seconds())
    }

    fn print_summary(&self) {
        if self.complete {
            outln!("Analysis Summary");
        } else {
            outln!("Analysis Summary (quick: the start of the stream only)");
        }
        outln!("  Frames processed          {}", self.frames);
        if self.rejected_frames != 0 {
            outln!("  Frames rejected           {}", self.rejected_frames);
        }
        if self.segments.len() > 1 {
            outln!("  Stream changes            {}", self.segments.len() - 1);
        }

        let seconds = self.seconds();
        if self.complete {
            let size_mb = self.bytes as f64 / 1_000_000.0;
            outln!(
                "  Size                      {size_mb:.2} MB ({} bytes)",
                self.bytes
            );
            outln!("  Duration                  {}", time_str(seconds));
            if seconds > 0.0 {
                let kbps = (self.bytes as f64 * 8.0) / (seconds * 1000.0);
                outln!("  Average data rate         {kbps:.1} kbps");
            }
        } else {
            outln!(
                "  Duration                  not measured ({} read)",
                time_str(seconds)
            );
        }

        outln!();
    }

    /// Result for callers that drive the CLI as a subprocess.
    fn to_json(&self, input: &std::path::Path) -> String {
        let mut start = 0.0;
        let segments: Vec<_> = self
            .segments
            .iter()
            .map(|segment| {
                let start_time = start;
                start += segment.seconds();
                serde_json::json!({
                    "startFrame": segment.start_frame,
                    "startTime": start_time,
                    "frames": segment.frames,
                    "samples": segment.frames * segment.samples_per_au,
                    "formatSync": segment.stream.format_name,
                    "sampleRate": segment.stream.sampling_frequency,
                    "variableRate": segment.stream.variable_rate,
                    "peakDataRate": segment.stream.peak_data_rate,
                    "substreams": segment.stream.substreams,
                    "atmos": segment.stream.is_atmos,
                    "presentations": segment.presentations.iter().map(PresentationInfo::to_json).collect::<Vec<_>>(),
                })
            })
            .collect();

        serde_json::json!({
            "version": env!("CARGO_PKG_VERSION"),
            "input": input.to_string_lossy(),
            "complete": self.complete,
            "frames": self.frames,
            "rejectedFrames": self.rejected_frames,
            "bytes": self.bytes,
            "duration": self.complete.then(|| self.seconds()),
            "timestamp": self.timestamp.as_ref().map(ToString::to_string),
            "trimmedSamples": self.trimmed_samples,
            "segments": segments,
        })
        .to_string()
    }
}

/// Reads the stream, or its first `limit` access units, printing what it finds as it
/// finds it when `print` is set.
fn analyze_stream(
    input_path: &std::path::Path,
    cli: &Cli,
    multi: Option<&MultiProgress>,
    limit: Option<usize>,
    print: bool,
) -> Result<Report> {
    let mut input_reader = InputReader::new(input_path)?;
    let mut extractor = Extractor::default();
    let mut parser = Parser::default();

    // Configure fail level based on strict mode
    let fail_level = if cli.strict {
        Level::Warn
    } else {
        Level::Error
    };
    parser.set_fail_level(fail_level);

    let mut context = AnalysisContext {
        report: Report {
            complete: true,
            ..Default::default()
        },
        trim_known: false,
        major_sync: None,
        pb: None,
        print,
    };

    // Create progress bar for frame counting if enabled
    if let Some(multi) = multi {
        let pb = multi.add(ProgressBar::new_spinner());
        pb.set_style(ProgressStyle::with_template("{spinner:.green} {msg}")?);
        pb.enable_steady_tick(std::time::Duration::from_millis(100));
        pb.set_message("Analyzing frames...");
        context.pb = Some(pb);
    }

    input_reader.process_chunks(64 * 1024, |chunk| {
        context.report.bytes += chunk.len();
        extractor.push_bytes(chunk);

        for frame_result in extractor.by_ref() {
            let frame = match frame_result {
                Ok(frame) => frame,
                Err(ExtractError::InsufficientData) => continue,
                Err(_) => {
                    context.report.rejected_frames += 1;
                    continue;
                }
            };

            context
                .process_frame(&frame, &mut parser, cli)
                .map_err(|source| ExitError {
                    code: crate::exit::PARSE,
                    source,
                })?;

            if limit.is_some_and(|limit| context.report.frames >= limit) {
                context.report.complete = false;
                return Ok(false);
            }
        }

        Ok(true)
    })?;

    Ok(context.finish())
}

struct AnalysisContext {
    report: Report,
    trim_known: bool,
    major_sync: Option<Vec<u8>>,
    pb: Option<ProgressBar>,
    print: bool,
}

impl AnalysisContext {
    /// Prints through the spinner, which owns the terminal while it is drawn.
    fn show(&self, lines: impl FnOnce()) {
        if !self.print {
            return;
        }

        match &self.pb {
            Some(pb) => pb.suspend(lines),
            None => lines(),
        }
    }

    fn process_frame(&mut self, frame: &Frame, parser: &mut Parser, cli: &Cli) -> Result<()> {
        let index = self.report.frames;
        let changed = frame.is_major_sync() && self.major_sync_changed(frame);

        // Every access unit is parsed until the stream is described and its trim is
        // known. After that only a major sync that differs from the one before it is,
        // on its own, to see whether the stream turns into another there.
        let access_unit = if self.report.segments.is_empty() || !self.trim_known {
            match parser.parse(frame) {
                Ok(access_unit) => Some(access_unit),
                Err(e) if cli.strict => return Err(e),
                Err(e) => {
                    log::warn!("Parse error at frame {index}: {e}");
                    None
                }
            }
        } else if changed {
            let mut parser = Parser::default();
            parser.set_check_fifo(false);
            parser.parse(frame).ok()
        } else {
            None
        };

        if let Some(access_unit) = &access_unit {
            if self.report.timestamp.is_none() {
                self.report.timestamp = frame.timestamp.clone();
            }

            if let Some(segment) = Segment::describe(index, access_unit)? {
                self.note_segment(segment);
            }

            if !self.trim_known
                && access_unit.major_sync_info.is_some()
                && let Some(timing) = parser.hires_output_timing()
            {
                self.report.trimmed_samples = Some(timing as u32);
                self.trim_known = true;

                self.show(|| {
                    if timing != 0 {
                        outln!(
                            "Trim detection              {timing} samples are trimmed from the beginning of the stream"
                        );
                    } else {
                        outln!("Trim detection              No trimmed samples detected");
                    }
                    outln!();
                });
            }
        }

        self.report.frames += 1;
        if let Some(segment) = self.report.segments.last_mut() {
            segment.frames += 1;
        }

        if self.report.frames.is_multiple_of(100)
            && let Some(ref pb) = self.pb
        {
            pb.set_message(format!("Analyzing frames...       {}", self.report.frames));
            pb.tick();
        }

        Ok(())
    }

    /// Whether this major sync lays the stream out differently from the last one seen:
    /// its 18 bytes up to `substream_info`, short of the levels and gains after them,
    /// which may change at any major sync. A channel count that changes under the same
    /// 18 bytes is not looked for.
    fn major_sync_changed(&mut self, frame: &Frame) -> bool {
        let Some(bytes) = frame.as_ref().get(4..22) else {
            return false;
        };
        let changed = self.major_sync.as_deref() != Some(bytes);
        if changed {
            self.major_sync = Some(bytes.to_vec());
        }
        changed
    }

    /// Takes a major sync's description as a new segment when it is the first, or lays
    /// the stream out differently from the segment before it.
    fn note_segment(&mut self, segment: Segment) {
        match self.report.segments.last() {
            None => self.show(|| {
                outln!();
                outln!("TrueHD Stream Information");
                outln!("=========================");
                outln!();

                if let Some(ts) = &self.report.timestamp {
                    outln!("SMPTE Timestamp             {ts}");
                    outln!();
                }

                segment.print();
            }),
            Some(last) if last.layout() != segment.layout() => {
                let seconds = self.report.seconds();
                self.show(|| {
                    outln!(
                        "Stream change at access unit {} ({})",
                        segment.start_frame,
                        time_str(seconds)
                    );
                    outln!();

                    segment.print();
                });
            }
            Some(_) => return,
        }

        self.report.segments.push(segment);
    }

    fn finish(self) -> Report {
        if let Some(ref pb) = self.pb {
            pb.finish_and_clear();
        }

        // A stream carrying no high-resolution timing field is legal, and says nothing
        // either way about trimming. Distinguish that from a signalled zero.
        if self.print && !self.report.segments.is_empty() && !self.trim_known {
            if self.report.complete {
                outln!("Trim detection              Not signalled by this stream");
            } else {
                outln!("Trim detection              Not signalled in the part read");
            }
            outln!();
        }

        self.report
    }
}

struct StreamInfo {
    format_name: &'static str,
    format_sync: String,
    sampling_frequency: u32,
    variable_rate: bool,
    peak_data_rate: u32,
    substreams: usize,
    substream_info: u8,
    extended_substream_info: u8,
    is_atmos: bool,
}

impl StreamInfo {
    fn from_major_sync(major_sync: &truehd::structs::sync::MajorSyncInfo) -> Result<Self> {
        let format_name = match major_sync.format_sync {
            MAJOR_SYNC_FBA => "FBA",
            MAJOR_SYNC_FBB => "FBB",
            _ => "unknown",
        };

        Ok(Self {
            format_name,
            format_sync: format!("{format_name} ({:08X})", major_sync.format_sync),
            sampling_frequency: major_sync.format_info.sampling_frequency_1()?,
            variable_rate: major_sync.variable_rate,
            peak_data_rate: (major_sync.peak_data_rate as u32
                * major_sync.format_info.sampling_frequency_1()?)
                / 16000,
            substreams: major_sync.substreams,
            substream_info: major_sync.substream_info,
            extended_substream_info: major_sync.extended_substream_info,
            // Bit 7 of substream_info selects the object presentation in FBA; in FBB the
            // upper nibble carries nothing.
            is_atmos: major_sync.format_sync != MAJOR_SYNC_FBB
                && major_sync.substream_info >> 7 != 0,
        })
    }
}

fn display_stream_info(info: &StreamInfo) {
    outln!("Stream Information");
    outln!("  Format Sync               {}", info.format_sync);
    outln!("  Sampling rate             {} Hz", info.sampling_frequency);
    outln!("  Variable rate             {}", info.variable_rate);
    outln!("  Peak data rate            {} kbps", info.peak_data_rate);
    outln!("  Number of substreams      {}", info.substreams);
    outln!("  Dolby Atmos               {}", info.is_atmos);
    outln!();
}

#[derive(Default, Clone)]
struct PresentationInfo {
    index: usize,
    // Absent when the substream opens without a restart header to state it.
    channels: Option<u8>,
    presentation_type: Option<PresentationType>,
    channel_format: Option<String>,
    surround_ex: Option<String>,
    assignments: Vec<ChannelLabel>,
    control: Option<bool>,
    // Absent for a syntax whose channel_meaning carries no per-presentation levels.
    dialogue_level: Option<i8>,
    mix_level: Option<u8>,
    // 16ch
    chan_distribution: Option<bool>,
}

// Bit 0 is L/R and bit 3 is Ls/Rs in both the 6ch and 8ch decoder channel assignment.
const ASSIGNMENT_LR: u8 = 1;
const ASSIGNMENT_LS_RS: u8 = 1 << 3;
// The 8ch surrounds besides Ls/Rs: Lb/Rb (bit 6), Cb (bit 7) and Lsd/Rsd (bit 9).
const EIGHTCH_ASSIGNMENT_OTHER_SURROUNDS: u16 = 1 << 6 | 1 << 7 | 1 << 9;

impl PresentationInfo {
    fn read_sixch_modifier(&mut self, format_info: &FormatInfo) {
        let assignment = format_info.sixch_decoder_channel_assignment;
        self.read_multichannel_modifier(
            format_info.sixch_decoder_channel_modifier,
            assignment == ASSIGNMENT_LR,
            assignment & ASSIGNMENT_LS_RS != 0,
        );
    }

    fn read_eightch_modifier(&mut self, format_info: &FormatInfo) {
        let assignment = format_info.eightch_decoder_channel_assignment;
        self.read_multichannel_modifier(
            format_info.eightch_decoder_channel_modifier,
            assignment == ASSIGNMENT_LR as u16,
            assignment & ASSIGNMENT_LS_RS as u16 != 0
                && assignment & EIGHTCH_ASSIGNMENT_OTHER_SURROUNDS == 0,
        );
    }

    /// A 6ch or 8ch decoder channel modifier is the channel format of a two-channel
    /// presentation, the Surround EX flag of one whose surrounds are Ls/Rs, and otherwise
    /// carries nothing.
    fn read_multichannel_modifier(&mut self, modifier: u8, two_channel: bool, surround_ex: bool) {
        if two_channel {
            self.channel_format = Some(
                ChannelGroup::from_multichannel_modifier(modifier)
                    .map_or_else(|| "Reserved".to_string(), |format| format.to_string()),
            );
        } else if surround_ex {
            self.surround_ex = Some(
                match modifier {
                    0 => "Not indicated",
                    1 => "Not encoded",
                    2 => "Encoded",
                    _ => "Reserved",
                }
                .to_string(),
            );
        }
    }
}

impl PresentationInfo {
    fn to_json(&self) -> serde_json::Value {
        let (kind, of) = match self.presentation_type {
            Some(PresentationType::CopyOf(of)) => (Some("copy"), Some(of)),
            Some(PresentationType::DownmixOf(of)) => (Some("downmix"), Some(of)),
            Some(PresentationType::Independent) => (Some("independent"), None),
            Some(PresentationType::Invalid) => (Some("invalid"), None),
            None => (None, None),
        };
        let labels: Vec<_> = self.assignments.iter().map(|c| format!("{c:?}")).collect();

        let mut json = serde_json::json!({
            "index": self.index,
            "channels": self.channels,
            "type": kind,
            "of": of,
            "channelFormat": self.channel_format,
            "surroundEx": self.surround_ex,
            "drcDefault": self.control,
            "dialogueLevel": self.dialogue_level,
            "mixLevel": self.mix_level,
            "channelDistribution": self.chan_distribution,
        });
        // The object presentation's labels are those of its bed, not of all it carries.
        let key = if self.index == 3 {
            "bedConfiguration"
        } else {
            "channelAssignment"
        };
        json[key] = labels.into();
        json
    }
}

fn display_presentation_info(info: &PresentationInfo) {
    outln!("  Presentation {}", info.index);

    display_basic_info(info);
    display_format_info(info);
    display_channel_info(info);
    display_audio_control_info(info);
}

fn display_basic_info(info: &PresentationInfo) {
    let entity_type = if info.index == 3 {
        "elements"
    } else {
        "channels"
    };
    if let Some(channels) = info.channels {
        outln!("    Number of {entity_type:10}    {channels}");
    }

    if let Some(presentation_type) = &info.presentation_type {
        outln!("    Presentation type       {presentation_type}");
    }
}

fn display_format_info(info: &PresentationInfo) {
    if let Some(format) = &info.channel_format {
        outln!("    Channel format          {format}");
    }

    if let Some(ex) = &info.surround_ex {
        outln!("    Dolby Surround EX       {ex}");
    }
}

fn display_channel_info(info: &PresentationInfo) {
    if !info.assignments.is_empty() {
        let label = if info.index == 3 {
            "Bed configuration "
        } else {
            "Channel assignment"
        };
        let assignments = info
            .assignments
            .iter()
            .map(|c| format!("{c:?}"))
            .collect::<Vec<_>>()
            .join(", ");
        outln!("    {label:20}    {assignments}");
    }
}

fn display_audio_control_info(info: &PresentationInfo) {
    if let Some(control) = info.control {
        outln!("    DRC on by default       {control}");
    }

    if let Some(dialogue_level) = info.dialogue_level {
        outln!("    Dialogue Level          {dialogue_level:>3} dBFS");
    }

    if let Some(mix_level) = info.mix_level {
        outln!("    Mix Level               {mix_level:>3} dB");
    }

    if let Some(chan_distribution) = &info.chan_distribution {
        outln!("    Channel distribution    {chan_distribution}");
    }
}

struct PresentationBuilder<'a> {
    major_sync: &'a truehd::structs::sync::MajorSyncInfo,
    access_unit: &'a AccessUnit,
    presentation_map: PresentationMap,
}

impl<'a> PresentationBuilder<'a> {
    fn new(
        major_sync: &'a truehd::structs::sync::MajorSyncInfo,
        access_unit: &'a AccessUnit,
    ) -> Self {
        let presentation_map = PresentationMap::for_format_sync(
            major_sync.format_sync,
            major_sync.substream_info,
            major_sync.extended_substream_info,
        );

        Self {
            major_sync,
            access_unit,
            presentation_map,
        }
    }

    fn build_all_presentations(&self) -> Vec<PresentationInfo> {
        if self.major_sync.format_sync == MAJOR_SYNC_FBB {
            return self.build_fbb_presentations();
        }

        (0..self.major_sync.substreams.max(3))
            .map(|index| {
                // The channels are those of the substream the presentation ends at,
                // which a copy shares with the presentation it copies. The rest is the
                // presentation's own, as its decoder reads it.
                let presentation = match self.presentation_map.top_substream(index) {
                    Some(substream) => self.build_presentation(index, substream),
                    None => PresentationInfo::default(),
                };

                self.finalize_presentation(presentation, index)
            })
            .collect()
    }

    /// FBB declares one presentation, or two when substream 1 is also to be decoded.
    ///
    /// None of the FBA per-presentation metadata (channel modifiers, dialogue norm, mix
    /// level, Surround EX) exists in this syntax, so a presentation is just its channel
    /// count and where it sits in the map.
    fn build_fbb_presentations(&self) -> Vec<PresentationInfo> {
        let declared = if self.major_sync.substream_info & 8 != 0 {
            2
        } else {
            1
        };

        (0..declared.min(self.major_sync.substreams))
            .map(|index| {
                let presentation = PresentationInfo {
                    channels: self.channels_of_substream(index),
                    // FBB carries no per-presentation channel assignment, so the order
                    // comes from the stream's arrangement, the same way the decoder
                    // takes it. Absent when the arrangement does not cover the
                    // presentation, so nothing is claimed about it.
                    assignments: self
                        .access_unit
                        .get_channel_labels(index)
                        .unwrap_or_default(),
                    ..Default::default()
                };

                self.finalize_presentation(presentation, index)
            })
            .collect()
    }

    fn channels_of_substream(&self, index: usize) -> Option<u8> {
        let restart_header = self
            .access_unit
            .substream_segment
            .get(index)?
            .block
            .first()?
            .restart_header
            .as_ref()?;
        Some(restart_header.max_matrix_chan + 1)
    }

    fn build_presentation(&self, index: usize, substream: usize) -> PresentationInfo {
        let mut presentation = PresentationInfo {
            channels: self.channels_of_substream(substream),
            ..Default::default()
        };

        match index {
            0 => self.configure_twoch_presentation(&mut presentation),
            1 => self.configure_sixch_presentation(&mut presentation),
            2 => self.configure_eightch_presentation(&mut presentation),
            3 => self.configure_sixteench_presentation(&mut presentation),
            _ => unreachable!(),
        }

        presentation
    }

    /// The per-presentation metadata below is the FBA `channel_meaning`, which an FBB
    /// stream does not carry; those presentations are built by
    /// [`build_fbb_presentations`](Self::build_fbb_presentations) instead.
    fn fba_channel_meaning(&self) -> &FbaChannelMeaning {
        self.major_sync
            .channel_meaning
            .fba()
            .expect("an FBA major sync carries the FBA channel_meaning")
    }

    fn configure_twoch_presentation(&self, presentation: &mut PresentationInfo) {
        let format_info = &self.major_sync.format_info;
        let channel_meaning = self.fba_channel_meaning();

        presentation.channel_format = Some(
            ChannelGroup::from_modifier(format_info.twoch_decoder_channel_modifier)
                .unwrap()
                .to_string(),
        );
        presentation.control = Some(channel_meaning.twoch_control_enabled);
        presentation.dialogue_level = Some(-(channel_meaning.twoch_dialogue_norm as i8));
        presentation.mix_level = Some(channel_meaning.twoch_mix_level + 70);
    }

    fn configure_sixch_presentation(&self, presentation: &mut PresentationInfo) {
        let format_info = &self.major_sync.format_info;
        let channel_meaning = self.fba_channel_meaning();

        presentation.read_sixch_modifier(format_info);

        presentation.assignments =
            ChannelLabel::from_sixch_channel(format_info.sixch_decoder_channel_assignment).unwrap();
        presentation.control = Some(channel_meaning.sixch_control_enabled);
        presentation.dialogue_level = Some(-(channel_meaning.sixch_dialogue_norm as i8));
        presentation.mix_level = Some(channel_meaning.sixch_mix_level + 70);
    }

    fn configure_eightch_presentation(&self, presentation: &mut PresentationInfo) {
        let format_info = &self.major_sync.format_info;
        let channel_meaning = self.fba_channel_meaning();

        presentation.read_eightch_modifier(format_info);

        presentation.assignments = ChannelLabel::from_eightch_channel(
            format_info.eightch_decoder_channel_assignment,
            self.major_sync.flags,
        )
        .unwrap();
        presentation.control = Some(channel_meaning.eightch_control_enabled);
        presentation.dialogue_level = Some(-(channel_meaning.eightch_dialogue_norm as i8));
        presentation.mix_level = Some(channel_meaning.eightch_mix_level + 70);
    }

    fn configure_sixteench_presentation(&self, presentation: &mut PresentationInfo) {
        // The object presentation reports levels even when the block that carries them is
        // absent, in which case they are the neutral pair.
        presentation.dialogue_level = Some(0);
        presentation.mix_level = Some(70);

        let Some(extra) = self.major_sync.channel_meaning.extra_channel_meaning() else {
            return;
        };

        presentation.dialogue_level = Some(-(extra.sixteench_dialogue_norm as i8));
        presentation.mix_level = Some(extra.sixteench_mix_level + 70);

        if extra.dyn_object_only && extra.lfe_present {
            presentation.assignments = vec![ChannelLabel::LFE];
        } else {
            let desc = extra.sixteench_content_description;

            if desc & 1 != 0 {
                presentation.chan_distribution = Some(extra.chan_distribute);
                if !extra.lfe_only {
                    presentation.assignments =
                        ChannelLabel::from_sixteenth_channel(extra.sixteench_channel_assignment)
                            .unwrap();
                }
            }
        }
    }

    fn finalize_presentation(
        &self,
        mut presentation: PresentationInfo,
        index: usize,
    ) -> PresentationInfo {
        presentation.index = index;
        presentation.presentation_type =
            Some(self.presentation_map.presentation_type_by_index(index));
        presentation
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser as _;
    use truehd::structs::block::Block;
    use truehd::structs::restart_header::RestartHeader;

    fn analyze(data: &[u8], limit: Option<usize>) -> Report {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("stream.mlp");
        std::fs::write(&path, data).unwrap();
        let cli = Cli::parse_from([
            "truehdd".into(),
            "info".into(),
            path.clone().into_os_string(),
        ]);

        analyze_stream(&path, &cli, None, limit, false).unwrap()
    }

    #[test]
    fn a_quick_run_stops_at_its_limit_and_says_it_did_not_finish() {
        let report = analyze(
            include_bytes!("../../truehd/tests/assets/fba_2ch.mlp"),
            Some(10),
        );

        assert_eq!((report.frames, report.complete), (10, false));
    }

    #[test]
    fn a_stream_that_turns_into_another_is_described_as_two_segments() {
        let mut data = include_bytes!("../../truehd/tests/assets/fba_2ch.mlp").to_vec();
        data.extend_from_slice(include_bytes!(
            "../../truehd/tests/assets/fba_atmos_obj.mlp"
        ));

        let report = analyze(&data, None);

        let starts: Vec<_> = report
            .segments
            .iter()
            .map(|s| (s.start_frame, s.stream.is_atmos))
            .collect();
        assert_eq!(starts, [(0, false), (152, true)]);
    }

    #[test]
    fn a_substream_without_a_restart_header_has_no_channel_count() {
        let major_sync = truehd::structs::sync::MajorSyncInfo {
            format_sync: MAJOR_SYNC_FBA,
            substreams: 1,
            ..Default::default()
        };
        let access_unit = AccessUnit::default();

        let presentations =
            PresentationBuilder::new(&major_sync, &access_unit).build_all_presentations();

        assert_eq!(presentations[0].channels, None);
    }

    /// With `substream_info` 0x1C the six-channel presentation takes both substreams
    /// and the eight-channel one is the two-channel presentation again.
    #[test]
    fn a_copy_has_the_channel_count_of_the_presentation_it_copies() {
        let major_sync = truehd::structs::sync::MajorSyncInfo {
            format_sync: MAJOR_SYNC_FBA,
            substreams: 2,
            substream_info: 0x1C,
            ..Default::default()
        };
        let mut access_unit = AccessUnit::default();
        for (substream, max_matrix_chan) in [(0, 1), (1, 5)] {
            access_unit.substream_segment[substream].block = vec![Block {
                restart_header: Some(RestartHeader {
                    max_matrix_chan,
                    ..Default::default()
                }),
                ..Default::default()
            }];
        }

        let presentations =
            PresentationBuilder::new(&major_sync, &access_unit).build_all_presentations();

        assert_eq!(presentations[2].channels, Some(2));
    }

    #[test]
    fn presentations_report_their_own_channel_modifier() {
        let format_info = FormatInfo {
            twoch_decoder_channel_modifier: 0,
            sixch_decoder_channel_modifier: 3,
            sixch_decoder_channel_assignment: 1,
            eightch_decoder_channel_modifier: 2,
            eightch_decoder_channel_assignment: 1,
            ..Default::default()
        };

        let mut sixch = PresentationInfo::default();
        sixch.read_sixch_modifier(&format_info);
        let mut eightch = PresentationInfo::default();
        eightch.read_eightch_modifier(&format_info);

        assert_eq!(sixch.channel_format.as_deref(), Some("Reserved"));
        assert_eq!(eightch.channel_format.as_deref(), Some("Lbin/Rbin"));
    }
}

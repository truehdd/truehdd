use anyhow::Result;
use indicatif::{MultiProgress, ProgressBar, ProgressStyle};
use log::Level;

use super::command::{Cli, InfoArgs};
use crate::code::{self, Coded};
use crate::exit::ExitError;
use crate::input::InputReader;
use crate::out::outln;
use crate::timestamp::time_str;
use truehd::process::{
    PresentationType,
    describe::{PresentationDescription, StreamDescription},
    extract::{Extractor, Frame},
    parse::Parser,
};
use truehd::structs::access_unit::AccessUnit;
use truehd::structs::sync::{MAJOR_SYNC_FBA, MAJOR_SYNC_FBB};
use truehd::utils::diagnostic::Rule;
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
    start_time: f64,
    frames: usize,
    stream: StreamDescription,
}

impl Segment {
    fn describe(start_frame: usize, access_unit: &AccessUnit) -> Result<Option<Self>> {
        Ok(
            StreamDescription::from_access_unit(access_unit)?.map(|stream| Self {
                start_frame,
                start_time: 0.0,
                frames: 0,
                stream,
            }),
        )
    }

    /// What `decode` splits its output on: the layout fields of the major sync, the
    /// sampling rate and each presentation's channel count.
    fn layout(&self) -> impl PartialEq + '_ {
        (
            self.stream.format_sync,
            self.stream.sampling_frequency,
            self.stream.substreams,
            self.stream.substream_info,
            self.stream.extended_substream_info,
            self.stream
                .presentations
                .iter()
                .map(|p| p.channels)
                .collect::<Vec<_>>(),
        )
    }

    fn samples(&self) -> usize {
        self.frames * self.stream.samples_per_access_unit
    }

    fn seconds(&self) -> f64 {
        self.samples() as f64 / self.stream.sampling_frequency as f64
    }

    fn print(&self) {
        display_stream_info(&self.stream);

        outln!("Presentation Information");
        for presentation in &self.stream.presentations {
            display_presentation_info(presentation);
        }
        outln!();
    }
}

impl Report {
    fn seconds(&self) -> f64 {
        self.segments
            .last()
            .map_or(0.0, |last| last.start_time + last.seconds())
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
        let segments: Vec<_> = self
            .segments
            .iter()
            .map(|segment| {
                serde_json::json!({
                    "startFrame": segment.start_frame,
                    "startTime": segment.start_time,
                    "frames": segment.frames,
                    "samples": segment.samples(),
                    "formatSync": format_name(segment.stream.format_sync),
                    "sampleRate": segment.stream.sampling_frequency,
                    "variableRate": segment.stream.variable_rate,
                    "peakDataRate": segment.stream.peak_data_rate,
                    "substreams": segment.stream.substreams,
                    "atmos": segment.stream.has_object_presentation,
                    "presentations": segment.stream.presentations.iter().map(presentation_json).collect::<Vec<_>>(),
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
                Err(e) if cli.strict => {
                    return Err(e.context(Coded {
                        code: code::PARSE_ERROR,
                        message: format!("Parse error at frame {index}"),
                    }));
                }
                Err(e) => {
                    log::warn!(
                        code = code::PARSE_ERROR, rule:% = e.rule_id();
                        "Parse error at frame {index}: {e}"
                    );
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
    fn note_segment(&mut self, mut segment: Segment) {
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
                segment.start_time = self.report.seconds();
                self.show(|| {
                    outln!(
                        "Stream change at access unit {} ({})",
                        segment.start_frame,
                        time_str(segment.start_time)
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

fn format_name(format_sync: u32) -> &'static str {
    match format_sync {
        MAJOR_SYNC_FBA => "FBA",
        MAJOR_SYNC_FBB => "FBB",
        _ => "unknown",
    }
}

fn display_stream_info(info: &StreamDescription) {
    outln!("Stream Information");
    outln!(
        "  Format Sync               {} ({:08X})",
        format_name(info.format_sync),
        info.format_sync
    );
    outln!("  Sampling rate             {} Hz", info.sampling_frequency);
    outln!("  Variable rate             {}", info.variable_rate);
    outln!("  Peak data rate            {} kbps", info.peak_data_rate);
    outln!("  Number of substreams      {}", info.substreams);
    outln!(
        "  Dolby Atmos               {}",
        info.has_object_presentation
    );
    outln!();
}

fn presentation_json(info: &PresentationDescription) -> serde_json::Value {
    let (kind, of) = match info.presentation_type {
        PresentationType::CopyOf(of) => ("copy", Some(of)),
        PresentationType::DownmixOf(of) => ("downmix", Some(of)),
        PresentationType::Independent => ("independent", None),
        PresentationType::Invalid => ("invalid", None),
    };
    let labels: Vec<_> = info.channel_assignment.iter().map(|c| c.as_str()).collect();

    let mut json = serde_json::json!({
        "index": info.index,
        "channels": info.channels,
        "type": kind,
        "of": of,
        "channelFormat": info.channel_format.map(|format| format.to_string()),
        "surroundEx": info.surround_ex.map(|ex| ex.to_string()),
        "drcDefault": info.drc_default,
        "dialogueLevel": info.dialogue_level,
        "mixLevel": info.mix_level,
        "channelDistribution": info.channel_distribution,
    });
    // The object presentation's labels are those of its bed, not of all it carries.
    let key = if info.index == 3 {
        "bedConfiguration"
    } else {
        "channelAssignment"
    };
    json[key] = labels.into();
    json
}

fn display_presentation_info(info: &PresentationDescription) {
    outln!("  Presentation {}", info.index);

    let entity_type = if info.index == 3 {
        "elements"
    } else {
        "channels"
    };
    if let Some(channels) = info.channels {
        outln!("    Number of {entity_type:10}    {channels}");
    }
    outln!("    Presentation type       {}", info.presentation_type);

    if let Some(format) = &info.channel_format {
        outln!("    Channel format          {format}");
    }
    if let Some(ex) = &info.surround_ex {
        outln!("    Dolby Surround EX       {ex}");
    }

    if !info.channel_assignment.is_empty() {
        let label = if info.index == 3 {
            "Bed configuration "
        } else {
            "Channel assignment"
        };
        let assignments = info
            .channel_assignment
            .iter()
            .map(|c| c.as_str())
            .collect::<Vec<_>>()
            .join(", ");
        outln!("    {label:20}    {assignments}");
    }

    if let Some(control) = info.drc_default {
        outln!("    DRC on by default       {control}");
    }
    if let Some(dialogue_level) = info.dialogue_level {
        outln!("    Dialogue Level          {dialogue_level:>3} dBFS");
    }
    if let Some(mix_level) = info.mix_level {
        outln!("    Mix Level               {mix_level:>3} dB");
    }
    if let Some(chan_distribution) = &info.channel_distribution {
        outln!("    Channel distribution    {chan_distribution}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser as _;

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
            .map(|s| (s.start_frame, s.stream.has_object_presentation))
            .collect();
        assert_eq!(starts, [(0, false), (152, true)]);
    }
}

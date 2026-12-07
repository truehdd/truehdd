//! `decode --fill-gaps`: the time a seamless branch leaves missing, written as silence.
//!
//! A remux that drops an access unit ahead of a major sync dates that major sync one
//! access unit past the end of the one before it. The fixtures here are no such remux,
//! so the gap is built by leaving an access unit out.

use serde_json::Value;
use std::path::PathBuf;
use std::process::{Command, Output};
use tempfile::TempDir;

const ASSETS: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/truehd/tests/assets/");

/// Bytes of an access unit of 40 samples at 48 kHz, a sample being three bytes.
const SAMPLE_BYTES: usize = 3;
const AU_SAMPLES: usize = 40;

fn fixture(name: &str) -> Vec<u8> {
    std::fs::read(format!("{ASSETS}{name}.mlp")).unwrap()
}

/// The access units of a stream that starts with one, by their length field.
fn access_units(data: &[u8]) -> Vec<&[u8]> {
    let mut units = Vec::new();
    let mut at = 0;
    while at + 4 <= data.len() {
        let length = (u16::from_be_bytes([data[at], data[at + 1]]) & 0x0FFF) as usize * 2;
        assert!(length >= 4 && at + length <= data.len(), "whole units");
        units.push(&data[at..at + length]);
        at += length;
    }
    units
}

/// The stream without the access units at `dropped`.
fn without(data: &[u8], dropped: &[usize]) -> Vec<u8> {
    access_units(data)
        .into_iter()
        .enumerate()
        .filter(|(index, _)| !dropped.contains(index))
        .flat_map(|(_, unit)| unit.iter().copied())
        .collect()
}

/// A decode: the files it wrote, what it said and what it exited with.
struct Run {
    dir: TempDir,
    output: Output,
    summary: Value,
}

impl Run {
    fn log(&self) -> String {
        String::from_utf8_lossy(&self.output.stderr).into_owned()
    }

    fn samples(&self) -> u64 {
        self.summary["samples"].as_u64().unwrap()
    }

    fn filled(&self) -> u64 {
        self.summary["filledSamples"].as_u64().unwrap()
    }

    fn presentation(&self, index: u64) -> &Value {
        self.summary["presentations"]
            .as_array()
            .unwrap()
            .iter()
            .find(|presentation| presentation["index"] == index)
            .unwrap()
    }

    /// The `n`th file of a presentation, as the summary lists them.
    fn file(&self, presentation: u64, n: usize) -> Vec<u8> {
        let name = self.presentation(presentation)["files"][n]
            .as_str()
            .unwrap();
        std::fs::read(self.dir.path().join(name)).unwrap()
    }

    fn file_named(&self, suffix: &str) -> String {
        let files = self.presentation(3)["files"].as_array().unwrap();
        let name = files
            .iter()
            .map(|file| file.as_str().unwrap())
            .find(|file| file.ends_with(suffix))
            .unwrap();
        std::fs::read_to_string(self.dir.path().join(name)).unwrap()
    }

    /// The `samplePos` of every event of the object metadata, in file order.
    fn event_positions(&self) -> Vec<u64> {
        self.file_named(".atmos.metadata")
            .lines()
            .filter_map(|line| line.trim().strip_prefix("samplePos: "))
            .map(|position| position.parse().unwrap())
            .collect()
    }
}

/// The file names of a list of paths, which are in a directory of their own for each run.
fn names(files: &Value) -> Vec<String> {
    files
        .as_array()
        .unwrap()
        .iter()
        .map(|file| {
            let path = PathBuf::from(file.as_str().unwrap());
            path.file_name().unwrap().to_string_lossy().into_owned()
        })
        .collect()
}

fn decode(stream: &[u8], options: &[&str]) -> Run {
    let dir = tempfile::tempdir().unwrap();
    let input: PathBuf = dir.path().join("input.thd");
    std::fs::write(&input, stream).unwrap();

    let output = Command::new(env!("CARGO_BIN_EXE_truehdd"))
        .args(["--log-format", "json", "--loglevel", "warn", "decode"])
        .arg(&input)
        .arg("--output-path")
        .arg(dir.path().join("out"))
        .args(["--json", "--format", "pcm"])
        .args(options)
        .output()
        .unwrap();
    let summary = serde_json::from_slice(&output.stdout).unwrap_or_else(|error| {
        panic!(
            "no summary ({error}): {}",
            String::from_utf8_lossy(&output.stderr)
        )
    });

    Run {
        dir,
        output,
        summary,
    }
}

/// The payload of the `data` chunk of a Core Audio file.
fn caf_samples(caf: &[u8]) -> &[u8] {
    let mut at = 8;
    while at + 12 <= caf.len() {
        let size = i64::from_be_bytes(caf[at + 4..at + 12].try_into().unwrap()) as usize;
        if &caf[at..at + 4] == b"data" {
            // An edit count of four bytes comes first.
            return &caf[at + 16..at + 12 + size];
        }
        at += 12 + size;
    }
    panic!("no data chunk");
}

/// `data` with `inserted` zero bytes put in at `at`.
fn with_silence(data: &[u8], at: usize, inserted: usize) -> Vec<u8> {
    let mut filled = data[..at].to_vec();
    filled.resize(at + inserted, 0);
    filled.extend_from_slice(&data[at..]);
    filled
}

/// A stereo FBA stream with a second major sync at access unit 128, and the same with
/// the access unit ahead of it left out.
fn stereo() -> (Vec<u8>, Vec<u8>) {
    let clean = fixture("fba_2ch");
    let gapped = without(&clean, &[127]);
    (clean, gapped)
}

#[test]
fn without_the_option_the_gap_is_left_as_it_is() {
    let (clean, gapped) = stereo();
    let clean = decode(&clean, &[]);
    let run = decode(&gapped, &[]);

    // The stream has 152 access units of 40 samples and the access unit left out is one.
    assert_eq!(clean.samples(), 152 * AU_SAMPLES as u64);
    assert_eq!(run.samples(), 151 * AU_SAMPLES as u64);
    assert_eq!(run.filled(), 0);
    assert!(run.output.status.success());
    assert!(
        !run.log().contains("concealment.gap_filled"),
        "{}",
        run.log()
    );

    // What there is of it is the stream's own samples, in a row.
    let au = AU_SAMPLES * 2 * SAMPLE_BYTES;
    let mut expected = clean.file(0, 0);
    expected.drain(127 * au..128 * au);
    assert!(run.file(0, 0) == expected);
}

#[test]
fn the_silence_takes_the_place_of_the_missing_access_unit() {
    let (clean, gapped) = stereo();
    let clean = decode(&clean, &[]);
    let run = decode(&gapped, &["--fill-gaps"]);

    assert!(run.output.status.success());
    assert_eq!(run.filled(), AU_SAMPLES as u64);
    assert_eq!(run.samples(), clean.samples());

    // Forty samples of two channels, where the access unit was left out and nowhere
    // else, with every other sample as the stream has it.
    let au = AU_SAMPLES * 2 * SAMPLE_BYTES;
    let pcm = run.file(0, 0);
    let mut expected = clean.file(0, 0);
    assert!(
        expected[127 * au..128 * au].iter().any(|&byte| byte != 0),
        "the access unit left out holds audio, or its silence proves nothing"
    );
    expected[127 * au..128 * au].fill(0);
    assert!(pcm == expected);

    // The decoded frames are those of the stream, and the silence is none of them.
    assert_eq!(run.summary["frames"], 151);
}

#[test]
fn the_metadata_after_a_gap_is_placed_after_the_silence() {
    // An Atmos stream with an event 384 access units in, 96 of them before the gap.
    let gapped = without(&fixture("fba_atmos_dimtrim"), &[96]);
    let options = ["--presentation", "3"];
    let plain = decode(&gapped, &options);
    let filled = decode(&gapped, &[&options[..], &["--fill-gaps"]].concat());

    // The access unit left out is 40 samples of the time, and the event is dated
    // where the stream puts it only when they are written.
    assert_eq!(plain.event_positions().last(), Some(&(384 * 40 - 40)));
    assert_eq!(filled.event_positions().last(), Some(&(384 * 40)));
    assert_eq!(
        plain.event_positions().len(),
        filled.event_positions().len()
    );
    assert_eq!(filled.samples(), plain.samples() + 40);
}

#[test]
fn metadata_only_moves_the_times_as_a_decode_does() {
    let gapped = without(&fixture("fba_atmos_dimtrim"), &[96]);
    let options = ["--presentation", "3", "--metadata-only"];
    let plain = decode(&gapped, &options);
    let filled = decode(&gapped, &[&options[..], &["--fill-gaps"]].concat());

    assert_eq!(filled.event_positions().last(), Some(&(384 * 40)));
    assert_eq!(plain.event_positions().last(), Some(&(384 * 40 - 40)));
    assert_eq!(filled.samples(), plain.samples() + 40);
    assert_eq!(filled.filled(), 40);

    // No audio file: only the header and the metadata.
    let files = filled.presentation(3)["files"].as_array().unwrap().clone();
    assert!(
        files
            .iter()
            .all(|file| !file.as_str().unwrap().ends_with(".audio")),
        "{files:?}"
    );
}

#[test]
fn every_presentation_gets_the_silence_and_the_stream_counts_it_once() {
    let gapped = without(&fixture("fba_atmos_dimtrim"), &[96]);
    let options = ["--presentation", "all"];
    let plain = decode(&gapped, &options);
    let filled = decode(&gapped, &[&options[..], &["--fill-gaps"]].concat());

    // The stream is 16000 samples long however many presentations are written.
    assert_eq!(filled.filled(), 40);
    assert_eq!(filled.samples(), plain.samples() + 40);

    for (index, channels) in [(0, 2), (1, 6), (2, 8)] {
        let frame = channels * SAMPLE_BYTES;
        let at = 96 * AU_SAMPLES * frame;
        let expected = with_silence(&plain.file(index, 0), at, AU_SAMPLES * frame);

        assert!(
            filled.file(index, 0) == expected,
            "presentation {index} is not the stream with the silence put in"
        );
        assert_eq!(
            filled.presentation(index)["segments"][0]["samples"],
            16000,
            "presentation {index}"
        );
    }

    // The object presentation is written as audio and metadata of the same length.
    let audio = filled.file(3, 2);
    let plain_audio = plain.file(3, 2);
    let frame = 12 * SAMPLE_BYTES;
    assert!(
        caf_samples(&audio)
            == with_silence(
                caf_samples(&plain_audio),
                96 * AU_SAMPLES * frame,
                AU_SAMPLES * frame
            )
    );
}

#[test]
fn a_gap_met_while_bed_conform_probes_is_written_and_costs_no_probe() {
    // Two access units left out of a stream that never says where its objects are: the
    // probe holds its audio until the stream ends, and the gap falls inside it.
    let gapped = without(&fixture("fba_atmos_cbi"), &[126, 127]);
    let options = ["--presentation", "3", "--bed-conform", "--loglevel", "info"];
    let plain = decode(&gapped, &options);
    let filled = decode(&gapped, &[&options[..], &["--fill-gaps"]].concat());

    assert_eq!(filled.filled(), 2 * AU_SAMPLES as u64);
    assert_eq!(filled.samples(), plain.samples() + 2 * AU_SAMPLES as u64);

    // 134 access units are buffered, as without the option: the silence is no entry.
    for run in [&plain, &filled] {
        assert!(
            run.log()
                .contains("Finalizing Atmos probe phase: 134 buffered"),
            "{}",
            run.log()
        );
    }

    let (plain_audio, filled_audio) = (plain.file(3, 0), filled.file(3, 0));
    let (plain_samples, filled_samples) = (caf_samples(&plain_audio), caf_samples(&filled_audio));
    let frame = plain_samples.len() / plain.samples() as usize;
    assert_eq!(
        filled_samples.len(),
        plain_samples.len() + 2 * AU_SAMPLES * frame
    );
    assert!(
        filled_samples
            == with_silence(
                plain_samples,
                126 * AU_SAMPLES * frame,
                2 * AU_SAMPLES * frame
            )
    );
}

#[test]
fn frames_and_segments_are_those_of_the_stream() {
    // The gap is in the first stream, a 5.1 stream follows as a segment of its own.
    let mut stream = without(&fixture("fba_atmos_dimtrim"), &[96]);
    stream.extend_from_slice(&fixture("fbb_6ch"));
    let plain = decode(&stream, &["--presentation", "0"]);
    let filled = decode(&stream, &["--presentation", "0", "--fill-gaps"]);

    assert_eq!(filled.summary["frames"], plain.summary["frames"]);

    let (plain_segments, filled_segments) = (
        plain.presentation(0)["segments"].as_array().unwrap(),
        filled.presentation(0)["segments"].as_array().unwrap(),
    );
    assert_eq!(plain_segments.len(), 2);
    assert_eq!(filled_segments.len(), 2);

    // Named after the access unit they start at, which the silence is not.
    assert_eq!(filled_segments[1]["startFrame"], 399);
    assert_eq!(
        filled_segments[1]["startFrame"],
        plain_segments[1]["startFrame"]
    );
    for segment in 0..2 {
        assert_eq!(
            names(&filled_segments[segment]["files"]),
            names(&plain_segments[segment]["files"])
        );
    }
    assert_eq!(filled_segments[0]["frames"], plain_segments[0]["frames"]);

    // The second starts 40 samples of time later, and the first holds them.
    let start = |segments: &[Value]| segments[1]["startTime"].as_f64().unwrap();
    assert!((start(filled_segments) - start(plain_segments) - 40.0 / 48000.0).abs() < 1e-9);
    assert_eq!(
        filled_segments[0]["samples"].as_u64().unwrap(),
        plain_segments[0]["samples"].as_u64().unwrap() + 40
    );
    assert_eq!(filled_segments[1]["samples"], plain_segments[1]["samples"]);
}

#[test]
fn a_gap_ahead_of_frames_lost_to_an_error_is_not_filled_for_the_time_they_were() {
    // The access unit ahead of the major sync is left out, and a byte of an earlier one
    // is damaged, so three frames are lost and written as silence, the last of them
    // the one before the major sync. The decoder starts over at the major sync and
    // dates nothing against what it decoded before: the time is written once.
    let (_, gapped) = stereo();
    let mut damaged = gapped.clone();
    let lost = access_units(&gapped)[..124]
        .iter()
        .map(|unit| unit.len())
        .sum::<usize>();
    damaged[lost + 60] ^= 0xFF;

    let plain = decode(&damaged, &[]);
    let filled = decode(&damaged, &["--fill-gaps"]);

    assert_eq!(plain.summary["concealedFrames"], 3);
    assert_eq!(filled.summary["concealedFrames"], 3);
    assert_eq!(filled.filled(), 0);
    assert_eq!(filled.samples(), 151 * AU_SAMPLES as u64);
    assert!(filled.file(0, 0) == plain.file(0, 0));
    assert!(
        !filled.log().contains("concealment.gap_filled"),
        "{}",
        filled.log()
    );

    // The same stream undamaged does have the gap.
    assert_eq!(decode(&gapped, &["--fill-gaps"]).filled(), 40);
}

#[test]
fn an_access_unit_that_restates_the_one_before_is_no_gap() {
    // The major sync sent twice: the copy is dated at the time of the one before it.
    let clean = fixture("fba_2ch");
    let units = access_units(&clean);
    let mut stream: Vec<u8> = units[..=128].concat();
    stream.extend(units[128..].concat());

    let plain = decode(&stream, &[]);
    let filled = decode(&stream, &["--fill-gaps"]);

    assert_eq!(filled.filled(), 0);
    assert_eq!(filled.samples(), plain.samples());
    assert!(filled.file(0, 0) == plain.file(0, 0));
}

#[test]
fn a_filled_gap_is_logged_and_counted() {
    let (_, gapped) = stereo();
    let plain = decode(&gapped, &[]);
    let filled = decode(&gapped, &["--fill-gaps"]);

    // The field is there without the option, at zero, and the version is the one of
    // the program, as it is without the field.
    assert_eq!(plain.summary["filledSamples"], 0);
    assert_eq!(plain.summary["version"], filled.summary["version"]);
    assert_eq!(filled.summary["filledSamples"], 40);

    let record = filled
        .log()
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .find(|record| record["code"] == "concealment.gap_filled")
        .expect("a record for the gap");
    assert_eq!(record["lvl"], "WARN");
    let message = record["msg"].as_str().unwrap();
    assert!(message.contains("40 sample(s)"), "{message}");
    assert!(message.contains("0.8 ms"), "{message}");
    assert!(message.contains("access unit 127"), "{message}");
}

#[test]
fn a_filled_gap_does_not_fail_a_strict_decode() {
    let (_, gapped) = stereo();

    for options in [&["--strict"][..], &["--strict", "--fill-gaps"][..]] {
        let run = decode(&gapped, options);

        assert!(run.output.status.success(), "{options:?}: {}", run.log());
    }
}

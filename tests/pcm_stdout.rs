//! `decode --output-path -`, which writes raw PCM to stdout.

use serde_json::Value;
use std::path::Path;
use std::process::{Command, Output};
use tempfile::TempDir;

const ASSETS: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/truehd/tests/assets/");

fn fixtures(names: &[&str]) -> Vec<u8> {
    names
        .iter()
        .flat_map(|name| std::fs::read(format!("{ASSETS}{name}.mlp")).unwrap())
        .collect()
}

fn command(dir: &Path, stream: &[u8], options: &[&str]) -> Command {
    std::fs::write(dir.join("input.thd"), stream).unwrap();
    let mut command = Command::new(env!("CARGO_BIN_EXE_truehdd"));
    command
        .current_dir(dir)
        .args(["--loglevel", "off", "decode", "input.thd"])
        .args(options);
    command
}

/// Decodes to stdout, where nothing may be written beside the input.
fn to_stdout(stream: &[u8], options: &[&str]) -> Output {
    let dir = tempfile::tempdir().unwrap();
    let output = command(dir.path(), stream, &["--output-path", "-"])
        .args(options)
        .output()
        .unwrap();

    let files: Vec<_> = std::fs::read_dir(dir.path())
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    assert_eq!(files, ["input.thd"]);
    output
}

/// The PCM of every segment, in stream order.
fn to_files(stream: &[u8], presentation: &str) -> Vec<u8> {
    let dir: TempDir = tempfile::tempdir().unwrap();
    let options = ["--output-path", "out", "--json", "--format", "pcm"];
    let output = command(dir.path(), stream, &options)
        .args(["--presentation", presentation])
        .output()
        .unwrap();
    let summary: Value = serde_json::from_slice(&output.stdout).unwrap();

    let mut segments: Vec<&Value> = summary["presentations"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|presentation| presentation["segments"].as_array().unwrap())
        .collect();
    segments.sort_by_key(|segment| segment["startFrame"].as_u64());
    segments
        .iter()
        .flat_map(|segment| segment["files"].as_array().unwrap())
        .flat_map(|file| std::fs::read(dir.path().join(file.as_str().unwrap())).unwrap())
        .collect()
}

fn pcm(presentation: &str) -> [&str; 4] {
    ["--format", "pcm", "--presentation", presentation]
}

fn assert_same_as_files(names: &[&str], presentation: &str) {
    let stream = fixtures(names);
    let output = to_stdout(&stream, &pcm(presentation));
    let expected = to_files(&stream, presentation);

    assert!(!expected.is_empty());
    assert_eq!(output.status.code(), Some(0), "{names:?} {presentation}");
    assert!(output.stdout == expected, "{names:?} {presentation}");
}

/// Decodes `names`, of which stdout can carry the first alone.
fn assert_stops_after_the_first(names: &[&str], presentation: &str) {
    let output = to_stdout(&fixtures(names), &pcm(presentation));
    let error = String::from_utf8_lossy(&output.stderr);

    assert_eq!(output.status.code(), Some(6), "{names:?}: {error}");
    assert!(error.contains("raw PCM"), "{names:?}: {error}");
    assert!(
        output.stdout == to_files(&fixtures(&names[..1]), presentation),
        "{names:?}"
    );
}

#[test]
fn stdout_carries_what_the_file_would() {
    for name in ["fba_2ch", "fba_192k_8ch", "fba_atmos_obj", "fbb_6ch"] {
        for presentation in ["0", "1", "2"] {
            assert_same_as_files(&[name], presentation);
        }
    }
    assert_same_as_files(&["fbb_6ch"], "max");
}

#[test]
fn a_segment_in_the_same_layout_follows_on() {
    assert_same_as_files(&["fba_2ch", "fba_atmos_obj", "fba_2ch"], "0");
}

#[test]
fn a_change_of_layout_ends_the_output() {
    // More channels, in the same presentation and then in another one.
    assert_stops_after_the_first(&["fba_192k", "fba_192k_8ch"], "2");
    assert_stops_after_the_first(&["fba_2ch", "fbb_6ch"], "max");
    // Another rate.
    assert_stops_after_the_first(&["fba_192k", "fba_176k"], "0");
    // Six channels both times, with the surrounds ahead of the centre in the second.
    assert_stops_after_the_first(&["fba_atmos_obj", "fbb_6ch"], "1");
}

#[test]
fn object_audio_is_refused() {
    let output = to_stdout(&fixtures(&["fba_atmos_obj"]), &["--format", "pcm"]);

    assert_eq!(output.status.code(), Some(6));
    assert!(output.stdout.is_empty());
    assert!(String::from_utf8_lossy(&output.stderr).contains("--presentation"));
}

#[test]
fn options_stdout_cannot_serve_are_usage_errors() {
    let stream = fixtures(&["fba_2ch"]);
    for options in [
        &[][..],
        &["--format", "w64"],
        &["--format", "pcm", "--presentation", "all"],
        &["--format", "pcm", "--presentation", "0,1"],
        &["--format", "pcm", "--json"],
        &["--format", "pcm", "--metadata-only"],
    ] {
        let output = to_stdout(&stream, options);
        assert_eq!(output.status.code(), Some(2), "{options:?}");
        assert!(output.stdout.is_empty(), "{options:?}");
    }
}

#[test]
fn a_reader_that_has_gone_ends_the_decode_quietly() {
    let (reader, writer) = std::io::pipe().unwrap();
    drop(reader);

    let dir = tempfile::tempdir().unwrap();
    let output = command(
        dir.path(),
        &fixtures(&["fba_2ch"]),
        &["--output-path", "-", "--format", "pcm"],
    )
    .stdout(writer)
    .stderr(std::process::Stdio::piped())
    .output()
    .unwrap();

    assert_eq!(output.status.code(), Some(6));
    assert_eq!(String::from_utf8_lossy(&output.stderr), "");
}

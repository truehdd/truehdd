//! `decode --fill-gaps`. No fixture is a remux that lost an access unit, so the gap is
//! built by leaving out the access unit ahead of a major sync.

use serde_json::Value;
use std::process::Command;
use tempfile::TempDir;

const ASSETS: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/truehd/tests/assets/");

/// The fixture without the access unit at `dropped`.
fn without(name: &str, dropped: Option<usize>) -> Vec<u8> {
    let data = std::fs::read(format!("{ASSETS}{name}.mlp")).unwrap();
    let (mut kept, mut at, mut index) = (Vec::new(), 0, 0);

    while at + 4 <= data.len() {
        let length = (u16::from_be_bytes([data[at], data[at + 1]]) & 0x0FFF) as usize * 2;
        if Some(index) != dropped {
            kept.extend_from_slice(&data[at..at + length]);
        }
        at += length;
        index += 1;
    }

    kept
}

fn decode(stream: &[u8], options: &[&str]) -> (TempDir, Value) {
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("input.thd");
    std::fs::write(&input, stream).unwrap();

    let output = Command::new(env!("CARGO_BIN_EXE_truehdd"))
        .args(["--loglevel", "off", "decode"])
        .arg(&input)
        .arg("--output-path")
        .arg(dir.path().join("out"))
        .args(["--json", "--format", "pcm"])
        .args(options)
        .output()
        .unwrap();

    (dir, serde_json::from_slice(&output.stdout).unwrap())
}

#[test]
fn the_silence_takes_the_place_of_the_missing_access_unit() {
    // 152 access units of 40 stereo samples, with a second major sync at 128.
    let (clean_dir, clean) = decode(&without("fba_2ch", None), &[]);
    let gapped = without("fba_2ch", Some(127));
    let (_plain_dir, plain) = decode(&gapped, &[]);
    let (filled_dir, filled) = decode(&gapped, &["--fill-gaps"]);

    assert_eq!(plain["samples"], 151 * 40);
    assert_eq!(plain["filledSamples"], 0);
    assert_eq!(filled["samples"], clean["samples"]);
    assert_eq!(filled["filledSamples"], 40);
    assert_eq!(filled["frames"], 151);

    let au = 40 * 2 * 3;
    let mut expected = std::fs::read(clean_dir.path().join("out.pcm")).unwrap();
    assert!(expected[127 * au..128 * au].iter().any(|&byte| byte != 0));
    expected[127 * au..128 * au].fill(0);
    assert!(std::fs::read(filled_dir.path().join("out.pcm")).unwrap() == expected);
}

#[test]
fn the_silence_covers_every_frame_a_damaged_header_costs() {
    // One bad parity nibble loses the 127 access units up to the next major sync, 106 ms.
    let clean = without("fba_2ch", None);
    let mut damaged = clean.clone();
    let first = (u16::from_be_bytes([clean[0], clean[1]]) & 0x0FFF) as usize * 2;
    damaged[first] ^= 0x10;

    let (clean_dir, _) = decode(&clean, &[]);
    let (_plain_dir, plain) = decode(&damaged, &[]);
    let (filled_dir, filled) = decode(&damaged, &["--fill-gaps"]);

    assert_eq!(plain["samples"], 25 * 40);
    assert_eq!(filled["samples"], 152 * 40);
    assert_eq!(filled["filledSamples"], 127 * 40);

    let au = 40 * 2 * 3;
    let mut expected = std::fs::read(clean_dir.path().join("out.pcm")).unwrap();
    expected[au..128 * au].fill(0);
    assert!(std::fs::read(filled_dir.path().join("out.pcm")).unwrap() == expected);
}

#[test]
fn the_metadata_after_a_gap_is_placed_after_the_silence() {
    // An Atmos stream whose last event is 384 access units in, 96 of them before the gap.
    let gapped = without("fba_atmos_dimtrim", Some(96));
    let last_event = |options: &[&str]| {
        let (dir, _) = decode(&gapped, options);
        let metadata = std::fs::read_to_string(dir.path().join("out.atmos.metadata")).unwrap();
        metadata
            .lines()
            .filter_map(|line| line.trim().strip_prefix("samplePos: "))
            .next_back()
            .map(|position| position.parse::<u64>().unwrap())
    };

    assert_eq!(last_event(&["--presentation", "3"]), Some(384 * 40 - 40));
    assert_eq!(
        last_event(&["--presentation", "3", "--fill-gaps"]),
        Some(384 * 40)
    );
}

use std::io::Write;
use std::process::{Command, Stdio};

#[test]
fn a_check_of_the_library_is_logged_under_its_rule_id() {
    let output = Command::new(env!("CARGO_BIN_EXE_truehdd"))
        .args(["--log-format", "json", "--loglevel", "warn", "decode"])
        .arg(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/truehd/tests/assets/fbb_spliced.mlp"
        ))
        .output()
        .unwrap();

    let log = String::from_utf8_lossy(&output.stderr);
    assert!(log.contains(r#""code":"restart_header.invalid_seamless_branch""#));
    assert!(log.lines().all(|record| record.contains(r#""code":"#)));
}

#[test]
fn a_json_log_ends_with_the_error_as_a_record() {
    let mut stream = std::fs::read(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/truehd/tests/assets/fba_2ch.mlp"
    ))
    .unwrap();
    stream[300..340].iter_mut().for_each(|byte| *byte ^= 0xFF);

    let mut child = Command::new(env!("CARGO_BIN_EXE_truehdd"))
        .args(["--log-format", "json", "--loglevel", "off", "--strict"])
        .args(["decode", "-"])
        .stdin(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(&stream).unwrap();
    let output = child.wait_with_output().unwrap();

    let log = String::from_utf8_lossy(&output.stderr);
    let record = log.lines().last().unwrap();
    assert!(record.starts_with('{'));
    assert!(record.contains(r#""lvl":"ERROR""#));
    assert!(record.contains(r#""code":"stream.parse_error","rule":"substream.crc_mismatch""#));
}

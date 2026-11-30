use std::io::Write;
use std::process::{Command, Stdio};

#[test]
fn info_ends_without_a_panic_when_its_reader_has_gone() {
    let (reader, writer) = std::io::pipe().unwrap();
    drop(reader);

    let output = Command::new(env!("CARGO_BIN_EXE_truehdd"))
        .arg("info")
        .arg(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/truehd/tests/assets/fba_2ch.mlp"
        ))
        .stdout(writer)
        .stderr(Stdio::piped())
        .output()
        .unwrap();

    assert_eq!(output.status.code(), Some(6));
    assert!(!String::from_utf8_lossy(&output.stderr).contains("panicked"));
}

#[test]
fn info_reports_a_parse_error_under_strict_as_one() {
    let mut stream = std::fs::read(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/truehd/tests/assets/fba_2ch.mlp"
    ))
    .unwrap();
    stream[300..340].iter_mut().for_each(|byte| *byte ^= 0xFF);

    let mut child = Command::new(env!("CARGO_BIN_EXE_truehdd"))
        .args(["--strict", "info", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(&stream).unwrap();

    assert_eq!(child.wait().unwrap().code(), Some(4));
}

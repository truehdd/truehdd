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

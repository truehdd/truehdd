use std::process::Command;

#[test]
fn progress_reaches_a_plain_log_that_is_not_a_terminal() {
    let output = Command::new(env!("CARGO_BIN_EXE_truehdd"))
        .args(["--progress", "decode", "--metadata-only"])
        .arg(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/truehd/tests/assets/fba_2ch.mlp"
        ))
        .output()
        .unwrap();

    assert!(String::from_utf8_lossy(&output.stderr).contains("Decoded 152 frames"));
}

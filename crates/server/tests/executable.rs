use std::process::Command;

#[test]
fn executable_declines_an_implicit_state_directory() {
    let temp = tempfile::tempdir().unwrap();
    let state = temp.path().join("unselected-state");
    let output = Command::new(env!("CARGO_BIN_EXE_guild-server"))
        .env_clear()
        .env("HOME", temp.path())
        .env("GUILD_STATE_DIR", &state)
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(
        String::from_utf8(output.stderr)
            .unwrap()
            .contains("--state-dir")
    );
    assert!(!state.exists());
}

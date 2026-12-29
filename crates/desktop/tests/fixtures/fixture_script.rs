use std::path::Path;

// Even a shared launcher is new on a fresh checkout. Keep macOS's first
// exec outside the test deadline, before the fixture can publish evidence.
pub(crate) fn warm(program: &Path) {
    let status = std::process::Command::new(program)
        .env_clear()
        .arg("--warm")
        .status()
        .unwrap();
    assert!(status.success(), "warming {}: {status}", program.display());
}

pub(crate) fn install(path: &Path, body: &str) {
    let launch = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/fixture-launch.sh");
    std::os::unix::fs::symlink(launch, path).unwrap();
    let mut source = path.as_os_str().to_owned();
    source.push(".sh");
    std::fs::write(&source, "").unwrap();
    warm(path);
    std::fs::write(source, body).unwrap();
}

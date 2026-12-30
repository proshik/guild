//! Resolve only the installed Pi layouts that can run the guarded adapter.
use std::{
    ffi::{OsStr, OsString},
    fs::{self, OpenOptions},
    io::{self, Read},
    os::unix::fs::{OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant},
};

use guild_session::process::ProcessGroup;
use portable_pty::CommandBuilder;
use sha2::{Digest, Sha256};

const HELPER_ARG: &str = "--guild-private-pi-launch";
static HELPER: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();

#[doc(hidden)]
pub fn register_pi_launch_helper(executable: PathBuf) {
    let _ = HELPER.set(executable);
}

/// The helper owns resolution and qualification after the PTY has started.
/// It then replaces itself, preserving the PTY leader and native exit status.
pub fn wrap_launch(command: &mut CommandBuilder, launch_dir: &Path) {
    if let Some(helper) = HELPER.get() {
        command.get_argv_mut().splice(
            0..0,
            [
                helper.as_os_str().to_owned(),
                HELPER_ARG.into(),
                launch_dir.into(),
            ],
        );
    }
}

#[doc(hidden)]
pub fn pi_launch_helper(args: &[OsString]) -> Option<io::Error> {
    use std::os::unix::process::CommandExt;
    if args.first().is_none_or(|arg| arg != HELPER_ARG) {
        return None;
    }
    let run = || -> io::Result<()> {
        let [_, dir, program, argv @ ..] = args else {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Missing Pi launch arguments",
            ));
        };
        if program != "pi" {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Invalid Pi launch program",
            ));
        }
        let cwd = std::env::current_dir()?;
        let path = std::env::var_os("PATH").unwrap_or_default();
        let home = std::env::var_os("HOME").map(PathBuf::from);
        let data_home = std::env::var_os("XDG_DATA_HOME").map(PathBuf::from);
        let qualified = if std::env::var_os("NODE_OPTIONS").is_none_or(|value| value.is_empty()) {
            home.as_deref()
                .and_then(|home| Runtime::discover(&path, &cwd, home, data_home.as_deref()))
                .and_then(|runtime| runtime.qualify(Path::new(dir), &path, &cwd))
        } else {
            None
        };
        let mut command = CommandBuilder::new(program);
        command.args(argv);
        if let Some(qualified) = qualified {
            qualified.apply(&mut command);
        } else if std::env::var_os("GUILD_PI_REQUIRE_GUARDED").is_some() {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "Stopped Pi continuation requires the qualified guarded runtime",
            ));
        }
        let mut native = Command::new(&command.get_argv()[0]);
        native.args(&command.get_argv()[1..]);
        native.env_remove("GUILD_PI_REQUIRE_GUARDED");
        for key in ["PATH", "PI_MANAGED_INSTALL_ROOT"] {
            if let Some(value) = command.get_env(key) {
                native.env(key, value);
            }
        }
        Err(native.exec())
    };
    Some(run().unwrap_err())
}

pub struct Prepared {
    qualified: Qualified,
    material: tempfile::TempDir,
}

impl Prepared {
    pub fn qualify(program: &Path, cwd: &Path, path: &OsStr, until: Instant) -> Option<Self> {
        if std::env::var_os("NODE_OPTIONS").is_some_and(|value| !value.is_empty())
            || first_executable(path, cwd, "pi")? != program.canonicalize().ok()?
        {
            return None;
        }
        let home = PathBuf::from(std::env::var_os("HOME")?);
        let data = std::env::var_os("XDG_DATA_HOME").map(PathBuf::from);
        let runtime = Runtime::discover(path, cwd, &home, data.as_deref())?;
        let material = tempfile::Builder::new()
            .prefix("guild-pi-adapter-")
            .permissions(fs::Permissions::from_mode(0o700))
            .tempdir()
            .ok()?;
        let qualified = runtime.qualify_until(material.path(), path, cwd, until)?;
        Some(Self {
            qualified,
            material,
        })
    }

    pub fn apply(self, command: &mut CommandBuilder) -> tempfile::TempDir {
        self.qualified.apply(command);
        self.material
    }
}

const PROBE_OUTPUT: &[u8] = b"guild-pi-guarded-input-v1\n";
const MANAGED_LAUNCHER: &str = "da0c6a49fe94aadc9765cc7afc6ba6b17e553eed0247d0385c160bc188f5cfbb";
const RUNTIME: &str = include_str!("../../assets/pi/pi-guarded-runtime.mjs");

pub(crate) struct Runtime {
    node: PathBuf,
    cli: PathBuf,
    managed: Option<PathBuf>,
    node_dir: Option<PathBuf>,
}

impl Runtime {
    pub(crate) fn discover(
        path: &OsStr,
        cwd: &Path,
        home: &Path,
        data_home: Option<&Path>,
    ) -> Option<Self> {
        let launcher = first_executable(path, cwd, "pi")?;
        if let Some(cli) = unbundled(&launcher) {
            return Some(Self {
                node: first_executable(path, cwd, "node")?,
                cli,
                managed: None,
                node_dir: None,
            });
        }
        if launcher.file_name()? != "pi" || launcher.parent()?.file_name()? != "bin" {
            return None;
        }
        let bytes = bounded_read(&launcher, 4096).ok()?;
        if format!("{:x}", Sha256::digest(bytes)) != MANAGED_LAUNCHER {
            return None;
        }
        let managed = launcher.parent()?.parent()?.join("install");
        let version = bounded_read(&managed.join("current-version"), 128).ok()?;
        let version = release(std::str::from_utf8(&version).ok()?)?;
        let release = managed.join("releases").join(version);
        let launcher = release.join("node_modules/.bin/pi").canonicalize().ok()?;
        let cli = unbundled(&launcher)?;
        if !cli.starts_with(release.canonicalize().ok()?) {
            return None;
        }

        let data_home = data_home
            .filter(|path| !path.as_os_str().is_empty())
            .map_or_else(|| home.join(".local/share"), |path| cwd.join(path));
        let node_dir = data_home.join("pi-node/current/bin");
        let managed_node = node_dir.join("node");
        let has_managed_node = executable(&managed_node);
        let node = if has_managed_node {
            managed_node.canonicalize().ok()?
        } else {
            first_executable(path, cwd, "node")?
        };
        Some(Self {
            node,
            cli,
            managed: Some(managed),
            node_dir: has_managed_node.then_some(node_dir),
        })
    }

    /// Qualification starts only the adapter's file check. Call on a worker.
    pub(crate) fn qualify(self, launch_dir: &Path, path: &OsStr, cwd: &Path) -> Option<Qualified> {
        self.qualify_until(
            launch_dir,
            path,
            cwd,
            Instant::now() + Duration::from_secs(2),
        )
    }

    fn qualify_until(
        self,
        launch_dir: &Path,
        path: &OsStr,
        cwd: &Path,
        until: Instant,
    ) -> Option<Qualified> {
        let until = until.min(Instant::now() + Duration::from_secs(2));
        if Instant::now() >= until {
            return None;
        }
        let adapter = launch_dir.join("runtime.mjs");
        fs::write(&adapter, RUNTIME).ok()?;
        let mut command = Command::new(&self.node);
        command
            .args([
                adapter.as_os_str(),
                OsStr::new("--check"),
                self.cli.as_os_str(),
            ])
            .current_dir(cwd)
            .env("PATH", path)
            .env_remove("NODE_OPTIONS")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        let mut probe = ProcessGroup::spawn(&mut command).ok()?;
        loop {
            if let Some(status) = probe.try_wait().ok()? {
                let mut output = Vec::with_capacity(PROBE_OUTPUT.len());
                probe
                    .take_stdout()?
                    .take((PROBE_OUTPUT.len() + 1) as u64)
                    .read_to_end(&mut output)
                    .ok()?;
                if status.success() && output == PROBE_OUTPUT {
                    return Some(Qualified {
                        runtime: self,
                        adapter,
                    });
                }
                return None;
            }
            if Instant::now() >= until {
                return None;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

pub(crate) struct Qualified {
    runtime: Runtime,
    adapter: PathBuf,
}

impl Qualified {
    /// Replace the bare program while preserving Pi's complete native argv.
    /// Launch prefixes and user Node preload are handled by the caller as
    /// ordinary launches, since they can select a different runtime.
    pub(crate) fn apply(self, command: &mut CommandBuilder) {
        let Self { runtime, adapter } = self;
        let before = command.get_argv_mut();
        before.splice(
            0..1,
            [runtime.node.into(), adapter.into(), runtime.cli.into()],
        );
        if let Some(root) = runtime.managed {
            command.env("PI_MANAGED_INSTALL_ROOT", root);
        }
        if let Some(node_dir) = runtime.node_dir {
            let mut path = OsString::from(node_dir);
            path.push(":");
            if let Some(old) = command.get_env("PATH") {
                path.push(old);
            }
            command.env("PATH", path);
        }
    }
}

fn first_executable(path: &OsStr, cwd: &Path, program: &str) -> Option<PathBuf> {
    let candidate = std::env::split_paths(path)
        .map(|entry| cwd.join(entry).join(program))
        .find(|path| executable(path))?;
    candidate.canonicalize().ok()
}

fn executable(path: &Path) -> bool {
    fs::metadata(path).is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
}

fn unbundled(launcher: &Path) -> Option<PathBuf> {
    let bundle = launcher.parent()?;
    let dist = bundle.parent()?;
    let package = dist.parent()?;
    if launcher.file_name()? != "cli.js"
        || bundle.file_name()? != "bundle"
        || dist.file_name()? != "dist"
        || package.file_name()? != "pi-coding-agent"
        || package.parent()?.file_name()? != "@earendil-works"
    {
        return None;
    }
    let cli = dist.join("cli.js");
    (cli.is_file()).then_some(cli)
}

fn bounded_read(path: &Path, limit: usize) -> io::Result<Vec<u8>> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK)
        .open(path)?;
    if !file.metadata()?.is_file() {
        return Err(io::Error::other("Pi launcher material is not a file"));
    }
    let mut bytes = Vec::new();
    file.take((limit + 1) as u64).read_to_end(&mut bytes)?;
    if bytes.len() > limit {
        return Err(io::Error::other("Pi launcher material exceeds its limit"));
    }
    Ok(bytes)
}

fn release(marker: &str) -> Option<&str> {
    let version = marker.strip_suffix('\n')?;
    (!matches!(version, "" | "." | "..")
        && version
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'+' | b'-')))
    .then_some(version)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::os::unix::fs::{PermissionsExt, symlink};

    fn write_executable(path: &std::path::Path, text: &str) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
    }

    #[test]
    fn the_first_launchers_own_package_is_selected_or_the_launch_stays_ordinary() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let bin = root.join("bin");
        let cli = root.join("@earendil-works/pi-coding-agent/dist/cli.js");
        let bundled = cli.with_file_name("bundle").join("cli.js");
        write_executable(&cli, "fixture");
        write_executable(&bundled, "fixture");
        write_executable(&bin.join("node"), "fixture");
        symlink(&bundled, bin.join("pi")).unwrap();
        let home = root.join("home");
        let runtime = Runtime::discover(bin.as_os_str(), root, &home, None).unwrap();
        assert_eq!(runtime.node, bin.join("node").canonicalize().unwrap());
        assert_eq!(runtime.cli, cli.canonicalize().unwrap());
        assert!(runtime.managed.is_none());

        let shadow = root.join("shadow");
        write_executable(&shadow.join("pi"), "#!/bin/sh\nexit 1");
        let path = std::env::join_paths([shadow, bin]).unwrap();
        assert!(Runtime::discover(&path, root, &home, None).is_none());
    }

    #[test]
    #[ignore = "requires a supported installed Pi on PATH"]
    fn installed_pi_is_qualified_and_keeps_the_original_argv() {
        let dir = tempfile::tempdir().unwrap();
        let path = std::env::var_os("PATH").unwrap();
        let home = PathBuf::from(std::env::var_os("HOME").unwrap());
        let data = std::env::var_os("XDG_DATA_HOME").map(PathBuf::from);
        let cwd = dir.path();
        let runtime = Runtime::discover(&path, cwd, &home, data.as_deref()).unwrap();
        let qualified = runtime.qualify(cwd, &path, cwd).unwrap();
        let mut command = CommandBuilder::new("pi");
        command.args(["--model", "model name", "--version"]);
        qualified.apply(&mut command);
        let argv = command.get_argv();
        assert_eq!(Path::new(&argv[1]), cwd.join("runtime.mjs"));
        assert_eq!(&argv[3..], ["--model", "model name", "--version"]);
        let output = Command::new(&argv[0])
            .args([
                argv[1].as_os_str(),
                argv[2].as_os_str(),
                OsStr::new("--version"),
            ])
            .current_dir(cwd)
            .env("PI_CODING_AGENT_DIR", cwd.join("pi-data"))
            .env("HOME", cwd)
            .env_remove("NODE_OPTIONS")
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        assert_eq!(output.stdout, b"1.7.0\n");
    }

    #[test]
    fn a_managed_release_marker_cannot_name_another_directory() {
        assert_eq!(release("1.7.0\n"), Some("1.7.0"));
        for invalid in [
            "",
            ".\n",
            "..\n",
            "../1.7.0\n",
            "1.7.0\n1.8.0\n",
            "1.7.0 \n",
            " 1.7.0\n",
            "1.7.0",
            "1.7.0\r\n",
        ] {
            assert_eq!(release(invalid), None, "{invalid:?}");
        }
    }
}

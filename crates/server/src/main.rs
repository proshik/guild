use guild_server::{GRACE_PERIOD, serve_with_local_ide};
use guild_session::{
    server::{handshake::Endpoint, local::StateDirectory, socket::SocketPath},
    update::installation::{Server, enclosing_app},
};
use std::{error::Error, path::Path};

fn main() -> std::process::ExitCode {
    let private_args: Vec<_> = std::env::args_os().skip(1).collect();
    let result = match guild_terminal::terminal::pi_runtime::entry(&private_args) {
        Some(result) => result.map_err(Into::into),
        None => run(),
    };
    match result {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("guild-server: {error}");
            std::process::ExitCode::FAILURE
        }
    }
}

fn run() -> Result<(), Box<dyn Error>> {
    let mut args = std::env::args_os().skip(1);
    let flag = args.next();
    let directory = args.next();
    let (Some(flag), Some(directory), None) = (flag, directory, args.next()) else {
        return Err("expected --state-dir <directory>".into());
    };
    if flag != "--state-dir" || directory.is_empty() {
        return Err("expected --state-dir <directory>".into());
    }
    let executable = std::env::current_exe()?;
    let installation = enclosing_app(&executable)
        .map(Server::inherit)
        .transpose()?;
    let state = StateDirectory::open(Path::new(&directory))?;
    let socket = SocketPath::new(&state, Path::new("/tmp"))?;
    let endpoint = Endpoint::local(&state, env!("CARGO_PKG_VERSION"))?;
    let runtime = state.runtime()?;
    let installation = match installation.map(Server::mark).transpose() {
        Ok(witness) => witness,
        Err(error) => {
            runtime.retire()?;
            return Err(error.into());
        }
    };
    let listen_failure = match socket.listen(&runtime) {
        Ok(listener) => {
            serve_with_local_ide(
                listener,
                &state,
                endpoint,
                GRACE_PERIOD,
                &executable.with_file_name("guild-ide"),
            )?;
            None
        }
        Err(error) => Some(error),
    };
    runtime.retire()?;
    if let Some(witness) = installation {
        witness.retire()?;
    }
    if let Some(error) = listen_failure {
        return Err(error.into());
    }
    Ok(())
}

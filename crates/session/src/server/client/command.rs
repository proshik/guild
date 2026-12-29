//! Non-interactive command transport. No Desktop attach, server launch or backend fallback.
use super::{
    Capability, Endpoint, Error, GENERATION, Hello, IO_TIMEOUT, Issued, Limits, OperationId,
    SocketPath, Stop, Welcome, Wire,
};
use crate::{
    command::{Answer, Command},
    server::{commands::Route, local::StateDirectory, rpc, socket::qualify_peer},
    terminal_job::TerminalCommand,
};
use serde_json::{Value, json};
use std::{
    path::Path,
    time::{Duration, Instant},
};

const UNQUALIFIED: &str = "the session server does not match this launch";
const UNKNOWN: &str = "unknown operation outcome; inspect the original request before retrying";
const UNSUPPORTED: &str = "this session server does not support that command";

struct Connection {
    wire: Wire,
    welcome: Welcome,
}

impl Connection {
    fn connect(route: &Route, until: Instant) -> Result<Self, String> {
        let state = StateDirectory::existing(&route.state).map_err(|_| UNQUALIFIED)?;
        let local = Endpoint::local(&state, env!("CARGO_PKG_VERSION")).map_err(|_| UNQUALIFIED)?;
        if local.identity != route.identity
            || state.path() != route.state
            || route.origin.boot.is_nil()
        {
            return Err(UNQUALIFIED.into());
        }
        let socket = SocketPath::new(&state, Path::new("/tmp")).map_err(|_| UNQUALIFIED)?;
        let stream = socket
            .connect(IO_TIMEOUT.min(until.saturating_duration_since(Instant::now())))
            .map_err(|_| "could not reach the session server")?;
        if qualify_peer(&stream).ok() != Some(route.pid) {
            return Err(UNQUALIFIED.into());
        }
        let mut wire =
            Wire::new(stream, Stop::new().map_err(|_| UNQUALIFIED)?).map_err(|_| UNQUALIFIED)?;
        let hello = Hello {
            generations: vec![GENERATION],
            build: env!("CARGO_PKG_VERSION").into(),
            capabilities: vec![Capability::CommandV1],
            expected: Some(local.identity),
        };
        let update = || format!("update Guild on machine {}", local.machine_label);
        let welcome: Welcome = wire.call("hello", json!(hello), Some(until)).map_err(|e| {
            if e.code(rpc::HANDSHAKE_REFUSED) {
                update()
            } else {
                UNQUALIFIED.into()
            }
        })?;
        if welcome.generation != GENERATION {
            return Err(update());
        }
        if welcome.endpoint.boot != route.origin.boot
            || welcome.endpoint.identity != route.identity
            || welcome.limits != Limits::V1
        {
            return Err(UNQUALIFIED.into());
        }
        if !welcome.capabilities.contains(&Capability::CommandV1) {
            return Err(UNSUPPORTED.into());
        }
        wire.request_bytes = welcome.limits.request_bytes;
        Ok(Self { wire, welcome })
    }

    fn supports(&self, method: &str) -> bool {
        self.welcome.methods.iter().any(|name| name == method)
    }
}

fn decode(value: Value) -> Result<Answer, String> {
    serde_json::from_value(value)
        .map_err(|_| "unsupported answer from session server; update Guild".into())
}

pub fn ask(route: &Route, command: &Command, timeout: Option<Duration>) -> Result<Answer, String> {
    let until = Instant::now() + timeout.unwrap_or(Duration::from_secs(10));
    let origin = &route.origin;
    if !origin.matches(command) {
        return Err(UNQUALIFIED.into());
    }
    let mut link = Connection::connect(route, until)?;
    if matches!(
        command,
        Command::Status
            | Command::AgentList
            | Command::Terminal {
                request: TerminalCommand::Status { .. },
                ..
            }
    ) && link.supports("command.runtime")
    {
        let result: Value = link
            .wire
            .call(
                "command.runtime",
                json!({"origin":origin,"command":command}),
                Some(until),
            )
            .map_err(|e| e.to_string())?;
        if !result.is_null() {
            return decode(result);
        }
    }
    if !["command.epoch", "command.execute", "command.receipt"]
        .iter()
        .all(|m| link.supports(m))
    {
        return Err(UNSUPPORTED.into());
    }
    let ticket: Issued = link
        .wire
        .call("command.epoch", json!({"origin":origin}), Some(until))
        .map_err(|e| e.to_string())?;
    let operation = OperationId::new(ticket.epoch);
    let request = json!({"origin":origin,"operation":operation,"command":command});
    let mut method = "command.execute";
    let mut reconnected = false;
    loop {
        let result = link
            .wire
            .call::<Value>(method, request.clone(), Some(until));
        method = "command.receipt";
        match result {
            Ok(value) if value["pending"] == true => {}
            Ok(value) => return decode(value),
            Err(Error::Refused(error)) => {
                return Ok(Answer::Refused {
                    because: error.message,
                });
            }
            Err(Error::RequestTooLarge) => return Err(Error::RequestTooLarge.to_string()),
            Err(_) if !reconnected && Instant::now() < until => {
                reconnected = true;
                link = Connection::connect(route, until).map_err(|_| UNKNOWN)?;
                if !link.supports(method) {
                    return Err(UNKNOWN.into());
                }
                continue;
            }
            Err(_) => return Err(UNKNOWN.into()),
        }
        let remaining = until.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(UNKNOWN.into());
        }
        std::thread::sleep(Duration::from_millis(40).min(remaining));
    }
}

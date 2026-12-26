use guild_ide::{REJECTED, server::Server, text_result};
use guild_session::server::{
    ide::{Event, Exchange, Reply},
    local::StateDirectory,
    socket::{SocketPath, qualify_peer},
    wire::{read_frame, write_frame},
};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use std::{
    io::{self, BufReader},
    os::unix::net::UnixStream,
    path::Path,
    time::Duration,
};
use uuid::Uuid;

const IO: Duration = Duration::from_secs(3);
const UNAVAILABLE: &str = "No local Guild Desktop is attached";

struct Parked {
    attachment: Uuid,
    connection: u64,
    id: Value,
    tool: String,
}

impl Parked {
    fn refuse(self, server: &Server) {
        server.answer(
            self.connection,
            self.id,
            if self.tool == "openDiff" {
                text_result(REJECTED)
            } else {
                unavailable()
            },
        );
    }
}

fn unavailable() -> Value {
    json!({"isError": true, "content": [{"type":"text", "text": UNAVAILABLE}]})
}

fn call<T: DeserializeOwned>(
    link: &mut BufReader<UnixStream>,
    method: &str,
    params: Value,
) -> io::Result<T> {
    write_frame(
        link.get_mut(),
        &serde_json::to_vec(&json!({"jsonrpc":"2.0","id":1,"method":method,"params":params}))?,
    )?;
    let reply = read_frame(link)?
        .ok_or_else(|| io::Error::new(io::ErrorKind::UnexpectedEof, "session server detached"))?;
    let mut reply: Value = serde_json::from_slice(&reply)?;
    let result = reply
        .as_object_mut()
        .filter(|reply| reply.get("id") == Some(&json!(1)))
        .and_then(|reply| reply.remove("result"))
        .ok_or_else(|| io::Error::other("session server refused IDE routing"))?;
    Ok(serde_json::from_value(result)?)
}

fn run() -> io::Result<()> {
    let mut args = std::env::args_os().skip(1);
    let Some((flag, state, boot)) = args
        .next()
        .zip(args.next())
        .zip(args.next())
        .map(|((flag, state), boot)| {
            (
                flag,
                state,
                boot.to_str().and_then(|boot| Uuid::parse_str(boot).ok()),
            )
        })
        .filter(|(flag, _, boot)| {
            flag == "--session-server" && boot.is_some() && args.next().is_none()
        })
    else {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "expected --session-server <state> <boot>",
        ));
    };
    let _ = flag;
    let boot = boot.unwrap();
    let state = StateDirectory::open(Path::new(&state))?;
    let socket = SocketPath::new(&state, Path::new("/tmp"))?;
    let stream = socket.connect(IO)?;
    if qualify_peer(&stream)? != unsafe { libc::getppid() } as u32 {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "IDE adapter requires its parent session server",
        ));
    }
    stream.set_read_timeout(Some(IO))?;
    stream.set_write_timeout(Some(IO))?;
    let mut link = BufReader::new(stream);
    let hello: Value = call(
        &mut link,
        "hello",
        json!({"generations":[1], "build":env!("CARGO_PKG_VERSION")}),
    )?;
    if hello["endpoint"]["boot"] != json!(boot) {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "IDE adapter belongs to another server boot",
        ));
    }
    let server = Server::start(&[])?;
    let mut parked = Vec::<Parked>::new();
    let mut applied = None;
    let result = (|| loop {
        let event = server.next_routed();
        let parked_call = event.as_ref().and_then(|event| match &event.event {
            Event::Ask {
                connection,
                id,
                tool,
                ..
            } => Some((event.attachment(), *connection, id.clone(), tool.clone())),
            _ => None,
        });
        if let Some(Event::Gone { connection }) = event.as_ref().map(|event| &event.event) {
            parked.retain(|call| call.connection != *connection);
        }
        let had_event = event.is_some();
        let response: Reply = call(
            &mut link,
            "ide.bridge",
            json!(Exchange {
                boot,
                port: server.port,
                applied,
                event
            }),
        )?;
        applied = response.attachment;
        server.route_to(applied);
        let mut index = 0;
        while index < parked.len() {
            if Some(parked[index].attachment) != response.attachment {
                parked.swap_remove(index).refuse(&server);
            } else {
                index += 1;
            }
        }
        if let Some((attachment, connection, id, tool)) = parked_call {
            if response.routed
                && let Some(attachment) = attachment
            {
                parked.push(Parked {
                    attachment,
                    connection,
                    id,
                    tool,
                });
            } else if attachment.is_some() && tool == "openDiff" {
                server.answer(connection, id, text_result(REJECTED));
            } else {
                server.answer(connection, id, unavailable());
            }
        }
        if let Some(answer) = response.answer
            && let Some(index) = parked.iter().position(|call| {
                call.attachment == answer.attachment
                    && call.connection == answer.connection
                    && call.id == answer.id
            })
        {
            parked.swap_remove(index);
            server.answer(answer.connection, answer.id, answer.result);
        }
        if !had_event {
            std::thread::sleep(Duration::from_millis(20));
        }
    })();
    for call in parked {
        call.refuse(&server);
    }
    result
}

fn main() -> std::process::ExitCode {
    match run() {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::UnexpectedEof
                    | io::ErrorKind::BrokenPipe
                    | io::ErrorKind::ConnectionReset
            ) =>
        {
            std::process::ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("guild-ide: {error}");
            std::process::ExitCode::FAILURE
        }
    }
}

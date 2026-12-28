use guild_session::server::{
    handshake::{Endpoint, Limits},
    local::StateDirectory,
    socket::SocketPath,
    wire::{read_frame, write_frame},
};
use serde_json::{Value, json};
use std::{
    io::{BufReader, ErrorKind},
    process::{Command, Output, Stdio},
    time::{Duration, Instant},
};

fn invoke(args: &[&str], scenario: &str) -> Output {
    let dir = tempfile::tempdir_in("/tmp").unwrap();
    let state = StateDirectory::open(dir.path()).unwrap();
    let endpoint = Endpoint::local(&state, "fixture").unwrap();
    let lease = state.runtime().unwrap();
    let socket = SocketPath::new(&state, std::path::Path::new("/tmp")).unwrap();
    let listener = socket.listen(&lease).unwrap();
    listener.set_nonblocking(true).unwrap();
    let mut route = json!({"state":state.path(),"boot":endpoint.boot,"identity":endpoint.identity,"pid":std::process::id()});
    if scenario == "pid" {
        route["pid"] = json!(1);
    }
    if scenario == "state" {
        route["identity"]["state"] = json!("not-this-state");
    }
    let mut child = Command::new(env!("CARGO_BIN_EXE_guild"))
        .args(args)
        .arg("--json")
        .env_remove("GUILD_RUNTIME")
        .env_remove("GUILD_SESSION")
        .env_remove("GUILD_SOCKET")
        .env("GUILD_STATE_DIR", state.path())
        .env("GUILD_SERVER_ROUTE", route.to_string())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut original = None;
    while child.try_wait().unwrap().is_none() {
        if Instant::now() > deadline {
            let _ = child.kill();
            let _ = child.wait();
            panic!("CLI did not finish");
        }
        let peer = match listener.accept() {
            Ok(peer) => peer,
            Err(e) if e.kind() == ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(5));
                continue;
            }
            Err(e) => panic!("{e}"),
        };
        peer.stream
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        peer.stream.set_nonblocking(false).unwrap();
        let mut stream = BufReader::new(peer.stream);
        while let Some(bytes) = read_frame(&mut stream).unwrap() {
            let req: Value = serde_json::from_slice(&bytes).unwrap();
            let result = match req["method"].as_str().unwrap() {
                "hello" => {
                    assert!(!matches!(scenario, "pid" | "state"));
                    assert_eq!(req["params"]["expected"], json!(endpoint.identity));
                    let mut welcome = json!({"generation":1,"endpoint":endpoint,"limits":Limits::V1,"capabilities":["future","command.v1"],"extra":42,"methods":["command.runtime","command.execute","command.epoch","command.receipt"]});
                    match scenario {
                        "generation" => welcome["generation"] = json!(2),
                        "boot" => {
                            welcome["endpoint"]["boot"] = json!(guild_session::SessionId::new())
                        }
                        "foreign" => welcome["endpoint"]["identity"]["state"] = json!("foreign"),
                        "subset" => welcome["methods"] = json!(["command.runtime"]),
                        _ => {}
                    }
                    welcome
                }
                "command.runtime" if scenario == "subset" => {
                    json!({"answer":"status","projects":[],"extra":true})
                }
                "command.epoch" if scenario == "drop" => {
                    json!({"epoch":{"boot":endpoint.boot,"serial":guild_session::SessionId::new()},"retry_ms":30000,"admission_ms":30000})
                }
                "command.execute" if scenario == "drop" => {
                    assert!(original.replace(req["params"].clone()).is_none());
                    break;
                }
                "command.receipt" if scenario == "drop" => {
                    assert_eq!(original.as_ref(), Some(&req["params"]));
                    json!({"answer":"done"})
                }
                m => panic!("unexpected method: {m} in {scenario}"),
            };
            write_frame(
                stream.get_mut(),
                &serde_json::to_vec(&json!({"jsonrpc":"2.0","id":req["id"],"result":result}))
                    .unwrap(),
            )
            .unwrap();
        }
    }
    let out = child.wait_with_output().unwrap();
    listener.close().unwrap();
    lease.retire().unwrap();
    out
}

#[test]
fn server_cli_recovers_a_dropped_reply_only_by_receipt() {
    for args in [
        ["workflow", "capabilities"],
        ["terminal", "capabilities"],
        ["workspace", "list"],
    ] {
        let out = invoke(&args, "drop");
        assert!(out.status.success(), "{out:?}");
        assert_eq!(
            serde_json::from_slice::<Value>(&out.stdout).unwrap(),
            json!({"answer":"done"})
        );
    }
}

#[test]
fn server_cli_refuses_stale_endpoints_but_only_disables_missing_methods() {
    let out = invoke(&["status"], "subset");
    assert!(out.status.success(), "{out:?}");
    for scenario in ["state", "pid", "boot", "foreign", "generation", "subset"] {
        let out = invoke(&["workspace", "create", "test"], scenario);
        assert!(!out.status.success());
        let message = String::from_utf8_lossy(&out.stderr);
        assert!(!message.contains("GUILD_SOCKET"), "{message}");
        if scenario == "generation" {
            assert!(message.contains("update Guild on machine"), "{message}");
        }
    }
}

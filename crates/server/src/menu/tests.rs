use super::*;
use guild_session::{
    server::{
        client::Client,
        handshake::Endpoint,
        local::{Mode, StateDirectory},
        socket::SocketPath,
    },
    transport::Stop,
};
use std::io::{BufRead, BufReader};

#[test]
fn a_menu_without_an_interactive_client_cannot_keep_the_endpoint_alive() {
    let dir = tempfile::tempdir_in("/tmp").unwrap();
    let state = StateDirectory::open(dir.path()).unwrap();
    let socket = SocketPath::new(&state, dir.path()).unwrap();
    let runtime = state.runtime().unwrap();
    let endpoint = Endpoint::local(&state, "test").unwrap();
    let (mut server, mut child) = UnixStream::pair().unwrap();
    server.set_read_timeout(Some(POLL)).unwrap();
    child
        .set_read_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    let (tx, calls) = mpsc::sync_channel(1);
    let cancelled = Arc::new(AtomicBool::new(false));
    let stop = cancelled.clone();
    let supervisor = thread::spawn(move || exchange(&mut server, &tx, &stop).unwrap());
    let menu = Menu {
        draining: Arc::default(),
        calls,
        cancelled,
        supervisor: Some(supervisor),
    };
    let boot = endpoint.boot;
    let listener = socket.listen(&runtime).unwrap();
    thread::scope(|scope| {
        let owner = scope.spawn(|| {
            crate::serve_owned(
                listener,
                &state,
                endpoint,
                Duration::from_millis(500),
                None,
                Some(menu),
            )
        });
        writeln!(child, "{}", json!({"op":"open","seq":1,"boot":boot})).unwrap();
        let mut reader = BufReader::new(child);
        let mut reply = String::new();
        reader.read_line(&mut reply).unwrap();
        assert_eq!(
            serde_json::from_str::<Value>(&reply).unwrap()["status"],
            "launch"
        );
        assert_eq!(reader.read_line(&mut reply).unwrap(), 0);
        owner.join().unwrap().unwrap();
    });
    runtime.retire().unwrap();
}

#[test]
fn a_private_menu_launches_once_then_activates_and_rechecks_stop() {
    let dir = tempfile::tempdir_in("/tmp").unwrap();
    let state = StateDirectory::open(dir.path()).unwrap();
    let socket = SocketPath::new(&state, dir.path()).unwrap();
    let runtime = state.runtime().unwrap();
    let writer = state.writer().unwrap();
    let endpoint = Endpoint::local(&state, "test").unwrap();
    let boot = endpoint.boot;
    let identity = endpoint.identity.clone();
    let (mut server, child) = UnixStream::pair().unwrap();
    server.set_read_timeout(Some(POLL)).unwrap();
    child
        .set_read_timeout(Some(Duration::from_secs(4)))
        .unwrap();
    let (tx, calls) = mpsc::sync_channel(1);
    let cancelled = Arc::new(AtomicBool::new(false));
    let stop = cancelled.clone();
    let supervisor = thread::spawn(move || exchange(&mut server, &tx, &stop).unwrap());
    let menu = Menu {
        draining: Arc::default(),
        calls,
        cancelled,
        supervisor: Some(supervisor),
    };
    thread::scope(|scope| {
        let listener = socket.listen(&runtime).unwrap();
        let state = &state;
        let owner = scope.spawn(move || {
            crate::serve_owned(
                listener,
                state,
                endpoint,
                Duration::from_secs(3),
                None,
                Some(menu),
            )
        });
        let mut link = BufReader::new(child);
        let mut seq = 0;
        let mut call = |mut action: Value| {
            seq += 1;
            action["seq"] = json!(seq);
            if action.get("boot").is_none() {
                action["boot"] = json!(boot);
            }
            writeln!(link.get_mut(), "{action}").unwrap();
            let mut line = String::new();
            link.read_line(&mut line).unwrap();
            serde_json::from_str::<Value>(&line).unwrap()
        };
        assert_eq!(
            call(json!({"op":"open","boot":Uuid::new_v4()}))["status"],
            "gone"
        );
        let empty = call(json!({"op":"work"}));
        assert_eq!(empty["rows"], json!([]));
        let launch = call(json!({"op":"open"}));
        assert_eq!(launch["status"], "launch");
        assert_eq!(call(json!({"op":"open"}))["status"], "busy");
        let ticket = serde_json::from_value(launch["token"].clone()).unwrap();
        let attach = |id| {
            Client::connect_only(
                &socket,
                &identity,
                writer.generation(),
                Stop::new().unwrap(),
                Some(id),
                Some(ticket),
            )
        };
        assert!(attach(Uuid::new_v4()).is_err());
        let mut client = attach(boot).unwrap();
        assert_eq!(writer.mode().unwrap(), Mode::Standalone);
        assert_eq!(client.activation(None).unwrap().unwrap().token, ticket);
        assert!(client.activation(Some(ticket)).unwrap().is_none());
        let front = call(json!({"op":"open"}));
        assert_eq!(front["status"], "activate");
        let token = client.activation(None).unwrap().unwrap().token;
        assert_eq!(front["token"], json!(token));
        client.activation(Some(token)).unwrap();
        assert_eq!(
            call(json!({"op":"check","token":token}))["status"],
            "opened"
        );
        let terminal = client.open(&serde_json::from_value(json!({"program":"/bin/sh","args":["-c","while read -r line; do :; done"],"name":"Shell","cwd":dir.path(),"geometry":[40,10]})).unwrap()).unwrap();
        let changed = call(json!({"op":"stop","revision":empty["revision"]}));
        assert_eq!(changed["status"], "changed");
        assert_eq!(changed["rows"].as_array().unwrap().len(), 1);
        assert_eq!(client.work().unwrap().affected_work.len(), 1);
        client.baseline(terminal, &mut Default::default()).unwrap();
        client.paste(terminal, b"hello\r").unwrap();
        let changed = call(json!({"op":"stop","revision":changed["revision"]}));
        assert_eq!(changed["status"], "changed");
        client.paste(terminal, &vec![b'x'; 32 * 1024]).unwrap();
        let changed = call(json!({"op":"stop","revision":changed["revision"]}));
        assert_eq!(changed["status"], "changed");
        drop(client);
        assert!(attach(boot).is_err());
        assert_eq!(
            call(json!({"op":"stop","revision":changed["revision"]}))["status"],
            "stopping"
        );
        owner.join().unwrap().unwrap();
    });
    runtime.retire().unwrap();
}

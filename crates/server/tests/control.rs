use guild_server::serve;
use guild_session::server::{
    handshake::{Endpoint, Identity},
    local::StateDirectory,
    screen::{Frame, Item, Projection, Screen, Width},
    socket::SocketPath,
    wire::{read_frame, write_frame},
};
use serde_json::{Value, json};
use std::{
    io::{BufReader, Write},
    os::unix::net::UnixStream,
    sync::mpsc,
    time::Duration,
};
use uuid::Uuid;

const GRACE: Duration = Duration::from_millis(500);

#[test]
fn common_api_generation_refusal_names_the_machine() {
    with_server(|_, socket, _| {
        let mut client = connect(socket);
        let error = call(
            &mut client,
            1,
            "hello",
            json!({"build":"future","generations":[2]}),
        );
        assert_eq!(error["error"]["message"], "update Guild on machine Fixture");
    });
}

#[test]
fn dock_run_retains_detached_exit_and_loss_of_rerun_reply_does_not_launch_twice() {
    with_server(|state, socket, _| {
        let writer = state.writer().unwrap();
        let mut desktop = connect(socket);
        let boot = panel_hello(&mut desktop);
        let attached = desktop_attachment(&mut desktop, writer.generation());
        let project_a = state.path().join("project-a");
        let project_b = state.path().join("project-b");
        std::fs::create_dir(&project_a).unwrap();
        std::fs::create_dir(&project_b).unwrap();
        let make_run = |cwd: &std::path::Path| {
            let terminal = json!({"session": Uuid::new_v4(), "generation": Uuid::new_v4()});
            json!({
                "attachment": attached["attachment"], "boot": boot,
                "terminal": terminal, "operation": operation(&attached), "kind": "run",
                "command": {"name":"same", "session": terminal["session"], "program":"/bin/sh",
                    "args":["-c", "printf '%s:%s\\n' \"${PWD##*/}\" \"$GLD_FIXTURE\" >> starts; while [ ! -e release ]; do /bin/sleep .02; done; printf 'last-line\\n'; exit 37"],
                    "cwd":cwd, "geometry":[80,24]}, "env":{"GLD_FIXTURE":"own-env"}
            })
        };
        let a = make_run(&project_a);
        let b = make_run(&project_b);
        for launch in [&a, &b] {
            assert_eq!(
                result(call(&mut desktop, 3, "terminal.panel.open", launch.clone()))["terminal"],
                launch["terminal"]
            );
        }
        wait_for_file(&project_a.join("starts"));
        wait_for_file(&project_b.join("starts"));
        result(call(&mut desktop, 4, "desktop.detach", json!({})));
        drop(desktop);
        let mut cli = connect(socket);
        common_hello(&mut cli);
        let agents = result(call(
            &mut cli,
            2,
            "command.runtime",
            json!({"origin":{"boot":boot}, "command":{"command":"agent_list"}}),
        ));
        assert_eq!(
            agents["agents"],
            json!([]),
            "private Run PTYs are not agent sessions"
        );
        std::fs::write(project_a.join("release"), []).unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(3);
        loop {
            let inventory = result(call(&mut cli, 3, "session.list", json!({})));
            if inventory["sessions"]
                .as_array()
                .unwrap()
                .iter()
                .any(|entry| entry["terminal"] == a["terminal"] && entry["running"] == false)
            {
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "Run did not finish while detached"
            );
            std::thread::sleep(Duration::from_millis(5));
        }

        let mut desktop = connect(socket);
        assert_eq!(panel_hello(&mut desktop), boot);
        let attached = desktop_attachment(&mut desktop, writer.generation());
        let make_target = |launch: &Value| json!({"attachment": attached["attachment"], "boot":boot, "terminal":launch["terminal"]});
        let a_target = make_target(&a);
        let b_target = make_target(&b);
        let mut premature = make_run(&project_b);
        premature["attachment"] = attached["attachment"].clone();
        premature["operation"] = operation(&attached);
        premature["terminal"]["session"] = b["terminal"]["session"].clone();
        premature["command"]["session"] = b["terminal"]["session"].clone();
        premature["previous"] = b["terminal"].clone();
        assert!(
            call(&mut desktop, 5, "terminal.panel.open", premature)
                .get("error")
                .is_some()
        );
        let mut stop = b_target.clone();
        stop["operation"] = operation(&attached);
        result(call(&mut desktop, 6, "terminal.panel.stop", stop));
        wait_for_panel_state(&mut desktop, &b_target, json!({"state":"stopped"}));
        wait_for_panel_state(
            &mut desktop,
            &a_target,
            json!({"state":"finished","code":37}),
        );
        wait_for_screen(&mut desktop, &a_target, "last-line");
        assert_eq!(
            std::fs::read_to_string(project_a.join("starts")).unwrap(),
            "project-a:own-env\n"
        );
        assert_eq!(
            std::fs::read_to_string(project_b.join("starts")).unwrap(),
            "project-b:own-env\n"
        );

        let mut rerun = a;
        rerun["attachment"] = attached["attachment"].clone();
        rerun["operation"] = operation(&attached);
        rerun["previous"] = rerun["terminal"].clone();
        rerun["terminal"]["generation"] = json!(Uuid::new_v4());
        write_frame(
            desktop.get_mut(),
            &serde_json::to_vec(
                &json!({"jsonrpc":"2.0","id":11,"method":"terminal.panel.open","params":rerun}),
            )
            .unwrap(),
        )
        .unwrap();
        let until = std::time::Instant::now() + Duration::from_secs(3);
        while std::fs::read_to_string(project_a.join("starts"))
            .unwrap()
            .lines()
            .count()
            < 2
        {
            assert!(std::time::Instant::now() < until, "rerun did not start");
            std::thread::sleep(Duration::from_millis(5));
        }
        drop(desktop);
        let mut desktop = connect(socket);
        assert_eq!(panel_hello(&mut desktop), boot);
        let attached = desktop_attachment(&mut desktop, writer.generation());
        rerun["attachment"] = attached["attachment"].clone();
        let target =
            json!({"attachment":attached["attachment"], "boot":boot, "terminal":rerun["terminal"]});
        wait_for_panel_state(&mut desktop, &target, json!({"state":"finished","code":37}));
        assert_eq!(
            result(call(&mut desktop, 12, "terminal.panel.open", rerun.clone()))["terminal"],
            rerun["terminal"]
        );
        wait_for_screen(&mut desktop, &target, "last-line");
        assert_eq!(
            std::fs::read_to_string(project_a.join("starts")).unwrap(),
            "project-a:own-env\nproject-a:own-env\n"
        );
    });
}

#[test]
fn dock_run_accepts_a_long_shell_line_and_bounds_oversize_launches() {
    with_server(|state, socket, _| {
        let writer = state.writer().unwrap();
        let mut desktop = connect(socket);
        let boot = panel_hello(&mut desktop);
        let attached = desktop_attachment(&mut desktop, writer.generation());
        let launch = |len: usize| {
            let terminal = json!({"session": Uuid::new_v4(), "generation": Uuid::new_v4()});
            json!({"attachment":attached["attachment"], "boot":boot, "terminal":terminal,
                "operation":operation(&attached), "kind":"run", "command":{
                    "name":"Run", "session":terminal["session"], "program":"/bin/sh",
                    "args":["-l", "-c", format!("printf 'long-run\\n'\n#{}", "x".repeat(len))],
                    "cwd":state.path(), "geometry":[80,24]}, "env":{}})
        };
        let long = launch(8193);
        result(call(&mut desktop, 3, "terminal.panel.open", long.clone()));
        wait_for_screen(&mut desktop, &long, "long-run");
        let refused = call(&mut desktop, 4, "terminal.panel.open", launch(128 * 1024));
        assert_eq!(
            refused["error"]["message"],
            "Run command exceeds the server limit of 65536 bytes"
        );
    });
}

#[test]
fn dock_close_of_a_live_run_retires_its_supervised_generation() {
    with_server(|state, socket, _| {
        let writer = state.writer().unwrap();
        let mut desktop = connect(socket);
        let boot = panel_hello(&mut desktop);
        let attached = desktop_attachment(&mut desktop, writer.generation());
        let terminal = json!({"session": Uuid::new_v4(), "generation": Uuid::new_v4()});
        let script = state.path().join("same");
        std::fs::write(
            &script,
            "trap 'exit 99' HUP INT TERM\nprintf 'live-run\\n'\nwhile :; do /bin/sleep .1; done\n",
        )
        .unwrap();
        let launch = json!({"attachment":attached["attachment"], "boot":boot, "terminal":terminal,
            "operation":operation(&attached), "kind":"run", "command":{
                "name":"Run", "session":terminal["session"], "program":"/bin/sh",
                "args":["-l", "-c", "/bin/sh ./same"], "cwd":state.path(), "geometry":[80,24]}, "env":{}});
        result(call(&mut desktop, 3, "terminal.panel.open", launch.clone()));
        wait_for_screen(&mut desktop, &launch, "live-run");
        result(call(
            &mut desktop,
            4,
            "terminal.close",
            json!({"attachment":attached["attachment"], "terminal":terminal, "operation":operation(&attached)}),
        ));
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        loop {
            let inventory = result(call(&mut desktop, 5, "session.list", json!({})));
            let Some(entry) = inventory["sessions"]
                .as_array()
                .unwrap()
                .iter()
                .find(|entry| entry["terminal"] == terminal)
            else {
                break;
            };
            assert_ne!(
                entry["cleanup_unverified"], true,
                "live Run cleanup became unverified"
            );
            assert!(
                std::time::Instant::now() < deadline,
                "live Run generation did not retire"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
    });
}

#[test]
fn dock_shell_launch_refuses_a_missing_directory_and_close_is_exact() {
    with_server(|state, socket, _| {
        let writer = state.writer().unwrap();
        let mut desktop = connect(socket);
        let boot = panel_hello(&mut desktop);
        let attached = desktop_attachment(&mut desktop, writer.generation());
        let shell = |cwd: &std::path::Path| {
            let terminal = json!({"session":Uuid::new_v4(), "generation":Uuid::new_v4()});
            json!({"attachment":attached["attachment"], "boot":boot, "terminal":terminal,
                "operation":operation(&attached), "kind":"shell", "command":{"name":"Shell",
                    "session":terminal["session"], "program":"/bin/sh", "args":["-c",
                    "test -z \"$GUILD_SESSION$GUILD_SERVER_ROUTE$GUILD_SOCKET\" && printf 'no-caller\\n'; exec /bin/cat"],
                    "cwd":cwd, "geometry":[80,24]}})
        };
        let missing = shell(&state.path().join("missing"));
        assert!(
            call(&mut desktop, 3, "terminal.panel.open", missing)
                .get("error")
                .is_some()
        );
        let a = shell(state.path());
        let b = shell(state.path());
        for launch in [&a, &b] {
            result(call(&mut desktop, 3, "terminal.panel.open", launch.clone()));
        }
        let a_close = json!({"attachment":attached["attachment"], "terminal":a["terminal"], "operation":operation(&attached)});
        result(call(&mut desktop, 4, "terminal.close", a_close));
        let deadline = std::time::Instant::now() + Duration::from_secs(3);
        loop {
            let inventory = result(call(&mut desktop, 4, "session.list", json!({})));
            if !inventory["sessions"]
                .as_array()
                .unwrap()
                .iter()
                .any(|entry| entry["terminal"] == a["terminal"])
            {
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "the selected shell was not reaped"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
        let b_target = json!({"attachment":attached["attachment"], "terminal":b["terminal"]});
        wait_for_screen(&mut desktop, &b_target, "no-caller");
        let mut input = b_target.clone();
        input["operation"] = operation(&attached);
        input["bytes"] = json!("c3RpbGwtYWxpdmUK");
        assert_eq!(
            result(call(&mut desktop, 5, "terminal.input", input))["accepted"],
            true
        );
        wait_for_screen(&mut desktop, &b_target, "still-alive");
    });
}

fn panel_hello(desktop: &mut BufReader<UnixStream>) -> Value {
    result(call(
        desktop,
        1,
        "hello",
        json!({"generations":[1], "build":"fixture", "capabilities":["terminal.panel.v1"]}),
    ))["endpoint"]["boot"]
        .clone()
}

fn wait_for_panel_state(desktop: &mut BufReader<UnixStream>, target: &Value, expected: Value) {
    let until = std::time::Instant::now() + Duration::from_secs(3);
    loop {
        let status = result(call(desktop, 6, "terminal.panel.status", target.clone()));
        if status == expected {
            return;
        }
        assert!(
            std::time::Instant::now() < until,
            "expected {expected}; got {status}"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn common_hello(client: &mut BufReader<UnixStream>) -> Value {
    result(call(
        client,
        1,
        "hello",
        json!({"generations":[1],"build":"fixture","capabilities":["session.lifecycle.v1","command.v1","future"]}),
    ))
}

#[test]
fn common_api_reconnects_at_each_retained_change_or_takes_a_baseline() {
    with_server(|state, socket, _| {
        let writer = state.writer().unwrap();
        let mut desktop = connect(socket);
        common_hello(&mut desktop);
        let attached = desktop_attachment(&mut desktop, writer.generation());
        let next = |cursor: Value| {
            let mut observer = connect(socket);
            common_hello(&mut observer);
            result(call(
                &mut observer,
                2,
                "session.subscribe",
                json!({"cursor":cursor,"extra":true}),
            ))
        };
        let empty = next(Value::Null);
        assert_eq!(empty["inventory"]["sessions"], json!([]));
        let a = fixture_shell(&mut desktop, &attached, state.path(), "exec /bin/cat");
        let b = fixture_shell(&mut desktop, &attached, state.path(), "exec /bin/cat");
        let first = next(empty["cursor"].clone());
        assert_eq!(first["base"], empty["cursor"]);
        let rows = &first["inventory"]["sessions"];
        assert_eq!(rows.as_array().unwrap().len(), 1);
        assert_eq!(rows[0]["terminal"], a);
        assert_eq!(rows[0]["worktree"], json!(state.path()));
        let second = next(first["cursor"].clone());
        assert_eq!(second["inventory"]["sessions"][1]["terminal"], b);
        assert!(next(second["cursor"].clone()).is_null());
        for (boot, sequence) in [
            (json!(Uuid::new_v4()), 0),
            (second["cursor"]["boot"].clone(), 9999),
        ] {
            let reset = next(json!({"boot":boot,"sequence":sequence}));
            assert!(reset["base"].is_null());
            assert_eq!(reset["cursor"], second["cursor"]);
        }
    });
}

#[test]
fn common_api_detached_runtime_checks_the_actual_launch() {
    with_server(|state, socket, _| {
        let writer = state.writer().unwrap();
        let mut desktop = connect(socket);
        let welcome = common_hello(&mut desktop);
        let attached = desktop_attachment(&mut desktop, writer.generation());
        let shell = fixture_shell(
            &mut desktop,
            &attached,
            state.path(),
            r#"test -z "$GUILD_SOCKET$GUILD_RUNTIME$GUILD_HOOK_SOCKET" && printf '%s' "$GUILD_SERVER_ROUTE" > route; exec /bin/cat"#,
        );
        let file = state.path().join("route");
        wait_for_file(&file);
        let route: Value =
            serde_json::from_slice(&std::fs::read(file).unwrap()).expect("shell has its own route");
        assert_eq!(route["terminal"], shell);
        assert_eq!(route["boot"], welcome["endpoint"]["boot"]);
        result(call(&mut desktop, 4, "desktop.detach", json!({})));
        let mut cli = connect(socket);
        common_hello(&mut cli);
        let params = json!({"origin":route,"command":{"command":"agent_list"}});
        let answer = result(call(&mut cli, 2, "command.runtime", params.clone()));
        assert_eq!(answer["agents"][0]["session"], shell["session"]);
        assert_eq!(answer["agents"][0]["task"], false);
        for field in ["boot", "proof", "runtime"] {
            let mut wrong = params.clone();
            wrong["origin"][field] = json!(Uuid::new_v4());
            assert_eq!(
                call(&mut cli, 3, "command.runtime", wrong)["error"]["code"],
                -32002
            );
        }
    });
}

#[test]
fn common_api_runtime_reads_survive_restore_before_the_first_command_pull() {
    with_server(|state, socket, _| {
        let writer = state.writer().unwrap();
        let mut desktop = connect(socket);
        let boot = common_hello(&mut desktop)["endpoint"]["boot"].clone();
        let attached = desktop_attachment(&mut desktop, writer.generation());
        let shell = fixture_shell(&mut desktop, &attached, state.path(), "exit 0");
        let until = std::time::Instant::now() + Duration::from_secs(4);
        while result(call(&mut desktop, 4, "session.list", json!({})))["sessions"][0]["running"]
            != false
        {
            assert!(std::time::Instant::now() < until, "PTY did not report exit");
        }
        let mut cli = connect(socket);
        common_hello(&mut cli);
        let origin = json!({"boot":boot});
        let query = |name: &str| json!({"origin":origin,"command":{"command":name}});
        let [status, agents] = ["status", "agent_list"]
            .map(|name| result(call(&mut cli, 2, "command.runtime", query(name))));
        assert_eq!(status["answer"], "status");
        assert_eq!(status["projects"], json!([]));
        assert_eq!(status["terminal_backend"]["boot"], boot);
        assert_eq!(agents["answer"], "agents");
        assert_eq!(agents["agents"][0]["session"], shell["session"]);
        assert_eq!(agents["agents"][0]["exited"], true);
        assert_eq!(agents["agents"][0]["open"], true);

        let epoch = result(call(&mut cli, 3, "command.epoch", json!({"origin":origin})));
        let mutation = json!({"origin":origin,"operation":operation(&epoch),"command":{"command":"workspace_create","name":"new","select":false}});
        assert_eq!(
            call(&mut cli, 4, "command.execute", mutation.clone())["error"]["message"],
            "WindowRequired"
        );
        let proof = json!({"attachment":attached["attachment"],"boot":boot});
        assert!(result(call(&mut desktop, 5, "desktop.command", proof.clone())).is_null());
        assert_eq!(
            result(call(&mut cli, 6, "command.execute", mutation.clone()))["pending"],
            true
        );
        assert_eq!(
            result(call(&mut desktop, 7, "desktop.command", proof))["operation"],
            mutation["operation"]
        );
    });
}

#[test]
fn common_api_runtime_reads_recheck_the_window_after_routing_without_replacing_receipts() {
    with_server(|state, socket, _| {
        let writer = state.writer().unwrap();
        let mut cli = connect(socket);
        let boot = common_hello(&mut cli)["endpoint"]["boot"].clone();
        let origin = json!({"boot":boot});
        let epoch = result(call(&mut cli, 2, "command.epoch", json!({"origin":origin})));
        let queries = ["status", "agent_list"]
            .map(|name| json!({"origin":origin,"command":{"command":name}}));
        let expected = queries
            .clone()
            .map(|q| result(call(&mut cli, 3, "command.runtime", q)));
        let mut desktop = connect(socket);
        common_hello(&mut desktop);
        let attached = desktop_attachment(&mut desktop, writer.generation());
        let proof = json!({"attachment":attached["attachment"],"boot":boot});
        assert!(result(call(&mut desktop, 4, "desktop.command", proof.clone())).is_null());
        let requests = || {
            queries.clone().map(|mut q| {
                q["operation"] = operation(&epoch);
                q
            })
        };
        let admitted = requests();
        for request in &admitted {
            assert_eq!(
                result(call(&mut cli, 5, "command.execute", request.clone()))["pending"],
                true
            );
            let deed = result(call(&mut desktop, 6, "desktop.command", proof.clone()));
            assert_eq!(deed["operation"], request["operation"]);
            assert_eq!(deed["command"], request["command"]);
        }
        let answer = json!({"answer":"status","projects":[]});
        let mut settle = proof;
        settle["operation"] = admitted[0]["operation"].clone();
        settle["answer"] = answer.clone();
        assert_eq!(
            result(call(&mut desktop, 7, "desktop.settle", settle)),
            true
        );
        for query in &queries {
            assert!(result(call(&mut cli, 8, "command.runtime", query.clone())).is_null());
        }
        result(call(&mut desktop, 9, "desktop.detach", json!({})));
        let execute =
            |cli: &mut BufReader<UnixStream>, request| call(cli, 10, "command.execute", request);
        assert_eq!(result(execute(&mut cli, admitted[0].clone())), answer);
        assert_eq!(
            result(execute(&mut cli, admitted[1].clone())),
            json!({"pending":true})
        );
        let mut conflict = admitted[1].clone();
        conflict["command"] = queries[0]["command"].clone();
        assert_eq!(execute(&mut cli, conflict)["error"]["code"], -32007);
        let fresh = requests();
        assert_eq!(
            call(&mut cli, 11, "command.receipt", fresh[0].clone())["error"]["code"],
            -32006
        );
        let detached = fresh.clone().map(|q| result(execute(&mut cli, q)));
        assert_eq!(detached, expected);
        let receipts = fresh
            .clone()
            .map(|q| call(&mut cli, 11, "command.receipt", q));

        drop(writer);
        let replacement = state.writer().unwrap();
        let mut desktop = connect(socket);
        common_hello(&mut desktop);
        let attached = desktop_attachment(&mut desktop, replacement.generation());
        assert_eq!(
            execute(&mut cli, admitted[1].clone())["error"]["code"],
            -32006
        );
        assert_eq!(requests().map(|q| result(execute(&mut cli, q))), expected);
        let proof = json!({"attachment":attached["attachment"],"boot":boot});
        assert!(result(call(&mut desktop, 12, "desktop.command", proof.clone())).is_null());

        let conflicts = fresh.clone().map(|mut request| {
            request["command"] =
                json!({"command":"workspace_create","name":"substituted","select":false});
            execute(&mut cli, request)["error"]["code"].clone()
        });
        let replay = fresh.map(|request| execute(&mut cli, request));
        assert_eq!(
            receipts.each_ref().map(|r| &r["result"]),
            detached.each_ref(),
            "{receipts:?}; conflicts: {conflicts:?}; replay: {replay:?}"
        );
        assert_eq!(conflicts, [json!(-32007), json!(-32007)]);
        assert_eq!(replay.map(result), detached);
        assert!(result(call(&mut desktop, 13, "desktop.command", proof)).is_null());
    });
}

#[test]
fn common_api_only_the_original_parent_can_supply_the_review_observer_route() {
    with_server(|state, socket, _| {
        let writer = state.writer().unwrap();
        let mut desktop = connect(socket);
        let welcome = result(call(
            &mut desktop,
            1,
            "hello",
            json!({"build":"fixture","generations":[1],"capabilities":["agent.runtime.v1","command.v1"]}),
        ));
        let attached = desktop_attachment(&mut desktop, writer.generation());
        let session = Uuid::new_v4();
        let workspace = Uuid::new_v4();
        result(call(
            &mut desktop,
            3,
            "agent.open",
            json!({
                "attachment":attached["attachment"],"operation":operation(&attached),
                "command":{"name":"Claude","session":session,"program":"/bin/sh","cwd":state.path(),"geometry":[40,10],"args":["-c",r#"printf '%s' "$GUILD_SERVER_ROUTE" > tmp && mv tmp route; exec /bin/cat"#]},
                "agent":{"harness":"claude","conversation":session,"workspace":workspace,"resume":false},
                "record":{"workspace":workspace,"project":Uuid::new_v4(),"task":false,"had_turn":false}
            }),
        ));
        let file = state.path().join("route");
        wait_for_file(&file);
        let route: Value = serde_json::from_slice(&std::fs::read(file).unwrap()).unwrap();
        assert_eq!(
            post_hook(
                &socket.path().with_extension("hook"),
                &json!({"guild_session":session,"guild_runtime":route["runtime"],"session_id":session,"hook_event_name":"SessionStart"})
            ),
            204
        );
        let proof = json!({"attachment":attached["attachment"],"boot":welcome["endpoint"]["boot"]});
        assert!(result(call(&mut desktop, 4, "desktop.command", proof.clone())).is_null());
        let mut cli = connect(socket);
        common_hello(&mut cli);
        let epoch = result(call(&mut cli, 2, "command.epoch", json!({"origin":route})));
        let mut request = json!({"origin":route,"operation":operation(&epoch),"command":{"command":"workflow","caller":Uuid::new_v4(),"request":{"operation":"review","run":Uuid::new_v4(),"spec":{"version":1,"request_id":"first","expected_revision":1,"step":"review","package":"/fixture","scope":"test","allowance":1}}}});
        assert_eq!(
            call(&mut cli, 3, "command.execute", request.clone())["error"]["code"],
            -32002
        );
        request["command"]["caller"] = json!(session);
        for _ in 0..2 {
            assert_eq!(
                result(call(&mut cli, 4, "command.execute", request.clone()))["pending"],
                true
            );
        }
        let deed = result(call(&mut desktop, 5, "desktop.command", proof.clone()));
        assert_eq!(deed["review_route"], route);
        assert!(result(call(&mut desktop, 6, "desktop.command", proof)).is_null());
    });
}

#[test]
fn common_api_keeps_each_transition_in_a_single_pty_read() {
    with_server(|state, socket, _| {
        let writer = state.writer().unwrap();
        let mut desktop = connect(socket);
        result(call(
            &mut desktop,
            1,
            "hello",
            json!({"build":"fixture","generations":[1],"capabilities":["agent.runtime.v1","command.v1","session.lifecycle.v1"]}),
        ));
        let attached = desktop_attachment(&mut desktop, writer.generation());
        let session = Uuid::new_v4();
        let workspace = Uuid::new_v4();
        let project = Uuid::new_v4();
        result(call(
            &mut desktop,
            3,
            "agent.open",
            json!({
                "attachment":attached["attachment"],"operation":operation(&attached),
                "command":{"name":"Claude","session":session,"program":"/bin/sh","cwd":state.path(),"geometry":[40,10],"args":["-c",r#"printf '%s' "$GUILD_SERVER_ROUTE" > tmp && mv tmp route; while [ ! -f go ]; do sleep .01; done; printf '\033]7501;state=working\007\033]7501;state=done\007'; exec /bin/cat"#]},
                "agent":{"harness":"claude","conversation":session,"workspace":workspace,"resume":false},
                "record":{"workspace":workspace,"project":project,"task":true,"had_turn":false}
            }),
        ));
        let file = state.path().join("route");
        wait_for_file(&file);
        let route: Value = serde_json::from_slice(&std::fs::read(file).unwrap()).unwrap();
        let params = json!({"origin":route,"command":{"command":"agent_list"}});
        assert_eq!(
            call(&mut desktop, 4, "command.runtime", params.clone())["error"]["code"],
            -32002
        );
        assert_eq!(
            post_hook(
                &socket.path().with_extension("hook"),
                &json!({"guild_session":session,"guild_runtime":route["runtime"],"session_id":session,"hook_event_name":"SessionStart"})
            ),
            204
        );
        let cut = result(call(&mut desktop, 5, "session.subscribe", json!({})));
        assert_eq!(cut["inventory"]["sessions"][0]["project"], json!(project));
        std::fs::write(state.path().join("go"), []).unwrap();
        let mut cursor = cut["cursor"].clone();
        for expected in ["working", "done"] {
            let until = std::time::Instant::now() + Duration::from_secs(2);
            loop {
                let next = result(call(
                    &mut desktop,
                    6,
                    "session.subscribe",
                    json!({"cursor":cursor}),
                ));
                assert!(std::time::Instant::now() < until);
                if !next.is_null() {
                    assert_eq!(next["agents"]["agents"][0]["status"], expected);
                    cursor = next["cursor"].clone();
                    break;
                }
            }
        }
        result(call(&mut desktop, 7, "desktop.detach", json!({})));
        let mut cli = connect(socket);
        common_hello(&mut cli);
        assert_eq!(
            result(call(&mut cli, 8, "command.runtime", params))["agents"][0]["task"],
            true
        );
    });
}

#[test]
fn common_api_parallel_reads_leave_space_for_window_mutations() {
    with_server(|state, socket, _| {
        let writer = state.writer().unwrap();
        let mut desktop = connect(socket);
        let welcome = common_hello(&mut desktop);
        let attached = desktop_attachment(&mut desktop, writer.generation());
        let boot = &welcome["endpoint"]["boot"];
        result(call(
            &mut desktop,
            3,
            "desktop.command",
            json!({"attachment":attached["attachment"],"boot":boot}),
        ));
        let mut cli = connect(socket);
        common_hello(&mut cli);
        let epoch = result(call(
            &mut cli,
            2,
            "command.epoch",
            json!({"origin":{"boot":boot}}),
        ));
        for cmd in [
            "status",
            "agent_list",
            "status",
            "agent_list",
            "workspace_create",
        ] {
            let command = if cmd == "workspace_create" {
                json!({"command":cmd,"name":"reserved","select":false})
            } else {
                json!({"command":cmd})
            };
            let request =
                json!({"origin":{"boot":boot},"operation":operation(&epoch),"command":command});
            let answer = call(&mut cli, 3, "command.execute", request);
            assert_eq!(answer["result"]["pending"], true, "{cmd}: {answer}");
        }
    });
}

#[test]
fn common_api_resolves_the_original_writer_before_requiring_a_window() {
    with_server(|state, socket, _| {
        let mut cli = connect(socket);
        let endpoint = common_hello(&mut cli)["endpoint"].clone();
        let origin = json!({"boot":endpoint["boot"]});
        let epoch = result(call(&mut cli, 2, "command.epoch", json!({"origin":origin})));
        assert_eq!(epoch["retry_ms"], 30000);
        let request = json!({"origin":origin,"operation":operation(&epoch),"command":{"command":"workspace_create","name":"team","icon":null,"select":false}});
        let ask = |cli: &mut BufReader<UnixStream>, params: &Value| {
            call(cli, 3, "command.execute", params.clone())
        };
        assert_eq!(
            ask(&mut cli, &request)["error"]["message"],
            "WindowRequired"
        );
        let attach = |writer| {
            let mut desktop = connect(socket);
            common_hello(&mut desktop);
            let a = desktop_attachment(&mut desktop, writer);
            let proof = json!({"attachment":a["attachment"],"boot":endpoint["boot"]});
            assert!(result(call(&mut desktop, 3, "desktop.command", proof.clone())).is_null());
            (desktop, proof, a)
        };
        let writer = state.writer().unwrap();
        let (mut desktop, proof, session) = attach(writer.generation());
        let before = result(call(
            &mut desktop,
            4,
            "server.work",
            json!({"attachment":proof["attachment"]}),
        ));
        assert_eq!(result(ask(&mut cli, &request)), json!({"pending":true}));
        let stop = call(
            &mut desktop,
            5,
            "server.stop",
            json!({"boot":endpoint["boot"],"attachment":proof["attachment"],"inventory_revision":before["inventory_revision"],"operation":operation(&session)}),
        );
        assert_eq!(stop["error"]["code"], -32010);
        let pull = |desktop: &mut BufReader<UnixStream>, proof: &Value| {
            result(call(desktop, 6, "desktop.command", proof.clone()))
        };
        let deed = pull(&mut desktop, &proof);
        assert_eq!(deed["operation"], request["operation"]);
        assert_eq!(deed["command"], request["command"]);
        assert!(pull(&mut desktop, &proof).is_null());
        let mut conflict = request.clone();
        conflict["command"]["name"] = json!("other");
        assert_eq!(ask(&mut cli, &conflict)["error"]["code"], -32007);
        result(call(&mut desktop, 7, "desktop.detach", json!({})));
        assert_eq!(result(ask(&mut cli, &request)), json!({"pending":true}));
        let (mut desktop, proof, _) = attach(writer.generation());
        let mut settle = proof.clone();
        settle["operation"] = request["operation"].clone();
        settle["answer"] = json!({"answer":"done"});
        for _ in 0..2 {
            assert_eq!(
                result(call(&mut desktop, 8, "desktop.settle", settle.clone())),
                true
            );
        }
        assert_eq!(result(ask(&mut cli, &request)), json!({"answer":"done"}));
        let mut lost = request.clone();
        lost["operation"] = operation(&epoch);
        result(ask(&mut cli, &lost));
        assert_eq!(pull(&mut desktop, &proof)["operation"], lost["operation"]);
        drop(desktop);
        drop(writer);
        let new_writer = state.writer().unwrap();
        let (mut replacement, new_proof, _) = attach(new_writer.generation());
        assert_eq!(ask(&mut cli, &lost)["error"]["code"], -32006);
        assert!(pull(&mut replacement, &new_proof).is_null());
        assert_eq!(result(ask(&mut cli, &request)), json!({"answer":"done"}));
        drop(replacement);
        drop(new_writer);
        let mut wrong = lost;
        wrong["operation"]["epoch"]["boot"] = json!(Uuid::new_v4());
        assert_eq!(ask(&mut cli, &wrong)["error"]["code"], -32006);
    });
}

#[test]
fn common_api_task_prompt_and_observed_send_are_each_delivered_once() {
    task_prompt_and_send(false);
}

#[test]
fn wrapped_task_prompt_and_observed_send_are_each_delivered_once() {
    task_prompt_and_send(true);
}

fn task_prompt_and_send(wrapped: bool) {
    with_server(|state, socket, _| {
        let writer = state.writer().unwrap();
        let mut desktop = connect(socket);
        let welcome = result(call(
            &mut desktop,
            1,
            "hello",
            json!({"build":"fixture","generations":[1],"capabilities":["agent.runtime.v1","command.v1","agent.launch-policy.v1"]}),
        ));
        let attached = desktop_attachment(&mut desktop, writer.generation());
        let session = Uuid::new_v4();
        let workspace = Uuid::new_v4();
        let script = r#"stty -echo; printf '%s' "$1" >> launched; printf '%s' "$GUILD_RUNTIME" > tmp; mv tmp runtime; printf '\033[?2004h\033]7501;state=working\007\033]7501;state=done\007'; while IFS= read -r line; do printf '%s' "$line" >> sent; printf '\033]7501;state=working\007\033]7501;state=blocked:kind=permission\007'; done"#;
        let mut start = json!({"attachment":attached["attachment"],"operation":operation(&attached),
            "command":{"name":"Claude","session":session,"program":"/bin/sh","cwd":state.path(),"geometry":[40,10],"args":["-c",script]},
            "agent":{"harness":"claude","conversation":session,"workspace":workspace,"resume":false},
            "record":{"workspace":workspace,"project":Uuid::new_v4(),"task":true,"had_turn":false},"prompt":"--literal λ $HOME"});
        if wrapped {
            use std::os::unix::fs::PermissionsExt as _;
            let bin = state.path().join("harness bin");
            std::fs::create_dir(&bin).unwrap();
            let fixture = bin.join("claude");
            let wrapper = bin.join("wrapper");
            std::fs::write(
                &wrapper,
                "#!/bin/sh\n[ \"$1\" = --warm ] && exit 0\n[ \"$1\" = claude ] || exit 29\nexec \"$@\"\n",
            )
            .unwrap();
            std::fs::set_permissions(&wrapper, std::fs::Permissions::from_mode(0o700)).unwrap();
            let script = script.replace(
                "do printf",
                r#"do if [ "$line" = finish ]; then exec /bin/sh -c 'printf "\033]7501;state=done\007wrapper ready\n"; while IFS= read -r line; do printf "%s" "$line" >> wrapper-input; done'; fi; printf"#,
            );
            std::fs::write(
                &fixture,
                format!(
                    "#!/bin/sh\n[ \"$1\" = --warm ] && exit 0\n[ \"$1\" = -- ] && shift\n{script}\n"
                ),
            )
            .unwrap();
            std::fs::set_permissions(&fixture, std::fs::Permissions::from_mode(0o700)).unwrap();
            warm_fixture(&wrapper);
            warm_fixture(&fixture);
            start["command"]["program"] = json!(fixture);
            start["command"]["args"] = json!([]);
            start["command"]["path"] = json!(format!("{}:/usr/bin:/bin", bin.display()));
            start["options"] = json!({"prefix":format!("'{}'", wrapper.display())});
        }
        let opened = result(call(&mut desktop, 3, "agent.startup", start.clone()));
        assert_eq!(
            opened,
            result(call(&mut desktop, 4, "agent.startup", start))
        );
        let file = state.path().join("runtime");
        wait_for_file(&file);
        assert_eq!(
            std::fs::read_to_string(state.path().join("launched")).unwrap(),
            "--literal λ $HOME"
        );
        let runtime = std::fs::read_to_string(file).unwrap();
        assert_eq!(
            post_hook(
                &socket.path().with_extension("hook"),
                &json!({"guild_session":session,"guild_runtime":runtime,"session_id":session,"hook_event_name":"SessionStart"})
            ),
            204
        );
        let until = std::time::Instant::now() + Duration::from_secs(2);
        while result(call(&mut desktop, 5, "agent.status", json!({})))["agents"][0]["status"]
            != "done"
        {
            assert!(std::time::Instant::now() < until);
        }
        let mut send = json!({"attachment":attached["attachment"],"operation":operation(&attached),"epoch":0,"prompt":"next λ","target":{"boot":welcome["endpoint"]["boot"],"terminal":opened["terminal"],"workspace":workspace,"harness":"claude","conversation":session}});
        for _ in 0..2 {
            assert_eq!(
                result(call(&mut desktop, 6, "agent.send", send.clone()))["delivery"],
                "written"
            );
        }
        assert_eq!(
            result(call(&mut desktop, 7, "agent.sent", send.clone()))["delivery"],
            "written"
        );
        send["operation"] = operation(&attached);
        send["epoch"] = json!(1);
        assert!(call(&mut desktop, 8, "agent.send", send.clone())["error"].is_object());
        assert_eq!(
            std::fs::read_to_string(state.path().join("sent")).unwrap(),
            "\x1b[200~next λ\x1b[201~"
        );
        if wrapped {
            let target = json!({"attachment":attached["attachment"],"terminal":opened["terminal"]});
            wait_for_screen(&mut desktop, &target, "");
            let mut manual = target.clone();
            manual["operation"] = operation(&attached);
            manual["bytes"] = json!("ZmluaXNoCg==");
            assert_eq!(
                result(call(&mut desktop, 9, "terminal.input", manual))["accepted"],
                true
            );
            wait_for_screen(&mut desktop, &target, "wrapper ready");
            let until = std::time::Instant::now() + Duration::from_secs(2);
            loop {
                let status = result(call(&mut desktop, 10, "agent.status", json!({})));
                if status["agents"][0]["status"] == "done"
                    && status["agents"][0]["input"]["epoch"] == 2
                {
                    break;
                }
                assert!(std::time::Instant::now() < until, "{status}");
            }
            send["operation"] = operation(&attached);
            send["epoch"] = json!(2);
            let response = call(&mut desktop, 11, "agent.send", send);
            assert_eq!(
                response["error"]["code"],
                guild_session::server::rpc::ADMISSION_REFUSED,
                "{response}"
            );
            assert!(!state.path().join("wrapper-input").exists());
        }
    });
}

#[test]
fn managed_launch_cannot_drop_unnegotiated_policy() {
    use std::os::unix::fs::PermissionsExt as _;
    with_server(|state, socket, _| {
        let writer = state.writer().unwrap();
        let mut desktop = connect(socket);
        managed_hello(&mut desktop);
        let attached = desktop_attachment(&mut desktop, writer.generation());
        let program = state.path().join("claude");
        std::fs::write(&program, "#!/bin/sh\n[ \"$1\" = --warm ] && exit 0\nprintf '%s' \"$POLICY\" > started.pending\nmv started.pending started\nread line\n").unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700)).unwrap();
        warm_fixture(&program);
        let session = Uuid::new_v4();
        let mut params = json!({
            "attachment": attached["attachment"], "operation": operation(&attached),
            "command": {"name": "Claude", "session": session, "program": program,
                "cwd": state.path(), "path":format!("{}:/usr/bin:/bin", state.path().display()), "geometry": [40, 10]},
            "agent": {"harness": "claude", "conversation": session, "workspace": Uuid::new_v4(), "resume": false},
            "options": {"prefix": "/usr/bin/env POLICY=applied"}
        });
        let response = call(&mut desktop, 3, "agent.open", params.clone());
        assert_eq!(
            response["error"]["code"],
            guild_session::server::rpc::ADMISSION_REFUSED,
            "{response}"
        );
        assert_eq!(
            response["error"]["message"],
            "managed launch policy was not negotiated"
        );
        let list = result(call(&mut desktop, 4, "session.list", json!({})));
        assert_eq!(list["sessions"], json!([]));
        let marker = state.path().join("started");
        assert!(!marker.exists());
        drop(desktop);
        let mut desktop = connect(socket);
        result(call(
            &mut desktop,
            5,
            "hello",
            json!({
                "generations":[1], "build":"fixture", "capabilities":["agent.runtime.v1","agent.launch-policy.v1"]
            }),
        ));
        let attached = desktop_attachment(&mut desktop, writer.generation());
        params["attachment"] = attached["attachment"].clone();
        params["operation"] = operation(&attached);
        result(call(&mut desktop, 6, "agent.open", params));
        wait_for_file(&marker);
        assert_eq!(std::fs::read_to_string(marker).unwrap(), "applied");
    });
}

#[test]
fn managed_launch_refuses_a_missing_wrapper_before_admitting_its_pty() {
    use std::os::unix::fs::PermissionsExt as _;
    with_server(|state, socket, _| {
        let writer = state.writer().unwrap();
        let mut desktop = connect(socket);
        result(call(
            &mut desktop,
            1,
            "hello",
            json!({
                "build":"fixture", "generations":[1], "capabilities":["agent.runtime.v1","agent.launch-policy.v1"]
            }),
        ));
        let a = desktop_attachment(&mut desktop, writer.generation());
        let cwd = state.path();
        let program = cwd.join("claude");
        let wrapper = cwd.join("wrapper");
        std::fs::write(
            &program,
            "#!/bin/sh\n[ \"$1\" = --warm ] && exit 0\nprintf 'agent\\n' >> launches\nmv launches started\nread line\n",
        )
        .unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700)).unwrap();
        let session = Uuid::new_v4();
        let mut request = json!({"attachment":a["attachment"], "operation":operation(&a),
            "command":{"name":"Claude", "session":session, "program":program,"cwd":cwd,"path":format!("{}:/usr/bin:/bin", cwd.display()),"geometry":[40,10]},
            "agent":{"harness":"claude","conversation":session,"workspace":Uuid::new_v4(),"resume":false},
            "options":{"prefix":format!("{} $HOME\n", wrapper.display())}});
        let refused = call(&mut desktop, 3, "agent.open", request.clone());
        assert_eq!(
            refused["error"]["code"],
            guild_session::server::rpc::ADMISSION_REFUSED,
            "{refused}"
        );
        assert_eq!(
            result(call(&mut desktop, 4, "session.list", json!({})))["sessions"],
            json!([])
        );
        assert!(!cwd.join("launches").exists());
        assert!(!cwd.join("started").exists());
        std::fs::write(
            &wrapper,
            "#!/bin/sh\n[ \"$1\" = --warm ] && exit 0\nprintf 'wrapper:%s:%s\\n' \"$1\" \"$#\" >> launches\nshift\nexec \"$@\"\n",
        )
        .unwrap();
        std::fs::set_permissions(&wrapper, std::fs::Permissions::from_mode(0o700)).unwrap();
        warm_fixture(&program);
        warm_fixture(&wrapper);
        assert!(!cwd.join("launches").exists() && !cwd.join("started").exists());
        assert_eq!(
            call(&mut desktop, 5, "agent.open", request.clone())["error"],
            refused["error"]
        );
        request["operation"] = operation(&a);
        let opened = result(call(&mut desktop, 6, "agent.open", request.clone()));
        let started = cwd.join("started");
        wait_for_file(&started);
        assert_eq!(
            std::fs::read_to_string(&started).unwrap(),
            "wrapper:$HOME:2\nagent\n"
        );
        let shadow = cwd.join("other executable");
        std::fs::create_dir(&shadow).unwrap();
        std::fs::copy(&program, shadow.join("claude")).unwrap();
        let mut different = request;
        let second = Uuid::new_v4();
        different["operation"] = operation(&a);
        different["command"]["session"] = json!(second);
        different["agent"]["conversation"] = json!(second);
        different["command"]["path"] = json!(format!(
            "{}:{}:/usr/bin:/bin",
            shadow.display(),
            cwd.display()
        ));
        let refused = call(&mut desktop, 7, "agent.open", different);
        assert_eq!(
            refused["error"]["message"], "launch prefix could not be qualified in its terminal",
            "{refused}"
        );
        assert!(!cwd.join("launches").exists());
        assert_eq!(
            std::fs::read_to_string(started).unwrap(),
            "wrapper:$HOME:2\nagent\n"
        );
        let listed = result(call(&mut desktop, 8, "session.list", json!({})));
        assert_eq!(listed["sessions"].as_array().unwrap().len(), 1);
        assert_eq!(listed["sessions"][0]["terminal"], opened["terminal"]);
    });
}

#[test]
fn managed_direct_route_reaches_the_wrapped_child_without_proxy_variables() {
    use std::os::unix::fs::PermissionsExt as _;
    const PROXIES: [&str; 8] = [
        "ALL_PROXY",
        "HTTPS_PROXY",
        "HTTP_PROXY",
        "NO_PROXY",
        "all_proxy",
        "http_proxy",
        "https_proxy",
        "no_proxy",
    ];
    if std::env::var_os("GLD103_DIRECT_FIXTURE").is_none() {
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "managed_direct_route_reaches_the_wrapped_child_without_proxy_variables",
                "--exact",
            ])
            .env("GLD103_DIRECT_FIXTURE", "1")
            .envs(PROXIES.map(|name| (name, "http://127.0.0.1:9")))
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        return;
    }
    with_server(|state, socket, _| {
        let writer = state.writer().unwrap();
        let mut desktop = connect(socket);
        result(call(
            &mut desktop,
            1,
            "hello",
            json!({
                "build":"fixture", "generations":[1], "capabilities":["agent.runtime.v1","agent.launch-policy.v1"]
            }),
        ));
        let a = desktop_attachment(&mut desktop, writer.generation());
        let cwd = state.path();
        let program = cwd.join("claude");
        std::fs::write(
            &program,
            "#!/bin/sh\n[ \"$1\" = --warm ] && exit 0\n{ printf 'wrapper=%s\\n' \"$GLD103_ROUTE\"; /usr/bin/env | /usr/bin/cut -d= -f1 | /usr/bin/grep -E '^(https?_proxy|all_proxy|no_proxy)$' -i | LC_ALL=C /usr/bin/sort; } > \"$1.pending\"\nmv \"$1.pending\" \"$1\"\nread line\n",
        )
        .unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700)).unwrap();
        warm_fixture(&program);
        for direct in [false, true] {
            let session = Uuid::new_v4();
            let marker = if direct { "direct" } else { "inherited" };
            result(call(
                &mut desktop,
                3,
                "agent.open",
                json!({
                    "attachment":a["attachment"], "operation":operation(&a),
                    "command":{"name":"Claude", "session":session, "program":program,"cwd":cwd,"path":format!("{}:/usr/bin:/bin", cwd.display()),"geometry":[40,10],"args":[marker]},
                    "agent":{"harness":"claude","conversation":session,"workspace":Uuid::new_v4(),"resume":false},
                    "options":{"direct":direct,"prefix":"/usr/bin/env GLD103_ROUTE=wrapped"}
                }),
            ));
            let snapshot = cwd.join(marker);
            wait_for_file(&snapshot);
            let snapshot = std::fs::read_to_string(&snapshot).unwrap();
            let mut rows = snapshot.lines();
            assert_eq!(rows.next(), Some("wrapper=wrapped"));
            assert_eq!(
                rows.collect::<Vec<_>>(),
                if direct { &[][..] } else { &PROXIES[..] }
            );
        }
    });
}

#[test]
fn managed_retry_replaces_only_the_exact_failed_generation_with_its_wrapper() {
    managed_retry_after_exit(false, false);
}

#[test]
fn managed_retry_replaces_a_signalled_generation() {
    managed_retry_after_exit(true, false);
}

#[test]
fn managed_retry_replaces_its_own_slot_at_capacity() {
    managed_retry_after_exit(false, true);
}

fn managed_retry_after_exit(signal: bool, full: bool) {
    use guild_session::server::rpc::ADMISSION_REFUSED;
    use std::os::unix::fs::PermissionsExt as _;
    with_server(|state, socket, _| {
        let writer = state.writer().unwrap();
        let mut desktop = connect(socket);
        let welcome = result(call(
            &mut desktop,
            1,
            "hello",
            json!({
                "build":"fixture", "generations":[1], "capabilities":["agent.runtime.v1","agent.launch-policy.v1"]
            }),
        ));
        let a = desktop_attachment(&mut desktop, writer.generation());
        let cwd = state.path();
        let program = cwd.join("codex");
        std::fs::write(
            &program,
            r#"#!/bin/sh
[ "$1" = --warm ] && exit 0
while [ "$1" = -c ]; do shift 2; done
if [ "$1" = fail ]; then
  printf 'first generation failed\n'
  while [ ! -f fail-now ]; do sleep .01; done
  if [ -f signal-exit ]; then kill -TERM "$$"; fi
  exit 23
fi
printf '%s:%s:%s\n' "$RETRY_ROUTE" "$#" "$*" > retry.pending
mv retry.pending retried
read line
"#,
        )
        .unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700)).unwrap();
        warm_fixture(&program);
        assert!(!cwd.join("retried").exists());
        let session = Uuid::new_v4();
        if signal {
            std::fs::write(cwd.join("signal-exit"), []).unwrap();
        }
        let fresh = json!({"attachment":a["attachment"], "operation":operation(&a),
            "command":{"name":"Codex", "session":session, "program":program,"cwd":cwd,"path":format!("{}:/usr/bin:/bin", cwd.display()),"geometry":[40,10],"args":["fail"]},
            "agent":{"harness":"codex","workspace":Uuid::new_v4(),"resume":false},
            "options":{"prefix":if signal { "" } else { "/usr/bin/env RETRY_ROUTE=required" }}});
        let terminal =
            result(call(&mut desktop, 3, "agent.open", fresh.clone()))["terminal"].clone();
        let request = || {
            let mut retry = fresh.clone();
            retry["operation"] = operation(&a);
            retry["command"]["args"] = json!(["retry"]);
            retry["options"]["retry"] =
                json!({"boot":welcome["endpoint"]["boot"],"terminal":terminal});
            retry
        };
        assert_eq!(
            call(&mut desktop, 4, "agent.open", request())["error"]["code"],
            ADMISSION_REFUSED
        );
        std::fs::write(cwd.join("fail-now"), []).unwrap();
        let until = std::time::Instant::now() + Duration::from_secs(2);
        loop {
            let listed = result(call(&mut desktop, 5, "session.list", json!({})));
            if listed["sessions"][0]["running"] == false {
                break;
            }
            assert!(std::time::Instant::now() < until, "{listed}");
            std::thread::sleep(Duration::from_millis(5));
        }
        let mut stale = request();
        stale["options"]["retry"]["terminal"]["generation"] = json!(Uuid::new_v4());
        assert_eq!(
            call(&mut desktop, 6, "agent.open", stale)["error"]["code"],
            ADMISSION_REFUSED
        );
        let mut changed = request();
        changed["options"]["prefix"] = json!("/usr/bin/env RETRY_ROUTE=changed");
        assert_eq!(
            call(&mut desktop, 7, "agent.open", changed)["error"]["code"],
            ADMISSION_REFUSED
        );
        assert!(!cwd.join("retried").exists());
        let retained = result(call(&mut desktop, 8, "session.list", json!({})));
        assert_eq!(retained["sessions"][0]["terminal"], terminal);
        assert_eq!(
            retained["sessions"][0]["agent_exit_code"],
            if signal { 1 } else { 23 }
        );
        if full {
            for _ in 0..31 {
                result(call(
                    &mut desktop,
                    80,
                    "terminal.open",
                    json!({
                        "attachment":a["attachment"], "operation":operation(&a),
                        "command":{"name":"shell", "program":"/bin/sh","cwd":cwd,"geometry":[20,5],"args":["-c","read line"]}
                    }),
                ));
            }
            let mut other = fresh.clone();
            other["operation"] = operation(&a);
            other["command"]["session"] = json!(Uuid::new_v4());
            assert_eq!(
                call(&mut desktop, 81, "agent.open", other)["error"]["message"],
                "terminal capacity exceeded"
            );
        }
        let retry = request();
        let admitted = result(call(&mut desktop, 9, "agent.open", retry.clone()));
        assert_ne!(admitted["terminal"], terminal);
        assert_eq!(admitted["terminal"]["session"], json!(session));
        assert_eq!(
            result(call(&mut desktop, 10, "agent.receipt", retry)),
            admitted
        );
        let retried = cwd.join("retried");
        wait_for_file(&retried);
        assert_eq!(
            std::fs::read_to_string(retried).unwrap(),
            if signal {
                ":1:retry\n"
            } else {
                "required:1:retry\n"
            }
        );
        if full {
            let listed = result(call(&mut desktop, 82, "session.list", json!({})));
            assert_eq!(listed["sessions"].as_array().unwrap().len(), 32);
        }
    });
}

fn managed_hello(client: &mut BufReader<UnixStream>) {
    let welcome = result(call(
        client,
        1,
        "hello",
        json!({"generations": [1], "build": "fixture", "capabilities": ["agent.runtime.v1"]}),
    ));
    assert_eq!(welcome["capabilities"], json!(["agent.runtime.v1"]));
}

fn warm_fixture(program: &std::path::Path) {
    let status = std::process::Command::new(program)
        .arg("--warm")
        .env_clear()
        .status()
        .unwrap();
    assert!(status.success(), "warming {}: {status}", program.display());
}

#[test]
fn first_claude_waits_for_the_adapter_to_apply_this_attachment_once() {
    use std::{fs, io::BufRead, os::unix::fs::PermissionsExt};
    let dir = tempfile::tempdir().unwrap();
    let adapter = dir.path().join("bridge");
    fs::write(
        &adapter,
        r#"#!/usr/bin/python3 -I
import json, pathlib, socket, sys, time
if sys.argv[1:] == ['--warm']: sys.exit(0)
state, boot = pathlib.Path(sys.argv[2]), sys.argv[3]
s = socket.socket(socket.AF_UNIX)
s.connect((state / 'address').read_text())
f = s.makefile('rb')
def rpc(method, **params):
    body = json.dumps(dict(jsonrpc='2.0', id=1, method=method, params=params)).encode()
    s.sendall(b'Content-Length: %d\r\n\r\n' % len(body) + body)
    n = int(f.readline().split(b':')[1])
    assert f.readline() == b'\r\n'
    return json.loads(f.read(n))['result']
rpc('hello', generations=[1], build='adapter')
(state / 'connected').touch()
while not (state / 'announce').exists(): time.sleep(.005)
attachment = rpc('ide.bridge', boot=boot, port=45678, applied=None)['attachment']
(state / 'announced').touch()
while not (state / 'apply').exists(): time.sleep(.005)
rpc('ide.bridge', boot=boot, port=45678, applied=attachment)
f.read(1)
"#,
    )
    .unwrap();
    let claude = dir.path().join("claude");
    fs::write(
        &claude,
        "#!/bin/sh\n[ \"$1\" = --warm ] && exit 0\nprintf '%s:%s\\n' \"$CLAUDE_CODE_SSE_PORT\" \"$*\" >> launches\nprintf 'ready\\n'\nread line\n",
    )
    .unwrap();
    for binary in [&adapter, &claude] {
        fs::set_permissions(binary, fs::Permissions::from_mode(0o700)).unwrap();
        warm_fixture(binary);
    }
    let launches = dir.path().join("launches");
    let launch = |attachment: &Value| {
        let session = guild_session::SessionId::new();
        json!({"attachment":attachment["attachment"],"operation":operation(attachment),
            "command":{"session":session,"name":"Claude","program":claude,"args":["--session-id",session],"cwd":dir.path(),"geometry":[40,10]},
            "agent":{"harness":"claude","workspace":Uuid::new_v4(),"conversation":session,"resume":false}})
    };
    with_adapter(Some(&adapter), |state, socket, _| {
        let writer = state.writer().unwrap();
        let mut desktop = connect(socket);
        managed_hello(&mut desktop);
        let attached = desktop_attachment(&mut desktop, writer.generation());
        let shell = fixture_shell(&mut desktop, &attached, dir.path(), "read line");
        wait_for_file(&state.path().join("connected"));
        fs::write(state.path().join("announce"), []).unwrap();
        wait_for_file(&state.path().join("announced"));
        let mut observer = connect(socket);
        managed_hello(&mut observer);
        let before = result(call(&mut observer, 2, "session.list", json!({})));
        let mut params = launch(&attached);
        let request = json!({"jsonrpc":"2.0","id":3,"method":"agent.open","params":params});
        write_frame(desktop.get_mut(), &serde_json::to_vec(&request).unwrap()).unwrap();
        let until = std::time::Instant::now() + GRACE;
        while result(call(&mut observer, 3, "session.list", json!({})))["inventory_revision"]
            == before["inventory_revision"]
        {
            assert!(std::time::Instant::now() < until);
        }
        drop(desktop);
        fs::write(state.path().join("apply"), []).unwrap();
        let again = desktop_attachment(&mut observer, writer.generation());
        params["attachment"] = again["attachment"].clone();
        let reply = call(&mut observer, 4, "agent.receipt", params);
        assert_eq!(
            reply["error"]["code"],
            guild_session::server::rpc::NOT_QUALIFIED,
            "{reply}"
        );
        let list = result(call(&mut observer, 5, "session.list", json!({})));
        assert_eq!(list["sessions"], before["sessions"]);
        assert_eq!(list["sessions"][0]["terminal"], shell);
        assert_eq!(list["sessions"][0]["running"], true);
        assert!(!launches.exists());
    });
    with_adapter(Some(&adapter), |state, socket, _| {
        let writer = state.writer().unwrap();
        let mut desktop = connect(socket);
        managed_hello(&mut desktop);
        let attached = desktop_attachment(&mut desktop, writer.generation());
        wait_for_file(&state.path().join("connected"));
        let empty = result(call(&mut desktop, 10, "session.list", json!({})));
        let params = launch(&attached);
        let request = json!({"jsonrpc":"2.0","id":3,"method":"agent.open","params":params});
        write_frame(desktop.get_mut(), &serde_json::to_vec(&request).unwrap()).unwrap();
        let mut observer = connect(socket);
        hello(&mut observer);
        for phase in ["announce", "apply"] {
            desktop
                .get_mut()
                .set_read_timeout(Some(Duration::from_millis(100)))
                .unwrap();
            let pending = matches!(desktop.fill_buf(), Err(e) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut));
            assert_eq!(
                result(call(&mut observer, 2, "session.list", json!({})))["sessions"],
                json!([]),
                "Claude launched before {phase}: {:?}",
                fs::read_to_string(&launches)
            );
            let pending_work = result(call(&mut observer, 3, "session.list", json!({})));
            assert_ne!(
                pending_work["inventory_revision"], empty["inventory_revision"],
                "an admitted launch must invalidate the old confirmation before spawn"
            );
            assert!(pending, "Claude launch answered before {phase}");
            assert!(!launches.exists());
            if phase == "apply" {
                let next = json!({"jsonrpc":"2.0","id":11,"method":"session.list","params":{}});
                write_frame(desktop.get_mut(), &serde_json::to_vec(&next).unwrap()).unwrap();
            }
            fs::write(state.path().join(phase), []).unwrap();
            if phase == "announce" {
                wait_for_file(&state.path().join("announced"));
            }
        }
        desktop
            .get_mut()
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        let opened =
            result(serde_json::from_slice(&read_frame(&mut desktop).unwrap().unwrap()).unwrap());
        let next: Value =
            serde_json::from_slice(&read_frame(&mut desktop).unwrap().unwrap()).unwrap();
        assert_eq!(next["id"], 11);
        assert_eq!(result(next)["sessions"][0]["terminal"], opened["terminal"]);
        assert_eq!(
            result(call(&mut desktop, 4, "agent.receipt", params.clone())),
            opened
        );
        wait_for_screen(
            &mut desktop,
            &json!({"attachment":attached["attachment"], "terminal":opened["terminal"]}),
            "ready",
        );
        let expected = format!(
            "45678:--ide --session-id {}\n",
            params["command"]["session"].as_str().unwrap()
        );
        assert_eq!(fs::read_to_string(&launches).unwrap(), expected);
        result(call(&mut desktop, 5, "desktop.detach", json!({})));
        let mut second = connect(socket);
        managed_hello(&mut second);
        let attached = desktop_attachment(&mut second, writer.generation());
        let stale = launch(&attached);
        for verb in ["agent.open", "agent.receipt"] {
            let refused = call(&mut second, 6, verb, stale.clone());
            assert_eq!(
                refused["error"]["code"],
                guild_session::server::rpc::ADMISSION_REFUSED,
                "{refused}"
            );
        }
        assert_eq!(fs::read_to_string(&launches).unwrap(), expected);
    });
    with_adapter(
        Some(&dir.path().join("absent-adapter")),
        |state, socket, _| {
            let writer = state.writer().unwrap();
            let mut desktop = connect(socket);
            managed_hello(&mut desktop);
            let attached = desktop_attachment(&mut desktop, writer.generation());
            let refused = call(&mut desktop, 3, "agent.open", launch(&attached));
            assert_eq!(
                refused["error"]["code"],
                guild_session::server::rpc::ADMISSION_REFUSED
            );
            assert_eq!(
                result(call(&mut desktop, 4, "session.list", json!({})))["sessions"],
                json!([])
            );
        },
    );
    with_server(|state, socket, _| {
        let writer = state.writer().unwrap();
        let mut desktop = connect(socket);
        managed_hello(&mut desktop);
        let attached = desktop_attachment(&mut desktop, writer.generation());
        let request = launch(&attached);
        let opened = result(call(&mut desktop, 3, "agent.open", request.clone()));
        wait_for_screen(
            &mut desktop,
            &json!({"attachment":attached["attachment"], "terminal":opened["terminal"]}),
            "ready",
        );
        let log = fs::read_to_string(&launches).unwrap();
        assert_eq!(
            log.lines().last().unwrap(),
            format!(
                ":--session-id {}",
                request["command"]["session"].as_str().unwrap()
            )
        );
    });
}

#[test]
fn managed_launch_recovers_the_same_runtime_after_a_lost_reply() {
    with_server(|state, socket, _| {
        let writer = state.writer().unwrap();
        let fixture = tempfile::tempdir().unwrap();
        let mut desktop = connect(socket);
        managed_hello(&mut desktop);
        let attached = desktop_attachment(&mut desktop, writer.generation());
        let session = guild_session::SessionId::new();
        let conversation = session.to_string();
        let workspace = Uuid::new_v4();
        let mut params = json!({
            "attachment": attached["attachment"],
            "operation": {"epoch": attached["epoch"], "nonce": Uuid::new_v4()},
            "command": {
                "name": "Claude", "session": session, "program": "/bin/sh",
                "cwd": fixture.path(), "geometry": [40, 10],
                "args": ["-c", "printf '%s\\n' \"$GUILD_SESSION\" >> launches; IFS= read -r line"]
            },
            "agent": {
                "harness": "claude", "conversation": conversation, "workspace": workspace,
                "resume": false
            }
        });
        let request = json!({"jsonrpc": "2.0", "id": 3, "method": "agent.open", "params": params});
        write_frame(desktop.get_mut(), &serde_json::to_vec(&request).unwrap()).unwrap();
        let launches = fixture.path().join("launches");
        let until = std::time::Instant::now() + Duration::from_secs(2);
        while !launches.exists() {
            assert!(
                std::time::Instant::now() < until,
                "managed PTY did not launch"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
        drop(desktop);
        let mut desktop = connect(socket);
        managed_hello(&mut desktop);
        let attached = desktop_attachment(&mut desktop, writer.generation());
        params["attachment"] = attached["attachment"].clone();
        let opened = result(call(&mut desktop, 3, "agent.receipt", params.clone()));
        let listed = result(call(&mut desktop, 4, "session.list", json!({})));
        assert_eq!(listed["sessions"].as_array().unwrap().len(), 1);
        assert_eq!(listed["sessions"][0]["terminal"], opened["terminal"]);
        assert_eq!(listed["sessions"][0]["agent"], params["agent"]);
        assert_eq!(opened["terminal"]["session"], json!(session));
        assert_eq!(
            std::fs::read_to_string(launches).unwrap(),
            format!("{session}\n")
        );

        params["agent"]["workspace"] = json!(Uuid::new_v4());
        let changed = call(&mut desktop, 5, "agent.receipt", params.clone());
        assert_eq!(
            changed["error"]["code"],
            guild_session::server::rpc::OPERATION_CONFLICT
        );

        params["agent"]["workspace"] = json!(workspace);
        params["operation"]["nonce"] = json!(Uuid::new_v4());
        let missing = call(&mut desktop, 6, "agent.receipt", params.clone());
        assert_eq!(
            missing["error"]["code"],
            guild_session::server::rpc::UNKNOWN_OUTCOME
        );
        params["agent"]["resume"] = json!(true);
        let resumed = call(&mut desktop, 7, "agent.open", params);
        assert_eq!(
            resumed["error"]["code"],
            guild_session::server::rpc::ADMISSION_REFUSED
        );
    });
}

#[test]
fn stopped_managed_claude_requires_the_exact_owner_and_history_without_replaying() {
    stopped_managed_agent(false, false);
}

#[test]
fn stopped_managed_startup_prompt_is_literal_and_has_an_exact_receipt() {
    stopped_managed_agent(false, true);
}

#[test]
fn stopped_managed_codex_startup_uses_the_same_exact_admission() {
    stopped_managed_agent(true, true);
}

fn stopped_managed_agent(codex: bool, startup: bool) {
    use std::time::Instant;
    struct Server(std::process::Child);
    impl Drop for Server {
        fn drop(&mut self) {
            if self.0.try_wait().ok().flatten().is_none() {
                let _ = self.0.kill();
                let _ = self.0.wait();
            }
        }
    }
    let fixture = tempfile::Builder::new()
        .prefix("gld-cr-")
        .tempdir_in("/tmp")
        .unwrap();
    let cwd = fixture.path().canonicalize().unwrap();
    let state = StateDirectory::open(&cwd.join("state")).unwrap();
    let home = cwd.join("home");
    let history = if codex {
        home.join(".codex/sessions/2026/12/25")
    } else {
        home.join(".claude/projects/fixture")
    };
    std::fs::create_dir_all(&history).unwrap();
    let zdot = cwd.join("zdot");
    std::fs::create_dir(&zdot).unwrap();
    let socket = SocketPath::new(&state, std::path::Path::new("/tmp")).unwrap();
    let writer = state.writer().unwrap();
    let mut server = Server(
        std::process::Command::new(env!("CARGO_BIN_EXE_guild-server"))
            .args(["--state-dir", state.path().to_str().unwrap()])
            .env("HOME", &home)
            .env("CLAUDE_CONFIG_DIR", home.join(".claude"))
            .env("CODEX_HOME", home.join(".codex"))
            .env("ZDOTDIR", &zdot)
            .env("SHELL", "/bin/zsh")
            .spawn()
            .unwrap(),
    );
    let mut desktop = connect_starting_server(&socket, Duration::from_secs(2));
    result(call(
        &mut desktop,
        1,
        "hello",
        json!({"generations":[1], "build":"fixture", "capabilities":["agent.runtime.v1","agent.launch-policy.v1"]}),
    ));
    let attachment = desktop_attachment(&mut desktop, writer.generation());
    let session = guild_session::SessionId::new();
    let workspace = Uuid::new_v4();
    let harness = if codex { "codex" } else { "claude" };
    let conversation = if codex {
        Uuid::new_v4().to_string()
    } else {
        session.to_string()
    };
    let launch = |resume| {
        json!({
            "attachment": attachment["attachment"], "operation": operation(&attachment),
            "command": {"name": harness, "program": "/bin/sh", "session": session,
                        "cwd": cwd, "geometry": [40, 10],
                        "args": ["-c", if resume { "printf 'resumed\\n' >> restarts; read -r line" } else {
                            "printf '%s\\n' \"$GUILD_RUNTIME\" \"$GUILD_HOOK_SOCKET\" > nonce.pending; mv nonce.pending nonce; while [ ! -f end ]; do sleep .02; done"
                        }]},
            "agent": {"harness": harness, "workspace": workspace,
                      "conversation": (!codex || resume).then_some(&conversation), "resume": resume}
        })
    };
    let original = result(call(&mut desktop, 3, "agent.open", launch(false)))["terminal"].clone();
    wait_for_file(&cwd.join("nonce"));
    let lease = std::fs::read_to_string(cwd.join("nonce")).unwrap();
    let mut lease = lease.lines();
    let runtime = lease.next().unwrap();
    let hook = std::path::Path::new(lease.next().unwrap());
    let mut start = json!({"guild_session":session,"guild_runtime":runtime,
        "session_id":session,"hook_event_name":"SessionStart"});
    let rollout = history.join(format!("rollout-2026-12-25T00-00-00-{conversation}.jsonl"));
    if codex {
        std::fs::write(&rollout, format!("{}\n", json!({
            "type": "session_meta", "payload": {"id": conversation, "cwd": cwd, "source": "cli"}
        }))).unwrap();
        start["codex_session"] = json!(conversation);
        start["transcript_path"] = json!(rollout);
    }
    assert_eq!(post_hook(hook, &start), 204);
    let listed = result(call(&mut desktop, 4, "session.list", json!({})));
    let previous = json!({"boot":listed["boot"],"terminal":original,"workspace":workspace,
                         "harness":harness,"conversation": conversation});
    let prompt = "--literal Review: λ $HOME";
    let codex_script = cwd.join("codex");
    if codex {
        std::fs::write(
            &codex_script,
            r#"
[ "$1" = -- ] || exit 23
printf '%s\n' "$GUILD_RUNTIME" > startup-nonce
stty -echo
printf '\033[?2004h\033]7501;state=done\007'
printf '%s\n' "$2" >> restarts
while IFS= read -r line; do
  printf '%s\n' "$line" >> submitted.pending
  /bin/cp submitted.pending submitted.next
  /bin/mv submitted.next submitted
done
"#,
        )
        .unwrap();
    }
    let method = if startup {
        "agent.startup"
    } else {
        "agent.open"
    };
    let request = || {
        let mut params = launch(true);
        params["previous"] = previous.clone();
        if startup {
            params["prompt"] = json!(prompt);
            params["command"]["args"] = if codex {
                json!([codex_script])
            } else {
                json!([
                    "-c",
                    "[ \"$1\" = -- ] || exit 23; printf '%s\\n' \"$2\" >> restarts; read -r line",
                    "fixture"
                ])
            };
        }
        params
    };
    let refused = guild_session::server::rpc::ADMISSION_REFUSED;
    assert_eq!(
        call(&mut desktop, 5, method, request())["error"]["code"],
        refused
    );
    std::fs::write(cwd.join("end"), []).unwrap();
    let until = std::time::Instant::now() + Duration::from_secs(4);
    loop {
        let inventory = result(call(&mut desktop, 6, "session.list", json!({})));
        if inventory["sessions"][0]["running"] == false {
            break;
        }
        assert!(
            std::time::Instant::now() < until,
            "original PTY did not report exit"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    let hidden = rollout.with_extension("missing");
    if codex {
        std::fs::rename(&rollout, &hidden).unwrap();
    }
    assert_eq!(
        call(&mut desktop, 7, method, request())["error"]["code"],
        refused
    );
    if codex {
        std::fs::rename(hidden, &rollout).unwrap();
        let unrelated = std::fs::File::open(&rollout).unwrap();
        assert_eq!(
            call(&mut desktop, 7, method, request())["error"]["code"],
            refused
        );
        drop(unrelated);
    } else {
        std::fs::write(history.join(format!("{session}.jsonl")), format!("{}\n", json!({
            "type":"user", "cwd":cwd, "sessionId":session, "message":{"role":"user","content":"saved"}
        }))).unwrap();
    }
    let mut changed = request();
    changed["previous"]["terminal"]["generation"] = json!(Uuid::new_v4());
    assert_eq!(
        call(&mut desktop, 8, method, changed)["error"]["code"],
        refused
    );
    let mut wrong_checkout = request();
    wrong_checkout["command"]["cwd"] = json!(home);
    assert_eq!(
        call(&mut desktop, 8, method, wrong_checkout)["error"]["code"],
        refused
    );
    if startup {
        let mut invalid = request();
        invalid["prompt"] = json!("   ");
        assert_eq!(
            call(&mut desktop, 8, method, invalid)["error"]["code"],
            -32602
        );
        assert_eq!(
            call(&mut desktop, 8, "agent.open", request())["error"]["code"],
            -32602
        );
    }
    if startup && !codex {
        let target = json!({"attachment":attachment["attachment"],"terminal":original});
        let mut fence = connect(&socket);
        hello(&mut fence);
        let token = result(call(&mut fence, 2, "desktop.fence", target))["fence"].clone();
        std::fs::write(
            zdot.join(".zshrc"),
            r#"
if [[ -n $GUILD_RUNTIME ]]; then
    cd -- "$ZDOTDIR/.." || exit 40
    touch staged-query-sent
    stty -icanon -echo
    printf '\033[6n'
    IFS= read -r -t 1 -d R position || exit 41
    printf '%s' "$position" > staged-query-position
    [[ $position = $'\e['* ]] || exit 42
    touch staged-terminal-answered
    while [[ ! -f allow-ready ]]; do /bin/sleep .01; done
fi
"#,
        )
        .unwrap();
        use std::os::unix::fs::PermissionsExt as _;
        let executable = cwd.join("claude");
        std::fs::write(
            &executable,
            "#!/bin/sh\n[ \"$1\" = --warm ] && exit 0\nprintf '%s\\n' \"$2\" >> restarts\n",
        )
        .unwrap();
        std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o700)).unwrap();
        warm_fixture(&executable);
        let mut cancelled = request();
        cancelled["command"]["program"] = json!(executable);
        cancelled["command"]["args"] = json!([]);
        cancelled["command"]["path"] = json!(format!("{}:/usr/bin:/bin", cwd.display()));
        cancelled["options"] = json!({"prefix":"/usr/bin/env","fence":token});
        write_frame(
            desktop.get_mut(),
            &serde_json::to_vec(&json!({
                "jsonrpc":"2.0", "id":33, "method":method, "params":cancelled,
            }))
            .unwrap(),
        )
        .unwrap();
        let by = Instant::now() + Duration::from_secs(2);
        while !cwd.join("staged-terminal-answered").exists() {
            assert!(
                Instant::now() < by,
                "parked terminal did not answer: query sent={}, reply={:?}",
                cwd.join("staged-query-sent").exists(),
                std::fs::read(cwd.join("staged-query-position"))
            );
            std::thread::sleep(Duration::from_millis(5));
        }
        drop(fence);
        let reply: Value =
            serde_json::from_slice(&read_frame(&mut desktop).unwrap().unwrap()).unwrap();
        assert_eq!(reply["error"]["code"], refused, "{reply}");
        assert_eq!(
            result(call(&mut desktop, 34, "session.list", json!({})))["sessions"][0]["terminal"],
            original
        );
        assert!(!cwd.join("restarts").exists());
        assert_eq!(
            call(&mut desktop, 35, "agent.receipt", cancelled)["error"],
            reply["error"]
        );
        std::fs::remove_file(zdot.join(".zshrc")).unwrap();
    }
    assert!(!cwd.join("restarts").exists());

    if !startup {
        let mut missing = request();
        missing["command"]["program"] = json!(cwd.join("missing-executable"));
        let failed = call(&mut desktop, 8, method, missing);
        assert_eq!(
            failed["error"]["message"], "terminal could not start",
            "{failed}"
        );
        let retained = result(call(&mut desktop, 8, "session.list", json!({})));
        assert_eq!(retained["sessions"][0]["terminal"], original, "{retained}");
        assert_eq!(retained["sessions"][0]["running"], false);

        use std::os::unix::fs::PermissionsExt as _;
        let program = cwd.join("claude");
        std::fs::write(
            &program,
            "#!/bin/sh\n[ \"$1\" = --warm ] && exit 0\ntouch unqualified-launch\n",
        )
        .unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700)).unwrap();
        warm_fixture(&program);
        std::fs::write(
            zdot.join(".zshrc"),
            r#"if [[ -z $GUILD_RUNTIME ]]; then
            retry_wrapper() { "$@"; }
        fi
"#,
        )
        .unwrap();
        let mut unqualified = request();
        unqualified["command"]["program"] = json!(program);
        unqualified["command"]["path"] = json!(format!("{}:/usr/bin:/bin", cwd.display()));
        unqualified["command"]["args"] = json!([]);
        unqualified["options"] = json!({"prefix":"retry_wrapper"});
        let denied = call(&mut desktop, 21, method, unqualified.clone());
        assert_eq!(denied["error"]["code"], refused, "{denied}");
        let retained = result(call(&mut desktop, 22, "session.list", json!({})));
        assert_eq!(retained["sessions"][0]["terminal"], original, "{retained}");
        assert!(!cwd.join("unqualified-launch").exists());
        assert_eq!(
            call(&mut desktop, 23, "agent.receipt", unqualified)["error"],
            denied["error"]
        );
    }

    let mut params = request();
    write_frame(
        desktop.get_mut(),
        &serde_json::to_vec(&json!({
            "jsonrpc":"2.0","id": 9,"method":method,"params":params
        }))
        .unwrap(),
    )
    .unwrap();
    wait_for_file(&cwd.join("restarts"));
    drop(desktop);
    let mut desktop = connect(&socket);
    managed_hello(&mut desktop);
    let attachment = desktop_attachment(&mut desktop, writer.generation());
    params["attachment"] = attachment["attachment"].clone();
    if startup {
        let mut changed = params.clone();
        changed["prompt"] = json!("Different text");
        assert!(call(&mut desktop, 3, "agent.receipt", changed)["error"].is_object());
    }
    let resumed = result(call(&mut desktop, 3, "agent.receipt", params));
    assert_ne!(resumed["terminal"], original);
    let listed = result(call(&mut desktop, 4, "session.list", json!({})));
    assert_eq!(listed["sessions"].as_array().unwrap().len(), 1);
    assert_eq!(listed["sessions"][0]["terminal"], resumed["terminal"]);
    assert_eq!(
        std::fs::read_to_string(cwd.join("restarts")).unwrap(),
        if startup {
            format!("{prompt}\n")
        } else {
            "resumed\n".into()
        }
    );
    if codex {
        let nonce = std::fs::read_to_string(cwd.join("startup-nonce")).unwrap();
        start["guild_runtime"] = json!(nonce.trim());
        assert_eq!(post_hook(hook, &start), 204);
        let mut live = previous;
        live["terminal"] = resumed["terminal"].clone();
        let submit = || json!({"attachment":attachment["attachment"],"operation":operation(&attachment),"target":live,"epoch":0,"prompt":"followup λ"});
        assert_eq!(
            call(&mut desktop, 10, "agent.submit", submit())["error"]["code"],
            refused
        );
        assert!(!cwd.join("submitted").exists());

        start["hook_event_name"] = json!("Stop");
        start["turn_id"] = json!("fixture-startup");
        assert_eq!(post_hook(hook, &start), 204);
        assert_eq!(
            call(&mut desktop, 11, "agent.submit", submit())["error"]["code"],
            refused
        );
        let mut permission = start.clone();
        permission["hook_event_name"] = json!("PermissionRequest");
        permission["tool_name"] = json!("Bash");
        permission["tool_use_id"] = json!("permission-1");
        assert_eq!(post_hook(hook, &permission), 204);
        let append_event = |kind| {
            let mut file = std::fs::OpenOptions::new()
                .append(true)
                .open(&rollout)
                .unwrap();
            writeln!(
                file,
                "{}",
                json!({"type":"event_msg","payload":{"type":kind,"turn_id":"fixture-startup"}})
            )
            .unwrap();
        };
        append_event("task_started");
        append_event("task_complete");
        let waiting_by = std::time::Instant::now() + Duration::from_secs(4);
        loop {
            let status = result(call(&mut desktop, 20, "agent.status", json!({})));
            if status["agents"].as_array().unwrap().iter().any(|agent| {
                agent["terminal"] == resumed["terminal"]
                    && agent["status"] == "done"
                    && agent["input"]["started_epoch"] == 0
            }) {
                break;
            }
            assert!(
                std::time::Instant::now() < waiting_by,
                "turn never reached the live latch: {status}"
            );
            std::thread::sleep(Duration::from_millis(25));
        }
        assert_eq!(
            call(&mut desktop, 12, "agent.submit", submit())["error"]["code"],
            refused
        );
        let mut other = permission.clone();
        other["hook_event_name"] = json!("PostToolUse");
        other["tool_use_id"] = json!("permission-2");
        assert_eq!(post_hook(hook, &other), 204);
        assert_eq!(
            call(&mut desktop, 13, "agent.submit", submit())["error"]["code"],
            refused
        );
        assert!(!cwd.join("submitted").exists());
        permission["hook_event_name"] = json!("PostToolUse");
        assert_eq!(post_hook(hook, &permission), 204);

        append_event("task_complete");
        let cover = json!({"attachment":attachment["attachment"],"session":session,"id":"cover"});
        let mut open = cover.clone();
        open["title"] = json!("Progress");
        open["total"] = json!(2);
        let transfer =
            result(call(&mut desktop, 14, "overlay.text.begin", open))["transfer"].clone();
        result(call(
            &mut desktop,
            15,
            "overlay.text.part",
            json!({
                "attachment":attachment["attachment"],"transfer":transfer,"offset":0,"bytes":"zrs="
            }),
        ));
        let request = submit();
        let deadline = std::time::Instant::now() + Duration::from_secs(4);
        loop {
            let reply = call(&mut desktop, 16, "agent.submit", request.clone());
            assert_eq!(reply["error"]["code"], refused, "{reply}");
            if reply["error"]["message"] == "managed live input is covered by a visible overlay" {
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "overlay did not block a qualified turn"
            );
            std::thread::sleep(Duration::from_millis(25));
        }
        assert!(!cwd.join("submitted").exists());
        result(call(&mut desktop, 17, "overlay.hide", cover.clone()));
        let hidden = result(call(&mut desktop, 18, "overlay.get", cover));
        assert_eq!(hidden["visible"], false);
        assert_eq!(hidden["content"]["text"], "λ");
        let foreign_holder = std::fs::File::open(&rollout).unwrap();
        assert_eq!(
            call(&mut desktop, 21, "agent.submit", request.clone())["error"]["code"],
            refused
        );
        drop(foreign_holder);
        assert!(!cwd.join("submitted").exists());
        let before_turn = result(call(
            &mut desktop,
            22,
            "server.work",
            json!({"attachment":attachment["attachment"]}),
        ));
        let delivered = loop {
            let reply = call(&mut desktop, 19, "agent.submit", request.clone());
            if reply["result"]["delivery"] == "written" {
                break request;
            }
            assert_eq!(reply["error"]["code"], refused, "{reply}");
            assert!(
                std::time::Instant::now() < deadline,
                "exact startup turn never qualified"
            );
            std::thread::sleep(Duration::from_millis(25));
        };
        let stale = call(
            &mut desktop,
            23,
            "server.stop",
            json!({
                "attachment":attachment["attachment"], "operation":operation(&attachment),
                "boot":before_turn["boot"], "inventory_revision":before_turn["inventory_revision"]
            }),
        );
        assert_eq!(
            stale["error"]["code"],
            guild_session::server::rpc::INVENTORY_CHANGED,
            "a newly submitted turn must invalidate Stop even before Working"
        );
        assert_eq!(
            result(call(&mut desktop, 13, "agent.delivery", delivered))["delivery"],
            "written"
        );
        assert_eq!(
            call(&mut desktop, 14, "agent.submit", submit())["error"]["code"],
            refused
        );
        wait_for_file(&cwd.join("submitted"));
        assert_eq!(
            std::fs::read_to_string(cwd.join("submitted")).unwrap(),
            "\u{1b}[200~followup λ\u{1b}[201~\n"
        );
    }
    let latest = result(call(
        &mut desktop,
        4,
        "server.work",
        json!({"attachment":attachment["attachment"]}),
    ));
    if codex && startup {
        assert_ne!(listed["inventory_revision"], latest["inventory_revision"]);
    }
    result(call(
        &mut desktop,
        5,
        "server.stop",
        json!({"attachment":attachment["attachment"],
        "operation":operation(&attachment),"boot":latest["boot"],"inventory_revision":latest["inventory_revision"]}),
    ));
    drop(desktop);
    assert!(server.0.wait().unwrap().success());
}

#[test]
fn managed_fresh_launch_does_not_accept_a_client_assigned_conversation() {
    with_server(|state, socket, _| {
        let writer = state.writer().unwrap();
        let fixture = tempfile::tempdir().unwrap();
        let mut desktop = connect(socket);
        managed_hello(&mut desktop);
        let attached = desktop_attachment(&mut desktop, writer.generation());

        for (harness, conversation) in [
            ("codex", Uuid::new_v4().to_string()),
            ("open_code", "ses_unconfirmed".to_owned()),
            ("pi", Uuid::new_v4().to_string()),
        ] {
            let response = call(
                &mut desktop,
                3,
                "agent.open",
                json!({
                    "attachment": attached["attachment"],
                    "operation": {"epoch": attached["epoch"], "nonce": Uuid::new_v4()},
                    "command": {
                        "name": harness, "session": guild_session::SessionId::new(),
                        "program": "/bin/sh", "cwd": fixture.path(), "geometry": [40, 10],
                        "args": ["-c", "IFS= read -r line"]
                    },
                    "agent": {
                        "harness": harness, "workspace": Uuid::new_v4(),
                        "conversation": conversation, "resume": false
                    }
                }),
            );
            assert_eq!(response["error"]["code"], -32602, "{harness}: {response}");
        }
        let listed = result(call(&mut desktop, 4, "session.list", json!({})));
        assert_eq!(listed["sessions"], json!([]));
    });
}

#[test]
fn a_new_desktop_writer_recovers_only_the_exact_managed_runtime() {
    with_server(|state, socket, _| {
        let fixture = tempfile::tempdir().unwrap();
        let writer = state.writer().unwrap();
        let mut first = connect(socket);
        managed_hello(&mut first);
        let attached = desktop_attachment(&mut first, writer.generation());
        let session = guild_session::SessionId::new();
        let identity = json!({
            "harness": "claude", "workspace": Uuid::new_v4(),
            "conversation": session.to_string(), "resume": false
        });
        let terminal = result(call(
            &mut first,
            3,
            "agent.open",
            json!({
                "attachment": attached["attachment"],
                "operation": {"epoch": attached["epoch"], "nonce": Uuid::new_v4()},
                "command": {
                    "name": "Claude", "session": session, "program": "/bin/sh",
                    "cwd": fixture.path(), "geometry": [40, 10],
                    "args": ["-c", "printf '%s\\n' \"$GUILD_RUNTIME\" \"$GUILD_HOOK_SOCKET\" > nonce; IFS= read -r line"]
                },
                "agent": identity
            }),
        ))["terminal"]
            .clone();
        let before = result(call(&mut first, 4, "session.list", json!({})));
        let target = json!({"attachment": attached["attachment"], "boot": before["boot"],
            "terminal": terminal, "workspace": identity["workspace"], "harness": "claude",
            "conversation": identity["conversation"]});
        let unconfirmed = call(&mut first, 5, "agent.reconnect", target);
        assert_eq!(
            unconfirmed["error"]["code"],
            guild_session::server::rpc::TERMINAL_NOT_FOUND
        );
        let nonce = fixture.path().join("nonce");
        wait_for_file(&nonce);
        let launch = std::fs::read_to_string(nonce).unwrap();
        let mut launch = launch.lines();
        let nonce = launch.next().unwrap();
        let hook = std::path::Path::new(launch.next().unwrap());
        assert_eq!(
            post_hook(
                hook,
                &json!({
                    "guild_session": session,
                    "guild_runtime": nonce,
                    "session_id": identity["conversation"], "hook_event_name": "SessionStart"
                })
            ),
            204
        );
        let before = result(call(&mut first, 4, "session.list", json!({})));
        result(call(&mut first, 5, "desktop.detach", json!({})));
        drop(first);
        drop(writer);

        let writer = state.writer().unwrap();
        let mut second = connect(socket);
        managed_hello(&mut second);
        let current = desktop_attachment(&mut second, writer.generation());
        let target = json!({
            "attachment": current["attachment"], "boot": before["boot"],
            "terminal": terminal, "workspace": identity["workspace"],
            "harness": "claude", "conversation": identity["conversation"]
        });
        let found = result(call(&mut second, 3, "agent.reconnect", target.clone()));
        assert_eq!(found["terminal"], terminal);
        assert_eq!(found["identity"], identity);
        for (field, wrong) in [
            ("attachment", attached["attachment"].clone()),
            ("boot", json!(Uuid::new_v4())),
            (
                "terminal",
                json!({"session": session, "generation": Uuid::new_v4()}),
            ),
            ("workspace", json!(Uuid::new_v4())),
            ("harness", json!("codex")),
            ("conversation", json!(Uuid::new_v4())),
        ] {
            let mut invalid = target.clone();
            invalid[field] = wrong;
            let error = call(&mut second, 4, "agent.reconnect", invalid);
            assert_eq!(
                error["error"]["code"],
                if field == "attachment" {
                    guild_session::server::rpc::NOT_QUALIFIED
                } else {
                    guild_session::server::rpc::TERMINAL_NOT_FOUND
                },
                "wrong {field}: {error}"
            );
        }
        assert_eq!(
            result(call(&mut second, 5, "session.list", json!({}))),
            before
        );
        result(call(&mut second, 6, "desktop.detach", json!({})));
        let mut client = guild_session::server::client::Client::connect(
            socket,
            &Identity {
                machine: "fixture-machine".into(),
                state: "fixture-state".into(),
            },
            writer.generation(),
            guild_session::transport::Stop::new().unwrap(),
        )
        .unwrap();
        let target = serde_json::from_value(target).unwrap();
        let recovered = client.reconnect_agent(&target).unwrap();
        assert_eq!(serde_json::to_value(recovered.identity).unwrap(), identity);
        client
            .baseline(recovered.terminal, &mut Projection::default())
            .unwrap();

        let launched = guild_session::SessionId::new();
        let open = client
            .open_agent(
                guild_session::server::client::Command {
                    name: "Claude".into(),
                    session: Some(launched),
                    program: "/bin/sh".into(),
                    path: None,
                    cwd: fixture.path().into(),
                    geometry: [40, 10],
                    args: vec!["-c".into(), "IFS= read -r line".into()],
                    display: Default::default(),
                    proxy: None,
                },
                guild_session::server::client::ManagedAgent {
                    harness: guild_session::HarnessKind::Claude,
                    workspace: target.workspace,
                    conversation: Some(launched.to_string()),
                    resume: false,
                },
            )
            .unwrap();
        let admitted = open.outcome.unwrap();
        assert_eq!(client.agent_receipt(&open.receipt).unwrap(), admitted);
        assert_eq!(client.inventory().unwrap().sessions.len(), 2);
    });
}

#[test]
fn managed_pi_publishes_only_the_binding_accepted_from_its_pty_process() {
    struct Server(std::process::Child);
    impl Drop for Server {
        fn drop(&mut self) {
            if self.0.try_wait().ok().flatten().is_none() {
                let _ = self.0.kill();
                let _ = self.0.wait();
            }
        }
    }
    let fixture = tempfile::tempdir().unwrap();
    let state = StateDirectory::open(&fixture.path().join("state")).unwrap();
    let socket = SocketPath::new(&state, std::path::Path::new("/tmp")).unwrap();
    let writer = state.writer().unwrap();
    let mut server = Server(
        std::process::Command::new(env!("CARGO_BIN_EXE_guild-server"))
            .arg("--state-dir")
            .arg(state.path())
            .spawn()
            .unwrap(),
    );
    let mut desktop = connect_starting_server(&socket, Duration::from_secs(4));
    let hello = |desktop: &mut BufReader<UnixStream>| {
        result(call(
            desktop,
            1,
            "hello",
            json!({
                "build":"fixture", "generations":[1], "capabilities":["agent.runtime.v1","command.v1","agent.launch-policy.v1"]
            }),
        ))
    };
    hello(&mut desktop);
    let attached = desktop_attachment(&mut desktop, writer.generation());
    let session = guild_session::SessionId::new();
    let workspace = Uuid::new_v4();
    let script = r#"
import json, os, pathlib, socket, sys, threading, time, uuid
args = sys.argv[1:]
option = lambda name: args[args.index(name) + 1]
extension = pathlib.Path(option('--extension')).read_text()
config = json.loads(next(line for line in extension.splitlines() if line.startswith('const launch = '))[15:-1])
restoring = '--session' in args
if restoring:
    file = pathlib.Path(option('--session'))
    lines = file.read_text().splitlines()
    id = json.loads(lines[0])['id']
    leaf = json.loads(lines[-1])['id']
else:
    id = option('--session-id')
    file = pathlib.Path(option('--session-dir')) / (id + '.jsonl')
    leaf = ''
report = dict(event='bind', generation=1, id=id, file=str(file), cwd=os.getcwd(), leaf=leaf, receipt=str(uuid.uuid4()))
base = pathlib.Path.cwd()
def publish(name, text):
    temporary = base / (name + '.pending')
    temporary.write_text(text)
    temporary.rename(base / name)
if not restoring:
    publish('report', json.dumps([config['bindingSocket'], report]))
    while not (base / 'bind').exists(): time.sleep(.01)
def bind(report):
    with socket.socket(socket.AF_UNIX) as link:
        link.connect(config['bindingSocket'])
        link.sendall((json.dumps(report) + '\n').encode())
        assert link.makefile().readline().strip() == report['receipt']
bind(report)
if not restoring:
    entries = [dict(type='session', version=3, id=id, cwd=os.getcwd()),
               dict(type='custom', customType='fixture', id='leaf', parentId=None)]
    file.write_text(''.join(json.dumps(entry) + '\n' for entry in entries))
    bind(dict(report, event='checkpoint', leaf='leaf', receipt=str(uuid.uuid4())))
def hook(event, sequence, turn, expected=204, **extra):
    fields = dict(event=event, generation=1, sequence=sequence, turn=turn,
                  id=id, file=str(file), cwd=os.getcwd(), pid=os.getpid())
    fields.update(extra)
    body = json.dumps(dict(guild_session=config['session'], guild_runtime=config['runtime'],
                           pi_event=fields)).encode()
    with socket.socket(socket.AF_UNIX) as link:
        link.connect(config['socket'])
        link.sendall(b'POST /hook HTTP/1.1\r\nContent-Length: ' + str(len(body)).encode() + b'\r\n\r\n' + body)
        assert int(link.makefile('rb').readline().split()[1]) == expected
native = socket.socket(socket.AF_UNIX)
native.bind(config['delivery'])
native.listen(4)
hook('bind', 1, 0, delivery=True)
if not restoring:
    print('\033]7501;app=pi:state=done\007\033]7501;app=pi:state=blocked:kind=question\007', end='', flush=True)
    while not (base / 'begin').exists(): time.sleep(.01)
    hook('begin', 2, 1)
    print('\033]7501;app=pi:state=working\007', end='', flush=True)
    hook('settle', 2, 1, 403, aborted=False)
    hook('settle', 3, 1, 403, generation=2, aborted=False)
    hook('settle', 3, 1, 403, file='/other.jsonl', aborted=False)
    hook('settle', 3, 1, 403)
    hook('settle', 3, 1, aborted=False)
    hook('settle', 4, 1, 403, aborted=False)
    print('\033]7501;app=pi:state=done\007', end='', flush=True)
else:
    print('\033]7501;app=pi:state=idle\007', end='', flush=True)
publish('resumed' if restoring else 'bound', str(os.getpid()))
def deliver():
    binding = dict(runtime=config['runtime'], generation=1, sessionId=id, sessionFile=str(file))
    while True:
        link, _ = native.accept()
        with link, link.makefile() as io:
            frame = io.readline()
            if not frame: continue
            request = json.loads(frame)
            assert request['binding'] == binding
            if request['op'] == 'inspect':
                if (base / 'hold-inspect').exists():
                    (base / 'inspecting').touch()
                    while (base / 'hold-inspect').exists(): time.sleep(.005)
                observed = 'wrong-leaf' if (base / 'wrong-leaf').exists() else 'leaf'
                answer = dict(op='snapshot', binding=binding, leaf=observed)
                try: link.sendall((json.dumps(answer) + '\n').encode())
                except BrokenPipeError: pass
            else:
                assert request['op'] == 'submit' and request['leaf'] == 'leaf'
                with (base / 'native-input').open('a') as out:
                    print(request['text'], file=out)
                if (base / 'drop-start').exists():
                    answer = dict(op='delivery', id=request['id'], disposition='admitted')
                    link.sendall((json.dumps(answer) + '\n').encode())
                    continue
                hook('begin', 2 if restoring else 5, 1 if restoring else 2)
                print('\033]7501;app=pi:state=working\007', end='', flush=True)
                for disposition in ('admitted', 'started'):
                    answer = dict(op='delivery', id=request['id'], disposition=disposition)
                    link.sendall((json.dumps(answer) + '\n').encode())
threading.Thread(target=deliver, daemon=True).start()
while not (restoring and (base / 'exit-restored').exists()): time.sleep(.01)
if restoring:
    hook('unbind', 3, 1)
"#;
    use std::os::unix::fs::{PermissionsExt, symlink};
    let bin = fixture.path().join("bin");
    let dist = fixture.path().join("@earendil-works/pi-coding-agent/dist");
    std::fs::create_dir(&bin).unwrap();
    std::fs::create_dir_all(dist.join("bundle")).unwrap();
    std::fs::write(dist.join("cli.js"), script).unwrap();
    let bundled = dist.join("bundle/cli.js");
    std::fs::write(&bundled, "#!/bin/sh\nexit 93\n").unwrap();
    std::fs::set_permissions(&bundled, std::fs::Permissions::from_mode(0o700)).unwrap();
    let program = bin.join("pi");
    symlink(&bundled, &program).unwrap();
    let node = bin.join("node");
    std::fs::write(
        &node,
        r#"#!/bin/sh
case "$1" in */runtime.mjs) test -s "$1" || exit 94;; *) exit 95;; esac
shift
if [ "$1" = --check ]; then
    test -f "$2" || exit 96
    printf 'guild-pi-guarded-input-v1\n'
    exit 0
fi
exec /usr/bin/python3 -I "$@"
"#,
    )
    .unwrap();
    std::fs::set_permissions(&node, std::fs::Permissions::from_mode(0o700)).unwrap();
    let path = format!("{}:/usr/bin:/bin", bin.display());
    let terminal = result(call(
        &mut desktop,
        3,
        "agent.open",
        json!({
            "attachment": attached["attachment"], "operation": operation(&attached),
            "command": {"name": "Pi", "session": session, "program": program, "path": path,
                        "cwd": fixture.path(), "geometry": [40, 10], "args": []},
            "agent": {"harness": "pi", "workspace": workspace, "resume": false},
            "record": {"workspace": workspace, "project":Uuid::new_v4(), "task":true, "had_turn":false}
        }),
    ))["terminal"]
        .clone();
    let report = fixture.path().join("report");
    wait_for_file(&report);
    let (binding_socket, report): (String, Value) =
        serde_json::from_slice(&std::fs::read(report).unwrap()).unwrap();
    if let Ok(mut impostor) = UnixStream::connect(binding_socket) {
        let _ = writeln!(impostor, "{report}");
        let mut answer = String::new();
        let _ = std::io::BufRead::read_line(&mut BufReader::new(impostor), &mut answer);
        assert!(
            answer.is_empty(),
            "a different PID received a binding receipt"
        );
    }
    let snapshot = result(call(&mut desktop, 4, "agent.status", json!({})));
    assert!(snapshot["agents"][0]["identity"]["conversation"].is_null());
    std::fs::write(fixture.path().join("bind"), []).unwrap();
    let status = |desktop: &mut BufReader<UnixStream>, expected: Value| {
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        loop {
            let row = result(call(desktop, 4, "agent.status", json!({})))["agents"][0].clone();
            if row["status"] == expected {
                return row;
            }
            assert!(std::time::Instant::now() < deadline, "Pi status: {row}");
            std::thread::sleep(Duration::from_millis(5));
        }
    };
    let waiting = status(&mut desktop, json!({"waiting":"question"}));
    assert_eq!(
        waiting["completion"], 0,
        "unpaired Pi Done is not a completion"
    );
    let blocked = call(
        &mut desktop,
        12,
        "agent.submit",
        json!({
            "attachment": attached["attachment"], "operation": operation(&attached),
            "epoch": waiting["input"]["epoch"], "prompt": "not a permission answer",
            "target": {"boot": snapshot["boot"], "terminal": terminal,
                "workspace": workspace, "harness": "pi", "conversation": report["id"]}
        }),
    );
    assert_eq!(
        blocked["error"]["code"],
        guild_session::server::rpc::ADMISSION_REFUSED
    );
    assert!(!fixture.path().join("native-input").exists());
    std::fs::write(fixture.path().join("begin"), []).unwrap();
    wait_for_file(&fixture.path().join("bound"));
    let done = status(&mut desktop, json!("done"));
    assert_eq!(done["turns"], 1);
    assert_eq!(done["completion"], 1);
    assert_eq!(done["seen"], 0);
    result(call(&mut desktop, 5, "desktop.detach", json!({})));
    drop(desktop);
    drop(writer);

    let writer = state.writer().unwrap();
    let mut desktop = connect(&socket);
    hello(&mut desktop);
    let attached = desktop_attachment(&mut desktop, writer.generation());
    let recovered = result(call(
        &mut desktop,
        3,
        "agent.reconnect",
        json!({"attachment": attached["attachment"], "boot": snapshot["boot"],
               "terminal": terminal, "workspace": workspace, "harness": "pi", "conversation": report["id"]}),
    ));
    assert_eq!(recovered["identity"]["conversation"], report["id"]);
    assert_eq!(recovered["terminal"], terminal);
    assert_eq!(recovered["status"], "done");
    assert_eq!(recovered["completion"], 1);
    assert_eq!(recovered["seen"], 0);
    assert!(server.0.try_wait().unwrap().is_none());
    let params = json!({"attachment": attached["attachment"], "operation": operation(&attached),
        "epoch": recovered["input"]["epoch"], "prompt": "not after disconnect", "target": {
        "boot":snapshot["boot"], "terminal":terminal, "workspace":workspace, "harness":"pi", "conversation":report["id"]
    }});
    let mut expired = params.clone();
    expired["deadline_ms"] = json!(1);
    let expired = call(&mut desktop, 33, "agent.submit", expired);
    assert_eq!(
        expired["error"]["code"],
        guild_session::server::rpc::ADMISSION_REFUSED,
        "{expired}"
    );
    std::fs::write(fixture.path().join("hold-inspect"), "").unwrap();
    write_frame(
        desktop.get_mut(),
        &serde_json::to_vec(&json!({
            "jsonrpc": "2.0", "id": 32, "method": "agent.submit", "params": params,
        }))
        .unwrap(),
    )
    .unwrap();
    wait_for_file(&fixture.path().join("inspecting"));
    desktop
        .get_ref()
        .shutdown(std::net::Shutdown::Write)
        .unwrap();
    std::fs::remove_file(fixture.path().join("hold-inspect")).unwrap();
    let refused: Value =
        serde_json::from_slice(&read_frame(&mut desktop).unwrap().unwrap()).unwrap();
    assert_eq!(
        refused["result"],
        json!({"delivery":"pi", "outcome":"refused"}),
        "{refused}"
    );
    assert!(!fixture.path().join("native-input").exists());
    drop(desktop);
    let mut desktop = connect(&socket);
    result(call(
        &mut desktop,
        1,
        "hello",
        json!({"generations":[1], "build":"fixture", "capabilities":["agent.runtime.v1","agent.launch-policy.v1","command.v1"]}),
    ));
    let attached = desktop_attachment(&mut desktop, writer.generation());
    let send = || {
        json!({"attachment":attached["attachment"], "operation":operation(&attached), "epoch":recovered["input"]["epoch"], "prompt":"Pi λ", "target":{
            "boot":snapshot["boot"], "terminal":terminal, "workspace":workspace, "harness":"pi", "conversation":report["id"]
        }})
    };
    let mut stale = send();
    stale["target"]["conversation"] = json!(Uuid::new_v4());
    assert!(call(&mut desktop, 13, "agent.send", stale)["error"].is_object());
    let mut fence = connect(&socket);
    hello(&mut fence);
    let fence_id = result(call(
        &mut fence,
        2,
        "desktop.fence",
        json!({"attachment":attached["attachment"],"terminal":terminal}),
    ))["fence"]
        .clone();
    let mut cancelled = send();
    cancelled["fence"] = fence_id;
    let inspecting = fixture.path().join("inspecting");
    std::fs::remove_file(&inspecting).unwrap();
    std::fs::write(fixture.path().join("hold-inspect"), "").unwrap();
    write_frame(
        desktop.get_mut(),
        &serde_json::to_vec(
            &json!({"jsonrpc":"2.0","id":38,"method":"agent.send","params":cancelled}),
        )
        .unwrap(),
    )
    .unwrap();
    wait_for_file(&inspecting);
    drop(fence);
    let answer: Value =
        serde_json::from_slice(&read_frame(&mut desktop).unwrap().unwrap()).unwrap();
    assert_eq!(
        answer["result"],
        json!({"delivery":"pi","outcome":"refused"}),
        "{answer}"
    );
    assert_eq!(
        result(call(&mut desktop, 39, "agent.sent", cancelled)),
        answer["result"]
    );
    assert!(!fixture.path().join("native-input").exists());
    std::fs::remove_file(fixture.path().join("hold-inspect")).unwrap();
    let send_once = send();
    assert_eq!(
        result(call(&mut desktop, 14, "agent.send", send_once.clone())),
        json!({"delivery":"pi", "outcome":"started"})
    );
    assert_eq!(
        result(call(&mut desktop, 15, "agent.sent", send_once)),
        json!({"delivery":"pi", "outcome":"started"})
    );
    assert!(call(&mut desktop, 16, "agent.send", send())["error"].is_object());
    assert_eq!(
        std::fs::read_to_string(fixture.path().join("native-input")).unwrap(),
        "Pi λ\n"
    );
    let resume = |conversation: &Value| {
        json!({
            "attachment": attached["attachment"], "operation": operation(&attached),
            "command": {"name": "Pi", "session": session, "program": program, "path": path,
                        "cwd": fixture.path(), "geometry": [40, 10], "args": []},
            "agent": {"harness": "pi", "workspace": workspace, "resume": true, "conversation": conversation},
            "record": {"workspace": workspace, "project": Uuid::new_v4(), "task": true, "had_turn": true}
        })
    };
    let early = call(&mut desktop, 4, "agent.open", resume(&report["id"]));
    assert_eq!(
        early["error"]["code"],
        guild_session::server::rpc::ADMISSION_REFUSED
    );
    result(call(
        &mut desktop,
        5,
        "terminal.close",
        json!({
            "attachment": attached["attachment"], "terminal": terminal, "operation": operation(&attached)
        }),
    ));
    let until = std::time::Instant::now() + Duration::from_secs(5);
    while result(call(&mut desktop, 6, "session.list", json!({})))["sessions"] != json!([]) {
        assert!(
            std::time::Instant::now() < until,
            "previous Pi PTY was not reaped"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(call(&mut desktop, 31, "agent.send", send())["error"].is_object());
    let wrong = call(
        &mut desktop,
        7,
        "agent.open",
        resume(&json!(Uuid::new_v4())),
    );
    assert_eq!(
        wrong["error"]["code"],
        guild_session::server::rpc::ADMISSION_REFUSED
    );
    let resumed = result(call(&mut desktop, 8, "agent.open", resume(&report["id"])));
    assert_ne!(resumed["terminal"], terminal);
    wait_for_file(&fixture.path().join("resumed"));
    assert_ne!(
        std::fs::read_to_string(fixture.path().join("bound")).unwrap(),
        std::fs::read_to_string(fixture.path().join("resumed")).unwrap()
    );
    let inventory = result(call(&mut desktop, 9, "session.list", json!({})));
    assert_eq!(
        inventory["sessions"][0]["agent"]["conversation"],
        report["id"]
    );
    assert_eq!(inventory["sessions"][0]["running"], true);
    let restored_target = json!({"boot": inventory["boot"], "terminal": resumed["terminal"],
        "workspace": workspace, "harness": "pi", "conversation": report["id"]});
    let until = std::time::Instant::now() + Duration::from_secs(4);
    let restored_input = loop {
        let mut params = restored_target.clone();
        params["attachment"] = attached["attachment"].clone();
        let state = result(call(&mut desktop, 17, "agent.reconnect", params));
        if state["status"] == "idle" {
            break state["input"].clone();
        }
        assert!(std::time::Instant::now() < until, "{state}");
        std::thread::sleep(Duration::from_millis(5));
    };
    let restore_input = || {
        json!({"attachment": attached["attachment"],
        "operation": operation(&attached), "target": restored_target,
        "epoch": restored_input["epoch"], "prompt": "restored λ", "restored_pi": true})
    };
    assert_eq!(
        std::fs::read_to_string(fixture.path().join("native-input")).unwrap(),
        "Pi λ\n"
    );
    std::fs::write(fixture.path().join("wrong-leaf"), "").unwrap();
    assert_eq!(
        result(call(&mut desktop, 18, "agent.submit", restore_input())),
        json!({"delivery":"pi", "outcome":"refused"})
    );
    std::fs::remove_file(fixture.path().join("wrong-leaf")).unwrap();
    let submission = restore_input();
    assert_eq!(
        result(call(&mut desktop, 19, "agent.submit", submission.clone())),
        json!({"delivery":"pi", "outcome":"started"})
    );
    assert_eq!(
        result(call(&mut desktop, 20, "agent.delivery", submission)),
        json!({"delivery":"pi", "outcome":"started"})
    );
    assert_eq!(
        std::fs::read_to_string(fixture.path().join("native-input")).unwrap(),
        "Pi λ\nrestored λ\n"
    );
    std::fs::write(fixture.path().join("exit-restored"), "").unwrap();
    let until = std::time::Instant::now() + Duration::from_secs(4);
    loop {
        let inventory = result(call(&mut desktop, 21, "session.list", json!({})));
        if inventory["sessions"][0]["running"] == false {
            assert_eq!(inventory["sessions"][0]["terminal"], resumed["terminal"]);
            break;
        }
        assert!(std::time::Instant::now() < until, "{inventory}");
        std::thread::sleep(Duration::from_millis(5));
    }
    let mut stale = resume(&report["id"]);
    stale["previous"] = restored_target.clone();
    stale["previous"]["terminal"]["generation"] = json!(Uuid::new_v4());
    assert!(call(&mut desktop, 22, "agent.open", stale)["error"].is_object());
    let retained = result(call(&mut desktop, 23, "session.list", json!({})));
    assert_eq!(retained["sessions"][0]["terminal"], resumed["terminal"]);
    std::fs::remove_file(fixture.path().join("exit-restored")).unwrap();
    std::fs::remove_file(fixture.path().join("resumed")).unwrap();
    let mut replace = resume(&report["id"]);
    replace["previous"] = restored_target.clone();
    let mut expired = replace.clone();
    expired["operation"] = operation(&attached);
    expired["options"] = json!({"deadline_ms":1});
    let denied = call(&mut desktop, 35, "agent.open", expired.clone());
    assert_eq!(
        denied["error"]["message"], "continuation deadline expired before launch",
        "{denied}"
    );
    assert_eq!(
        call(&mut desktop, 36, "agent.receipt", expired)["error"],
        denied["error"]
    );
    let retained = result(call(&mut desktop, 37, "session.list", json!({})));
    assert_eq!(retained["sessions"][0]["terminal"], resumed["terminal"]);
    assert!(!fixture.path().join("resumed").exists());
    let unsupported = fixture.path().join("unsupported");
    std::fs::create_dir(&unsupported).unwrap();
    let bare = unsupported.join("pi");
    std::fs::write(&bare, "#!/bin/sh\ntouch bare-pi-started\n").unwrap();
    std::fs::set_permissions(&bare, std::fs::Permissions::from_mode(0o700)).unwrap();
    let mut unqualified = replace.clone();
    unqualified["operation"] = operation(&attached);
    unqualified["command"]["program"] = json!(bare);
    let denied = call(&mut desktop, 33, "agent.open", unqualified);
    assert_eq!(
        denied["error"]["message"],
        "stopped Pi continuation requires the qualified guarded runtime",
        "{denied}"
    );
    let retained = result(call(&mut desktop, 34, "session.list", json!({})));
    assert_eq!(retained["sessions"][0]["terminal"], resumed["terminal"]);
    assert!(!fixture.path().join("bare-pi-started").exists());
    let replaced = result(call(&mut desktop, 24, "agent.open", replace));
    assert_ne!(replaced["terminal"], resumed["terminal"]);
    wait_for_file(&fixture.path().join("resumed"));
    let mut unknown = restore_input();
    unknown["target"]["terminal"] = replaced["terminal"].clone();
    unknown["prompt"] = json!("uncertain λ");
    let mut reconnect = unknown["target"].clone();
    reconnect["attachment"] = attached["attachment"].clone();
    let until = std::time::Instant::now() + Duration::from_secs(4);
    loop {
        let state = result(call(&mut desktop, 26, "agent.reconnect", reconnect.clone()));
        if state["pi_status"] == "idle" {
            unknown["epoch"] = state["input"]["epoch"].clone();
            break;
        }
        assert!(std::time::Instant::now() < until, "{state}");
        std::thread::sleep(Duration::from_millis(5));
    }
    std::fs::write(fixture.path().join("drop-start"), "").unwrap();
    let uncertain = json!({"delivery":"pi", "outcome":{"uncertain":{"admitted":true}}});
    for (id, verb) in [
        (27, "agent.submit"),
        (28, "agent.delivery"),
        (29, "agent.submit"),
    ] {
        assert_eq!(
            result(call(&mut desktop, id, verb, unknown.clone())),
            uncertain
        );
    }
    unknown["operation"] = json!(operation(&attached));
    assert!(call(&mut desktop, 30, "agent.submit", unknown)["error"].is_object());
    assert_eq!(
        std::fs::read_to_string(fixture.path().join("native-input")).unwrap(),
        "Pi λ\nrestored λ\nuncertain λ\n"
    );
    let inventory = result(call(&mut desktop, 25, "session.list", json!({})));
    let legacy = call(
        &mut desktop,
        10,
        "server.stop",
        json!({
            "attachment": attached["attachment"], "operation": operation(&attached),
            "boot": inventory["boot"], "inventory_revision": inventory["inventory_revision"]
        }),
    );
    assert_eq!(
        legacy["error"]["code"],
        guild_session::server::rpc::INVENTORY_CHANGED,
        "{legacy}"
    );
    let inventory = result(call(
        &mut desktop,
        11,
        "server.work",
        json!({"attachment":attached["attachment"]}),
    ));
    assert_eq!(inventory["affected_work"].as_array().unwrap().len(), 1);
    result(call(
        &mut desktop,
        5,
        "server.stop",
        json!({
            "attachment": attached["attachment"], "operation": operation(&attached),
            "boot": inventory["boot"], "inventory_revision": inventory["inventory_revision"]
        }),
    ));
    let until = std::time::Instant::now() + Duration::from_secs(5);
    loop {
        if let Some(status) = server.0.try_wait().unwrap() {
            assert!(status.success());
            break;
        }
        assert!(
            std::time::Instant::now() < until,
            "server did not reap its Pi fixture"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[cfg(target_os = "macos")]
#[test]
#[ignore = "observes macOS power assertions by the real server PID"]
fn only_working_agents_hold_one_assertion_even_while_detached() {
    use std::{process::Command, time::Instant};
    let root = tempfile::tempdir().unwrap();
    let state = StateDirectory::open(root.path()).unwrap();
    let writer = state.writer().unwrap();
    writer
        .set_lifetime(guild_session::server::lifetime::Choice::Never)
        .unwrap();
    let socket = SocketPath::new(&state, std::path::Path::new("/tmp")).unwrap();
    struct Server(std::process::Child);
    impl Drop for Server {
        fn drop(&mut self) {
            if self.0.try_wait().unwrap().is_none() {
                let _ = self.0.kill();
                let _ = self.0.wait();
            }
        }
    }
    let mut server = Server(
        Command::new(env!("CARGO_BIN_EXE_guild-server"))
            .arg("--state-dir")
            .arg(state.path())
            .spawn()
            .unwrap(),
    );
    let pid = server.0.id();
    let observe = |expected| {
        let until = Instant::now() + Duration::from_secs(4);
        loop {
            let out = Command::new("/usr/bin/pmset")
                .args(["-g", "assertions"])
                .output()
                .unwrap();
            assert!(out.status.success());
            let count = String::from_utf8_lossy(&out.stdout)
                .lines()
                .filter(|line| {
                    line.contains(&format!("pid {pid}("))
                        && line.contains("PreventUserIdleSystemSleep")
                })
                .count();
            if count == expected {
                eprintln!("guild-server pid {pid}: {count} idle sleep assertions");
                break;
            }
            assert!(
                Instant::now() < until,
                "server {pid}: {count} assertions, expected {expected}"
            );
            std::thread::sleep(Duration::from_millis(50));
        }
    };
    let mut desktop = connect_starting_server(&socket, Duration::from_secs(3));
    managed_hello(&mut desktop);
    let attached = desktop_attachment(&mut desktop, writer.generation());
    observe(0);
    for (end, action) in [
        (
            "rest",
            r"printf '\033]7501;state=blocked:kind=question\007'; read line",
        ),
        ("exit", "exit 0"),
    ] {
        let session = guild_session::SessionId::new();
        let script = format!(
            r"printf ready; read line; printf accepted; while [ ! -f start ]; do sleep .02; done; printf '\033]7501;state=working\007'; while [ ! -f {end} ]; do sleep .02; done; {action}"
        );
        let opened = result(call(
            &mut desktop,
            3,
            "agent.open",
            json!({
                "attachment": attached["attachment"], "operation":operation(&attached),
                "command":{"name":end,"session":session,"program":"/bin/sh","cwd":state.path(),"geometry":[40,10],"args":["-c",script]},
                "agent":{"harness":"claude","conversation":session.to_string(),"workspace":Uuid::new_v4(),"resume":false}
            }),
        ));
        let target = json!({"attachment":attached["attachment"],"terminal":opened["terminal"]});
        wait_for_screen(&mut desktop, &target, "ready");
        send_projection_input(&mut desktop, &target, &attached);
        wait_for_screen(&mut desktop, &target, "accepted");
    }
    observe(0);
    std::fs::write(state.path().join("start"), []).unwrap();
    let snapshot = |desktop: &mut BufReader<UnixStream>, id: &Value| {
        result(call(
            desktop,
            4,
            "server.work",
            json!({"attachment":id["attachment"]}),
        ))
    };
    let until = Instant::now() + Duration::from_secs(3);
    let before = loop {
        let cut = snapshot(&mut desktop, &attached);
        if cut["affected_work"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|r| r["state"] == "working")
            .count()
            == 2
        {
            break cut;
        }
        assert!(Instant::now() < until, "{cut}");
    };
    observe(1);
    drop(desktop);
    std::fs::write(state.path().join("rest"), b"").unwrap();
    let mut observer = connect(&socket);
    managed_hello(&mut observer);
    let until = Instant::now() + Duration::from_secs(3);
    while !result(call(&mut observer, 6, "agent.status", json!({})))["agents"]
        .as_array()
        .unwrap()
        .iter()
        .any(|r| r["status"].get("waiting").is_some())
    {
        assert!(Instant::now() < until);
    }
    observe(1);
    std::fs::write(state.path().join("exit"), b"").unwrap();
    observe(0);
    let attached = desktop_attachment(&mut observer, writer.generation());
    let after = snapshot(&mut observer, &attached);
    assert_eq!(after["boot"], before["boot"]);
    assert_ne!(after["inventory_revision"], before["inventory_revision"]);
    result(call(
        &mut observer,
        7,
        "server.stop",
        json!({"attachment":attached["attachment"],"operation":operation(&attached),"boot":after["boot"],"inventory_revision":after["inventory_revision"]}),
    ));
    assert!(server.0.wait().unwrap().success());
    observe(0);
}

#[test]
fn managed_status_retains_a_detached_completion_until_the_exact_revision_is_seen() {
    with_server(|state, socket, _| {
        let writer = state.writer().unwrap();
        let fixture = tempfile::tempdir().unwrap();
        let mut desktop = connect(socket);
        managed_hello(&mut desktop);
        let attached = desktop_attachment(&mut desktop, writer.generation());
        let session = guild_session::SessionId::new();
        let terminal = result(call(
            &mut desktop,
            3,
            "agent.open",
            json!({
                "attachment": attached["attachment"],
                "operation": {"epoch": attached["epoch"], "nonce": Uuid::new_v4()},
                "command": {
                    "name": "Claude", "session": session, "program": "/bin/sh",
                    "cwd": fixture.path(), "geometry": [40, 10],
                    "args": ["-c", r"while [ ! -f complete ]; do sleep .01; done; printf '\033]7501;state=working\007\033]7501;state=blocked:kind=question\007\033]7501;state=done\007'; IFS= read -r line"]
                },
                "agent": {
                    "harness": "claude", "conversation": session.to_string(), "workspace": Uuid::new_v4(),
                    "resume": false
                }
            }),
        ))["terminal"].clone();
        let before = result(call(&mut desktop, 4, "agent.status", json!({})));
        assert_eq!(before["agents"][0]["status"], "idle");
        result(call(&mut desktop, 5, "desktop.detach", json!({})));
        drop(desktop);

        std::fs::write(fixture.path().join("complete"), b"").unwrap();
        let mut observer = connect(socket);
        managed_hello(&mut observer);
        let until = std::time::Instant::now() + Duration::from_millis(300);
        let mut id = 2;
        let done = loop {
            let status = result(call(&mut observer, id, "agent.status", json!({})));
            id += 1;
            if status["agents"][0]["status"] == "done" {
                break status;
            }
            assert!(
                std::time::Instant::now() < until,
                "never saw detached completion"
            );
            std::thread::sleep(Duration::from_millis(5));
        };
        assert_eq!(done["agents"][0]["turns"], 1);
        assert_eq!(done["agents"][0]["terminal"], terminal);
        assert_eq!(done["agents"][0]["completion"], 1);
        drop(observer);

        let mut replacement = connect(socket);
        managed_hello(&mut replacement);
        let attached = desktop_attachment(&mut replacement, writer.generation());
        let after = result(call(&mut replacement, 3, "agent.status", json!({})));
        assert_eq!(after, done);
        let mut seen = json!({
            "attachment": attached["attachment"], "terminal": terminal, "completion": 0
        });
        assert_eq!(
            result(call(&mut replacement, 4, "agent.seen", seen.clone())),
            false
        );
        assert_eq!(
            result(call(&mut replacement, 5, "agent.status", json!({}))),
            done
        );
        seen["completion"] = json!(1);
        assert_eq!(
            result(call(&mut replacement, 6, "agent.seen", seen.clone())),
            true
        );
        assert_eq!(result(call(&mut replacement, 7, "agent.seen", seen)), false);
        let read = result(call(&mut replacement, 8, "agent.status", json!({})));
        assert_eq!(read["agents"][0]["status"], "idle");
        assert_eq!(read["agents"][0]["turns"], 1);
        assert_eq!(read["agents"][0]["completion"], 1);
        assert_eq!(read["agents"][0]["seen"], 1);
        assert_eq!(read["agents"][0]["notified"], 0);
        let notification = json!({
            "attachment": attached["attachment"], "terminal": terminal, "completion": 1
        });
        assert_eq!(
            result(call(
                &mut replacement,
                9,
                "agent.notified",
                notification.clone()
            )),
            true
        );
        assert_eq!(
            result(call(&mut replacement, 10, "agent.notified", notification)),
            false
        );
        result(call(&mut replacement, 11, "desktop.detach", json!({})));
        let mut observer = connect(socket);
        managed_hello(&mut observer);
        let notified = result(call(&mut observer, 2, "agent.status", json!({})));
        assert_eq!(notified["agents"][0]["notified"], 1);
        assert_eq!(notified["agents"][0]["status"], "idle");
    });
}

#[test]
fn managed_hook_accepts_only_the_current_runtime_and_its_bound_conversation() {
    with_server(|state, socket, _| {
        let writer = state.writer().unwrap();
        let fixture = tempfile::tempdir().unwrap();
        let mut desktop = connect(socket);
        managed_hello(&mut desktop);
        let attached = desktop_attachment(&mut desktop, writer.generation());
        let session = guild_session::SessionId::new();
        let terminal = result(call(&mut desktop, 3, "agent.open", json!({
            "attachment": attached["attachment"],
            "operation": {"epoch": attached["epoch"], "nonce": Uuid::new_v4()},
            "command": {
                "name": "Claude", "session": session, "program": "/bin/sh",
                "cwd": fixture.path(), "geometry": [40, 10],
                "args": ["-c", "printf '%s\\n%s\\n' \"$GUILD_HOOK_SOCKET\" \"$GUILD_RUNTIME\" > door; IFS= read -r line"]
            },
            "agent": {
                "harness": "claude", "conversation": session.to_string(), "workspace": Uuid::new_v4(),
                "resume": false
            }
        })))["terminal"].clone();
        let door = fixture.path().join("door");
        let until = std::time::Instant::now() + Duration::from_secs(2);
        while !door.exists() {
            assert!(std::time::Instant::now() < until);
            std::thread::sleep(Duration::from_millis(5));
        }
        let launch = std::fs::read_to_string(door).unwrap();
        let mut launch = launch.lines();
        let hook_socket = std::path::Path::new(launch.next().unwrap());
        assert_ne!(hook_socket, socket.path());
        let runtime: Uuid = launch.next().unwrap().parse().unwrap();
        assert_ne!(json!(runtime), terminal["generation"]);
        let envelope = json!({
            "guild_session": session, "guild_runtime": runtime,
            "session_id": session, "hook_event_name": "SessionStart"
        });
        let post = |payload: Value| post_hook(hook_socket, &payload);
        assert_eq!(post(envelope.clone()), 204);
        for (field, wrong) in [
            ("guild_session", json!(Uuid::new_v4())),
            ("guild_runtime", json!(Uuid::new_v4())),
            ("session_id", json!(Uuid::new_v4())),
            ("guild_runtime", Value::Null),
        ] {
            let mut rejected = envelope.clone();
            rejected[field] = wrong;
            assert_eq!(post(rejected), 403, "{field}");
        }
        let mut wrong_harness = envelope;
        wrong_harness["codex_session"] = json!(session);
        assert_eq!(post(wrong_harness), 403);
    });
}

#[test]
fn an_opencode_hook_binds_only_one_conversation_to_its_runtime() {
    with_server(|state, socket, _| {
        let writer = state.writer().unwrap();
        let fixture = tempfile::tempdir().unwrap();
        let mut desktop = connect(socket);
        managed_hello(&mut desktop);
        let attached = desktop_attachment(&mut desktop, writer.generation());
        let session = guild_session::SessionId::new();
        result(call(
            &mut desktop,
            3,
            "agent.open",
            json!({
                "attachment": attached["attachment"],
                "operation": {"epoch": attached["epoch"], "nonce": Uuid::new_v4()},
                "command": {
                    "name": "OpenCode", "session": session, "program": "/bin/sh",
                    "cwd": fixture.path(), "geometry": [40, 10],
                    "args": ["-c", "printf '%s\\n%s\\n' \"$GUILD_HOOK_SOCKET\" \"$GUILD_RUNTIME\" > door; IFS= read -r line"]
                },
                "agent": {"harness": "open_code", "workspace": Uuid::new_v4(), "resume": false}
            }),
        ));
        let door = fixture.path().join("door");
        let until = std::time::Instant::now() + Duration::from_secs(2);
        let launch = loop {
            if let Ok(text) = std::fs::read_to_string(&door)
                && text.lines().count() == 2
            {
                break text;
            }
            assert!(std::time::Instant::now() < until);
            std::thread::sleep(Duration::from_millis(5));
        };
        let mut launch = launch.lines();
        let hook_socket = std::path::Path::new(launch.next().unwrap());
        let mut payload = json!({
            "guild_session": session, "guild_runtime": launch.next().unwrap(),
            "session_id": session, "opencode_event": "session", "oc_session": "ses_exactTestID"
        });
        assert_eq!(post_hook(hook_socket, &payload), 204);
        payload["oc_session"] = json!("ses_differentTestID");
        assert_eq!(post_hook(hook_socket, &payload), 403);
        let snapshot = result(call(&mut desktop, 4, "agent.status", json!({})));
        assert_eq!(
            snapshot["agents"][0]["identity"]["conversation"],
            "ses_exactTestID"
        );
    });
}

#[test]
fn codex_identity_is_committed_only_for_a_qualified_root_rollout() {
    const PRIVATE_HOME: &str = "GUILD_TEST_PRIVATE_CODEX_IDENTITY";
    if std::env::var_os(PRIVATE_HOME).is_none() {
        let home = tempfile::tempdir().unwrap();
        let result = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "codex_identity_is_committed_only_for_a_qualified_root_rollout",
            ])
            .env(PRIVATE_HOME, "1")
            .env("CODEX_HOME", home.path())
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{}\n{}",
            String::from_utf8_lossy(&result.stdout),
            String::from_utf8_lossy(&result.stderr)
        );
        return;
    }
    with_server(|state, socket, _| {
        let writer = state.writer().unwrap();
        let fixture = tempfile::tempdir().unwrap();
        let cwd = fixture.path().canonicalize().unwrap();
        let mut desktop = connect(socket);
        managed_hello(&mut desktop);
        let attached = desktop_attachment(&mut desktop, writer.generation());
        let session = guild_session::SessionId::new();
        result(call(
            &mut desktop,
            3,
            "agent.open",
            json!({
                "attachment": attached["attachment"],
                "operation": {"epoch": attached["epoch"], "nonce": Uuid::new_v4()},
                "command": {
                    "name": "Codex", "session": session, "program": "/bin/sh",
                    "cwd": cwd, "geometry": [40, 10],
                    "args": ["-c", "printf '%s\\n%s\\n' \"$GUILD_HOOK_SOCKET\" \"$GUILD_RUNTIME\" > door; IFS= read -r line"]
                },
                "agent": {"harness": "codex", "workspace": Uuid::new_v4(), "resume": false}
            }),
        ));
        let until = std::time::Instant::now() + Duration::from_secs(2);
        let launch = loop {
            if let Ok(text) = std::fs::read_to_string(cwd.join("door"))
                && text.lines().count() == 2
            {
                break text;
            }
            assert!(std::time::Instant::now() < until);
            std::thread::sleep(Duration::from_millis(5));
        };
        let mut launch = launch.lines();
        let hook_socket = std::path::Path::new(launch.next().unwrap());
        let runtime = launch.next().unwrap();
        let identities = state
            .path()
            .join("conversation-identities")
            .join(session.to_string());
        let sessions = std::path::PathBuf::from(std::env::var_os("CODEX_HOME").unwrap())
            .join("sessions/2026/12/25");
        std::fs::create_dir_all(&sessions).unwrap();
        let mut conversation = Uuid::new_v4();
        let write_rollout = |id: Uuid, source: Value| {
            let path = sessions.join(format!("rollout-2026-12-25T00-00-00-{id}.jsonl"));
            std::fs::write(
                &path,
                format!(
                    "{}\n",
                    json!({"type":"session_meta","payload":{"id": id, "cwd":cwd, "source":source}})
                ),
            )
            .unwrap();
            path
        };
        let mut hook = json!({
            "guild_session": session, "guild_runtime": runtime, "session_id": session,
            "hook_event_name": "SessionStart", "codex_session": conversation,
            "transcript_path": write_rollout(conversation, json!({"subagent": "review"}))
        });
        assert_eq!(post_hook(hook_socket, &hook), 403);
        assert!(!identities.exists());
        conversation = Uuid::new_v4();
        hook["codex_session"] = json!(conversation);
        hook["transcript_path"] = json!(write_rollout(conversation, json!("cli")));
        hook["guild_runtime"] = json!(Uuid::new_v4());
        assert_eq!(post_hook(hook_socket, &hook), 403);
        assert!(!identities.exists());
        hook["guild_runtime"] = json!(runtime);
        let mut turn = hook.clone();
        turn["hook_event_name"] = json!("PermissionRequest");
        turn["turn_id"] = json!(Uuid::new_v4());
        turn["tool_name"] = json!("Bash");
        turn["request_id"] = json!("approval-1");
        assert_eq!(post_hook(hook_socket, &turn), 403, "not yet bound");
        assert_eq!(post_hook(hook_socket, &hook), 204);
        let mut stale = turn.clone();
        stale["guild_runtime"] = json!(Uuid::new_v4());
        assert_eq!(post_hook(hook_socket, &stale), 403);
        let mut other = turn.clone();
        let other_conversation = Uuid::new_v4();
        other["codex_session"] = json!(other_conversation);
        other["transcript_path"] = json!(write_rollout(other_conversation, json!("cli")));
        assert_eq!(post_hook(hook_socket, &other), 403);
        let mut wrong_rollout = turn.clone();
        wrong_rollout["transcript_path"] = other["transcript_path"].clone();
        assert_eq!(post_hook(hook_socket, &wrong_rollout), 403);
        assert_eq!(post_hook(hook_socket, &turn), 204);
        let rollout = std::path::Path::new(hook["transcript_path"].as_str().unwrap());
        std::fs::rename(rollout, rollout.with_extension("old")).unwrap();
        write_rollout(conversation, json!("cli"));
        assert_eq!(
            post_hook(hook_socket, &turn),
            403,
            "rollout replaced in place"
        );
        assert_eq!(
            post_hook(hook_socket, &hook),
            403,
            "duplicate start cannot rebind rollout"
        );
        let persisted: Value = serde_json::from_slice(
            &std::fs::read(identities.join(format!("{conversation}.json"))).unwrap(),
        )
        .unwrap();
        assert_eq!(
            persisted,
            json!({"guild_session": session, "codex_session": conversation})
        );
        let snapshot = result(call(&mut desktop, 4, "agent.status", json!({})));
        assert_eq!(
            snapshot["agents"][0]["identity"]["conversation"],
            json!(conversation)
        );
    });
}

#[test]
fn notification_reply_can_be_recovered_without_advancing_unread_state() {
    use guild_session::server::rpc::{OPERATION_CONFLICT, UNKNOWN_OUTCOME};
    with_server(|state, socket, _| {
        let writer = state.writer().unwrap();
        let fixture = tempfile::tempdir().unwrap();
        let mut desktop = connect(socket);
        managed_hello(&mut desktop);
        let attached = desktop_attachment(&mut desktop, writer.generation());
        let session = guild_session::SessionId::new();
        let terminal = result(call(&mut desktop, 3, "agent.open", json!({
            "attachment": attached["attachment"], "operation": operation(&attached),
            "command": {
                "name": "Claude", "session": session, "program": "/bin/sh",
                "cwd": fixture.path(), "geometry": [40, 10],
                "args": ["-c", r"printf '\033]7501;state=working\007\033]7501;state=done\007'; IFS= read -r line"]
            },
            "agent": {"harness":"claude", "conversation":session, "workspace":Uuid::new_v4(), "resume":false}
        })))["terminal"].clone();
        let until = std::time::Instant::now() + Duration::from_secs(4);
        loop {
            let status = result(call(&mut desktop, 4, "agent.status", json!({})));
            if status["agents"][0]["completion"] == 1 {
                break;
            }
            assert!(
                std::time::Instant::now() < until,
                "PTY did not report completion: {status}"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
        let mut notice = json!({"attachment":attached["attachment"], "operation":operation(&attached),
            "terminal":terminal, "completion":1});
        assert_eq!(
            call(
                &mut desktop,
                5,
                "agent.notification.receipt",
                notice.clone()
            )["error"]["code"],
            UNKNOWN_OUTCOME
        );
        write_frame(
            desktop.get_mut(),
            &serde_json::to_vec(&json!({
                "jsonrpc":"2.0", "id":6, "method":"agent.notification", "params":notice
            }))
            .unwrap(),
        )
        .unwrap();
        let mut observer = connect(socket);
        managed_hello(&mut observer);
        let until = std::time::Instant::now() + Duration::from_secs(2);
        loop {
            let status = result(call(&mut observer, 2, "agent.status", json!({})));
            if status["agents"][0]["notified"] == 1 {
                assert_eq!(status["agents"][0]["seen"], 0);
                assert_eq!(status["agents"][0]["status"], "done");
                break;
            }
            assert!(
                std::time::Instant::now() < until,
                "notification did not settle: {status}"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
        drop(desktop);
        let mut replacement = connect(socket);
        managed_hello(&mut replacement);
        let attached = desktop_attachment(&mut replacement, writer.generation());
        notice["attachment"] = attached["attachment"].clone();
        assert_eq!(
            result(call(
                &mut replacement,
                3,
                "agent.notification.receipt",
                notice.clone()
            )),
            true
        );
        let mut changed = notice.clone();
        changed["completion"] = json!(0);
        assert_eq!(
            call(&mut replacement, 4, "agent.notification.receipt", changed)["error"]["code"],
            OPERATION_CONFLICT
        );
        notice["operation"] = operation(&attached);
        assert_eq!(
            result(call(&mut replacement, 5, "agent.notification", notice)),
            false
        );
    });
}

#[test]
fn a_hidden_job_survives_reattach_and_recovers_its_original_receipt() {
    use guild_session::server::rpc::{OPERATION_CONFLICT, UNKNOWN_OUTCOME};
    use std::os::unix::fs::PermissionsExt;
    let fixture = tempfile::tempdir().unwrap();
    let cwd = fixture.path().canonicalize().unwrap();
    let archive_viewer = cwd.join("archive-viewer");
    std::fs::write(
        &archive_viewer,
        "#!/bin/sh\n[ \"$1\" = --warm ] && exit 0\nprintf '%s\\n' \"$@\" > viewed\nprintf 'archive-view-only\\n'\n",
    )
    .unwrap();
    std::fs::set_permissions(&archive_viewer, std::fs::Permissions::from_mode(0o700)).unwrap();
    warm_fixture(&archive_viewer);
    with_server(|state, socket, _| {
        let writer = state.writer().unwrap();
        let mut desktop = connect(socket);
        managed_hello(&mut desktop);
        let attach = desktop_attachment(&mut desktop, writer.generation());
        let owner = guild_session::SessionId::new();
        let caller = result(call(
            &mut desktop,
            3,
            "terminal.open",
            json!({
                "attachment":attach["attachment"], "operation":operation(&attach),
                "command":{"name":"Owner","session":owner,"program":"/bin/sh","cwd":cwd,
                    "geometry":[40,10],"args":["-c","IFS= read -r line"]}
            }),
        ))["terminal"]
            .clone();
        let project = Uuid::new_v4();
        let mut start = json!({"attachment":attach["attachment"],"operation":operation(&attach),
            "caller":caller,"owner":owner,"project":project,
            "context":{"program_cwd":cwd,"root_path":cwd.join("long-context/".repeat(100))},
            "spec":{"version":1,"request_id":"same-job","program":"/bin/sh","cwd":cwd,
                "title":"Fixture Job","target":{"kind":"session","id":owner},
                "archive_viewer":{"directory":cwd,"program":archive_viewer},
                "args":["-c","printf '%s\\n' \"$$\" >> launches; printf 'retained-job-output\\n'; while [ ! -f release ]; do sleep .01; done; exit 7"]}
        });
        assert_eq!(
            call(&mut desktop, 4, "job.receipt", start.clone())["error"]["code"],
            UNKNOWN_OUTCOME
        );
        write_frame(
            desktop.get_mut(),
            &serde_json::to_vec(
                &json!({"jsonrpc":"2.0","id":5,"method":"job.start","params":start}),
            )
            .unwrap(),
        )
        .unwrap();
        wait_for_file(&cwd.join("launches"));
        drop(desktop);
        let mut desktop = connect(socket);
        managed_hello(&mut desktop);
        let attach = desktop_attachment(&mut desktop, writer.generation());
        start["attachment"] = attach["attachment"].clone();
        let recovered = result(call(&mut desktop, 3, "job.receipt", start.clone()));
        assert_eq!(recovered["receipt"]["state"], "running");
        let mut changed = start.clone();
        changed["spec"]["title"] = json!("Other descriptor");
        assert_eq!(
            call(&mut desktop, 4, "job.receipt", changed)["error"]["code"],
            OPERATION_CONFLICT
        );
        let id = recovered["receipt"]["id"].clone();
        let mut scope = json!({"attachment":attach["attachment"],"caller":caller,"owner":owner,"project":project,"job":id,"target":{"kind":"session","id":owner}});
        result(call(&mut desktop, 5, "job.show", scope.clone()));
        result(call(&mut desktop, 6, "job.hide", scope.clone()));
        let overlay_id = format!("terminal-{}", id.as_str().unwrap());
        let hidden = result(call(
            &mut desktop,
            7,
            "overlay.get",
            json!({"attachment":attach["attachment"],"session":owner,"id":overlay_id}),
        ));
        assert_eq!(hidden["visible"], false);
        assert_eq!(hidden["content"], json!({"kind":"terminal","job":id}));
        let running = result(call(&mut desktop, 8, "job.status", scope.clone()));
        assert_eq!(running["receipt"]["state"], "running");
        assert_eq!(running["terminal"], recovered["terminal"]);
        result(call(&mut desktop, 9, "desktop.detach", json!({})));
        drop(desktop);
        std::fs::write(cwd.join("release"), []).unwrap();
        let mut desktop = connect(socket);
        managed_hello(&mut desktop);
        let attach = desktop_attachment(&mut desktop, writer.generation());
        scope["attachment"] = attach["attachment"].clone();
        let by = std::time::Instant::now() + Duration::from_secs(4);
        loop {
            let ending = result(call(&mut desktop, 10, "job.status", scope.clone()));
            if ending["receipt"]["state"] == "exited" {
                assert_eq!(ending["receipt"]["exit_code"], 7);
                assert_eq!(ending["receipt"]["presentation"], "hidden");
                assert_eq!(ending["terminal"], recovered["terminal"]);
                break;
            }
            assert!(
                std::time::Instant::now() < by,
                "job did not finish: {ending}"
            );
            std::thread::sleep(Duration::from_millis(15));
        }
        let job_target =
            json!({"attachment":attach["attachment"],"terminal":recovered["terminal"]});
        wait_for_screen(&mut desktop, &job_target, "retained-job-output");
        let mut close = job_target;
        close["operation"] = operation(&attach);
        assert_eq!(
            call(&mut desktop, 10, "terminal.close", close)["error"]["code"],
            guild_session::server::rpc::ADMISSION_REFUSED
        );
        let moved = json!({"attachment":attach["attachment"],"job":id,"action":"show","expected_target":scope["target"],"target":{"kind":"pane","id":guild_session::PaneId::new()}});
        let after = result(call(&mut desktop, 11, "job.native", moved.clone()));
        let mut stale = moved.clone();
        stale["target"]["id"] = json!(guild_session::PaneId::new());
        assert_eq!(
            call(&mut desktop, 12, "job.native", stale)["error"]["code"],
            guild_session::server::rpc::ADMISSION_REFUSED,
            "a stale native Show moved the job"
        );
        let retained = result(call(&mut desktop, 13, "job.status", scope.clone()));
        assert_eq!(retained["receipt"]["target"], moved["target"]);
        assert_eq!(retained["receipt"]["owner"], json!(owner));
        assert_eq!(retained["terminal"], after["terminal"]);
        assert_eq!(
            call(&mut desktop, 12, "job.show", scope)["error"]["code"],
            guild_session::server::rpc::ADMISSION_REFUSED
        );
        let native = json!({"attachment":attach["attachment"], "job":id, "action":"release"});
        let mut observer = connect(socket);
        managed_hello(&mut observer);
        assert_eq!(
            call(&mut observer, 2, "job.native", native.clone())["error"]["code"],
            guild_session::server::rpc::NOT_QUALIFIED
        );
        let deleted = result(call(&mut desktop, 11, "job.native", native));
        assert_eq!(deleted["receipt"]["output_deleted"], true);
        assert_eq!(deleted["receipt"]["presentation"], "closed");
        assert_eq!(deleted["receipt"]["exit_code"], 7);
        assert!(deleted["terminal"].is_null());
        let archive = json!({"attachment":attach["attachment"], "operation":operation(&attach), "source":id,
            "target":{"kind":"pane","id":guild_session::PaneId::new()}});
        assert_eq!(
            call(&mut desktop, 12, "job.archive.receipt", archive.clone())["error"]["code"],
            UNKNOWN_OUTCOME
        );
        let viewer = result(call(&mut desktop, 13, "job.archive", archive.clone()));
        let saved = result(call(&mut desktop, 14, "job.archive.receipt", archive));
        assert_eq!(viewer["receipt"]["id"], saved["receipt"]["id"]);
        assert_ne!(viewer["receipt"]["id"], id);
        wait_for_file(&cwd.join("viewed"));
        assert_eq!(
            std::fs::read_to_string(cwd.join("viewed")).unwrap(),
            format!("view\n--archive\n{}\n", cwd.display())
        );
        assert_eq!(
            std::fs::read_to_string(cwd.join("launches"))
                .unwrap()
                .lines()
                .count(),
            1
        );
    });
}

fn fixture_shell(
    desktop: &mut BufReader<UnixStream>,
    attach: &Value,
    cwd: &std::path::Path,
    script: &str,
) -> Value {
    result(call(desktop, 3, "terminal.open", json!({
        "attachment":attach["attachment"],"operation":operation(attach),
        "command":{"name":"Owner","program":"/bin/sh","cwd":cwd,"geometry":[40,10],"args":["-c", script]}
    })))["terminal"].clone()
}

fn fixture_job(
    attach: &Value,
    caller: &Value,
    cwd: &std::path::Path,
    id: &str,
    script: &str,
) -> Value {
    json!({"attachment":attach["attachment"],"operation":operation(attach),
        "caller":caller,"owner":caller["session"],"project":Uuid::new_v4(),
        "spec":{"version":1,"request_id":id,"program":"/bin/sh","cwd":cwd,
            "title":id,"target":{"kind":"session","id":caller["session"]},"args":["-c",script]}})
}

#[test]
fn eof_before_the_job_reservation_is_saved_refuses_only_the_new_job() {
    use std::{fs, os::unix::fs::OpenOptionsExt, time::Instant};
    with_server(|state, socket, _| {
        let writer = state.writer().unwrap();
        let mut desktop = connect(socket);
        managed_hello(&mut desktop);
        let attached = desktop_attachment(&mut desktop, writer.generation());
        let cwd = state.path();
        let shell = fixture_shell(&mut desktop, &attached, cwd, "read line");
        let mut params = fixture_job(
            &attached,
            &shell,
            cwd,
            "pending",
            "touch unexpected; read line",
        );
        // With a backup present the ordered writer reads the previous bytes before rename.
        let fifo = cwd.join("server-jobs.json");
        fs::write(cwd.join("server-jobs.json.bak"), []).unwrap();
        let path = std::ffi::CString::new(fifo.as_os_str().as_encoded_bytes()).unwrap();
        assert_eq!(unsafe { libc::mkfifo(path.as_ptr(), 0o600) }, 0);
        let request = json!({"jsonrpc":"2.0","id":4,"method":"job.start","params":params});
        write_frame(desktop.get_mut(), &serde_json::to_vec(&request).unwrap()).unwrap();
        let until = Instant::now() + Duration::from_secs(2);
        let gate = loop {
            match fs::OpenOptions::new()
                .write(true)
                .custom_flags(libc::O_NONBLOCK)
                .open(&fifo)
            {
                Ok(gate) => break gate,
                Err(e) if e.raw_os_error() == Some(libc::ENXIO) && Instant::now() < until => {
                    std::thread::yield_now()
                }
                Err(e) => panic!("reservation never reached the writer: {e}"),
            }
        };
        drop(desktop);
        fs::remove_file(&fifo).unwrap();
        drop(gate);
        let mut second = connect(socket);
        managed_hello(&mut second);
        let again = desktop_attachment(&mut second, writer.generation());
        params["attachment"] = again["attachment"].clone();
        let reply = call(&mut second, 5, "job.receipt", params);
        assert_eq!(
            reply["error"]["code"],
            guild_session::server::rpc::ADMISSION_REFUSED,
            "{reply}"
        );
        let list = result(call(&mut second, 6, "session.list", json!({})));
        assert_eq!(list["sessions"].as_array().unwrap().len(), 1);
        assert_eq!(list["sessions"][0]["terminal"], shell);
        assert_eq!(list["sessions"][0]["running"], true);
        assert!(!cwd.join("unexpected").exists());
    });
}

#[test]
fn retained_job_streams_do_not_exhaust_live_terminals_and_release_frees_one_slot() {
    with_server(|state, socket, _| {
        let fixture = tempfile::tempdir().unwrap();
        let cwd = fixture.path().canonicalize().unwrap();
        let writer = state.writer().unwrap();
        let mut desktop = connect(socket);
        managed_hello(&mut desktop);
        let attach = desktop_attachment(&mut desktop, writer.generation());
        let owner = fixture_shell(&mut desktop, &attach, &cwd, "read line");
        let start = |n| {
            fixture_job(
                &attach,
                &owner,
                &cwd,
                &format!("saved-{n}"),
                &format!("printf retained-{n}; exit 7"),
            )
        };
        let mut saved = Vec::new();
        for n in 0..31 {
            let request = start(n);
            let job = result(call(&mut desktop, 4, "job.start", request.clone()));
            assert!(job["terminal"].is_object(), "{job}");
            saved.push((request, job));
        }
        let deadline = std::time::Instant::now() + Duration::from_secs(8);
        for (request, job) in &saved {
            let scope = json!({"attachment":attach["attachment"],"caller":owner,"owner":owner["session"],
                "project":request["project"],"job":job["receipt"]["id"]});
            loop {
                let row = result(call(&mut desktop, 5, "job.status", scope.clone()));
                if row["receipt"]["exit_code"] == 7 {
                    break;
                }
                assert!(std::time::Instant::now() < deadline, "{row}");
                std::thread::sleep(Duration::from_millis(5));
            }
        }
        let shell = fixture_shell(&mut desktop, &attach, &cwd, "printf still-live; read line");
        let target =
            |terminal: &Value| json!({"attachment":attach["attachment"],"terminal":terminal});
        wait_for_screen(&mut desktop, &target(&shell), "still-live");
        let last = result(call(&mut desktop, 6, "job.start", start(31)));
        assert!(last["terminal"].is_object(), "{last}");
        let overflow = fixture_job(&attach, &owner, &cwd, "overflow", "touch unexpected");
        assert_eq!(
            call(&mut desktop, 7, "job.start", overflow)["error"]["code"],
            guild_session::server::rpc::ADMISSION_REFUSED
        );
        let (original, first) = &saved[0];
        let mut retry = original.clone();
        retry["operation"] = operation(&attach);
        let same = result(call(&mut desktop, 8, "job.start", retry));
        assert_eq!(same["terminal"], first["terminal"]);
        wait_for_screen(&mut desktop, &target(&first["terminal"]), "retained-0");
        let released = result(call(
            &mut desktop,
            9,
            "job.native",
            json!({"attachment":attach["attachment"],"job":first["receipt"]["id"],"action":"release"}),
        ));
        assert_eq!(released["receipt"]["exit_code"], 7);
        assert_eq!(released["receipt"]["output_deleted"], true);
        assert!(released["terminal"].is_null());
        let next = result(call(&mut desktop, 10, "job.start", start(32)));
        wait_for_screen(&mut desktop, &target(&next["terminal"]), "retained-32");
        wait_for_screen(&mut desktop, &target(&saved[1].1["terminal"]), "retained-1");
        assert!(!cwd.join("unexpected").exists());
    });
}

#[test]
fn confirmed_close_releases_only_the_sessions_surfaces_and_keeps_job_output() {
    with_server(|state, socket, _| {
        let fixture = tempfile::tempdir().unwrap();
        let cwd = fixture.path().canonicalize().unwrap();
        let writer = state.writer().unwrap();
        let mut desktop = connect(socket);
        managed_hello(&mut desktop);
        let attach = desktop_attachment(&mut desktop, writer.generation());
        let owner = fixture_shell(
            &mut desktop,
            &attach,
            &cwd,
            "while [ ! -f end ]; do sleep .01; done",
        );
        let neighbor = fixture_shell(&mut desktop, &attach, &cwd, "read line");
        let surface = |terminal: &Value, id: &str, total: usize| {
            json!({"attachment":attach["attachment"],
            "session":terminal["session"],"id":id,"title":"Text","total":total})
        };
        let keep = surface(&neighbor, "keep", 0);
        result(call(&mut desktop, 4, "overlay.text.begin", keep.clone()));
        let running = result(call(
            &mut desktop,
            5,
            "job.start",
            fixture_job(
                &attach,
                &owner,
                &cwd,
                "running",
                "printf live-output; read line",
            ),
        ));
        let saved = result(call(
            &mut desktop,
            6,
            "job.start",
            fixture_job(
                &attach,
                &owner,
                &cwd,
                "saved",
                "printf saved-output; exit 7",
            ),
        ));
        let jobs = || json!({"attachment":attach["attachment"],"offset":0});
        let by = std::time::Instant::now() + Duration::from_secs(4);
        loop {
            let page = result(call(&mut desktop, 7, "job.list", jobs()));
            if page["jobs"]
                .as_array()
                .unwrap()
                .iter()
                .any(|row| row["receipt"]["exit_code"] == 7)
            {
                break;
            }
            assert!(std::time::Instant::now() < by, "{page}");
            std::thread::sleep(Duration::from_millis(5));
        }
        let build = surface(&owner, "build", 0);
        result(call(&mut desktop, 8, "overlay.text.begin", build.clone()));
        result(call(&mut desktop, 9, "overlay.hide", build.clone()));
        for i in 0..60 {
            result(call(
                &mut desktop,
                10,
                "overlay.text.begin",
                surface(&owner, &format!("owner-{i}"), 0),
            ));
        }
        let refused = guild_session::server::rpc::ADMISSION_REFUSED;
        assert_eq!(
            call(
                &mut desktop,
                11,
                "overlay.text.begin",
                surface(&neighbor, "extra", 0)
            )["error"]["code"],
            refused
        );
        let pending = result(call(
            &mut desktop,
            12,
            "overlay.text.begin",
            surface(&owner, "pending", 1),
        ));
        std::fs::write(cwd.join("end"), []).unwrap();
        let wait_owner = |desktop: &mut BufReader<UnixStream>, expected: Option<bool>| {
            let by = std::time::Instant::now() + Duration::from_secs(4);
            loop {
                let list = result(call(desktop, 13, "session.list", json!({})));
                let row = list["sessions"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .find(|row| row["terminal"] == owner);
                if row.map(|entry| entry["running"].as_bool().unwrap()) == expected {
                    break;
                }
                assert!(std::time::Instant::now() < by, "{list}");
                std::thread::sleep(Duration::from_millis(5));
            }
        };
        wait_owner(&mut desktop, Some(false));
        assert_eq!(
            result(call(&mut desktop, 14, "overlay.get", build.clone()))["visible"],
            false
        );
        result(call(
            &mut desktop,
            15,
            "terminal.close",
            json!({"attachment":attach["attachment"],"operation":operation(&attach),"terminal":owner}),
        ));
        wait_owner(&mut desktop, None);
        assert_eq!(
            call(&mut desktop, 16, "overlay.get", build)["error"]["code"],
            refused,
            "closed owner retained build"
        );
        result(call(
            &mut desktop,
            17,
            "overlay.text.begin",
            surface(&neighbor, "build", 0),
        ));
        assert_eq!(
            call(
                &mut desktop,
                18,
                "overlay.text.part",
                json!({"attachment":attach["attachment"],"transfer":pending["transfer"],"offset":0,"bytes":"WA=="})
            )["error"]["code"],
            refused
        );
        result(call(&mut desktop, 19, "overlay.get", keep));
        let page = result(call(&mut desktop, 20, "job.list", jobs()));
        for (job, state, text) in [
            (running, "running", "live-output"),
            (saved, "exited", "saved-output"),
        ] {
            let row = page["jobs"]
                .as_array()
                .unwrap()
                .iter()
                .find(|row| row["terminal"] == job["terminal"])
                .unwrap();
            assert_eq!(row["receipt"]["state"], state);
            assert_eq!(row["receipt"]["presentation"], "closed");
            wait_for_screen(
                &mut desktop,
                &json!({"attachment":attach["attachment"], "terminal":row["terminal"]}),
                text,
            );
        }
        for i in 0..62 {
            result(call(
                &mut desktop,
                21,
                "overlay.text.begin",
                surface(&neighbor, &format!("free-{i}"), 0),
            ));
        }
    });
}

#[test]
fn overlay_limits_are_shared_and_text_survives_reconnecting() {
    use base64::Engine as _;
    use guild_session::{overlay::MAX_TEXT_BYTES, server::handshake::PASTE_PART_BYTES};
    with_server(|state, socket, _| {
        let fixture = tempfile::tempdir().unwrap();
        let writer = state.writer().unwrap();
        let mut desktop = connect(socket);
        managed_hello(&mut desktop);
        let attach = desktop_attachment(&mut desktop, writer.generation());
        let session = guild_session::SessionId::new();
        result(call(
            &mut desktop,
            3,
            "terminal.open",
            json!({
                "attachment":attach["attachment"], "operation":operation(&attach),
                "command":{"name":"Owner","session":session,"program":"/bin/sh","cwd":fixture.path(),
                    "geometry":[40,10],"args":["-c","IFS= read -r line"]}
            }),
        ));
        let prepare = |id: &str, size| {
            json!({"attachment":attach["attachment"], "session":session,
            "id":id, "title":"Log", "total":size})
        };
        assert_eq!(
            call(
                &mut desktop,
                4,
                "overlay.text.begin",
                prepare("too-long", MAX_TEXT_BYTES + 1)
            )["error"]["code"],
            -32602
        );
        let text = "λ".repeat(MAX_TEXT_BYTES / "λ".len());
        let transfer = result(call(
            &mut desktop,
            5,
            "overlay.text.begin",
            prepare("text", text.len()),
        ))["transfer"]
            .clone();
        let mut offset = 0;
        for part in text.as_bytes().chunks(PASTE_PART_BYTES) {
            let response = result(call(
                &mut desktop,
                6,
                "overlay.text.part",
                json!({
                    "attachment":attach["attachment"], "transfer":transfer, "offset":offset,
                    "bytes":base64::engine::general_purpose::STANDARD.encode(part)
                }),
            ));
            offset += part.len();
            assert_eq!(response["complete"], offset == text.len());
        }
        for i in 1..64 {
            result(call(
                &mut desktop,
                7,
                "overlay.text.begin",
                prepare(&format!("log-{i}"), 0),
            ));
        }
        assert_eq!(
            call(
                &mut desktop,
                8,
                "overlay.text.begin",
                prepare("too-many", 0)
            )["error"]["code"],
            guild_session::server::rpc::ADMISSION_REFUSED
        );
        result(call(&mut desktop, 9, "desktop.detach", json!({})));
        let mut desktop = connect(socket);
        managed_hello(&mut desktop);
        let attach = desktop_attachment(&mut desktop, writer.generation());
        let mut overlay = json!({"attachment":attach["attachment"],"session":session,"id":"text"});
        let saved = result(call(&mut desktop, 3, "overlay.get", overlay.clone()));
        assert_eq!(saved["content"]["text"], text);
        assert_eq!(saved["visible"], false);
        overlay["session"] = json!(guild_session::SessionId::new());
        assert_eq!(
            call(&mut desktop, 4, "overlay.get", overlay)["error"]["code"],
            guild_session::server::rpc::ADMISSION_REFUSED
        );
    });
}

fn post_hook(hook_socket: &std::path::Path, payload: &Value) -> u16 {
    let stream = UnixStream::connect(hook_socket).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    let mut connection = BufReader::new(stream);
    let bytes = serde_json::to_vec(payload).unwrap();
    write!(
        connection.get_mut(),
        "POST /hook HTTP/1.1\r\nContent-Length: {}\r\n\r\n",
        bytes.len()
    )
    .unwrap();
    connection.get_mut().write_all(&bytes).unwrap();
    let mut line = String::new();
    std::io::BufRead::read_line(&mut connection, &mut line).unwrap();
    line.split_whitespace().nth(1).unwrap().parse().unwrap()
}

#[test]
fn a_reused_epoch_reports_its_remaining_admission_time() {
    with_server(|state, socket, ended| {
        let writer = state.writer().unwrap();
        let mut desktop = connect(socket);
        hello(&mut desktop);
        let attached = desktop_attachment(&mut desktop, writer.generation());
        let renewed = result(call(
            &mut desktop,
            3,
            "desktop.epoch",
            json!({
                "attachment": attached["attachment"]
            }),
        ));
        assert_eq!(renewed["epoch"], attached["epoch"]);
        let first = attached["admission_ms"]
            .as_u64()
            .expect("Attach announces admission lifetime");
        let next = renewed["admission_ms"]
            .as_u64()
            .expect("Refresh announces admission lifetime");
        assert!(next > 0 && next <= first && first <= 30_000);
        drop(desktop);
        ended.recv_timeout(Duration::from_secs(4)).unwrap();
    });
}

#[test]
fn desktop_connection_opens_reads_and_reattaches_a_shell() {
    use guild_session::server::client::{Client, Command};
    with_server(|state, socket, _| {
        let writer = state.writer().unwrap();
        let fixture = tempfile::tempdir().unwrap();
        let expected = Identity {
            machine: "fixture-machine".into(),
            state: "fixture-state".into(),
        };
        let stop = guild_session::transport::Stop::new().unwrap();
        let mut client =
            Client::connect(socket, &expected, writer.generation(), stop.clone()).unwrap();
        let terminal = client
            .open(&Command {
                program: "/bin/sh".into(),
                path: None,
                cwd: fixture.path().into(),
                name: "Shell".into(),
                session: None,
                args: vec![
                    "-c".into(),
                    r#"stty -echo; printf '\033]2;ready\007'; IFS= read -r line; printf '%s\033]2;received\007' "$line"; IFS= read -r unused"#.into(),
                ],
                geometry: [40, 10],
                display: Default::default(),
            proxy: None,
            })
            .unwrap();
        let boot = client.endpoint().boot;
        let mut view = Projection::default();
        client.baseline(terminal, &mut view).unwrap();
        assert!(view.is_live());
        let until = std::time::Instant::now() + Duration::from_secs(2);
        while view.current().unwrap().header.title.as_deref() != Some("ready") {
            client.delta(terminal, &mut view, || ()).unwrap();
            assert!(std::time::Instant::now() < until);
        }
        client.input(terminal, b"desktop-shell\n").unwrap();
        let until = std::time::Instant::now() + Duration::from_secs(2);
        while view.current().unwrap().header.title.as_deref() != Some("received") {
            client.delta(terminal, &mut view, || ()).unwrap();
            assert!(std::time::Instant::now() < until);
        }
        let before = view.current().unwrap().clone();
        assert!(before.rows[0].plain_text().starts_with("desktop-shell"));
        client.detach().unwrap();
        view.invalidate();
        let stop = guild_session::transport::Stop::new().unwrap();
        let mut client = Client::connect(socket, &expected, writer.generation(), stop).unwrap();
        assert_eq!(client.endpoint().boot, boot);
        assert_eq!(client.inventory().unwrap().sessions[0].terminal, terminal);
        client.baseline(terminal, &mut view).unwrap();
        assert_eq!(view.current(), Some(&before));
        client.close(terminal).unwrap();
    });
}

#[test]
fn an_idle_greeted_peer_expires_without_disturbing_the_desktop() {
    with_server(|state, socket, _| {
        let writer = state.writer().unwrap();
        let mut desktop = connect(socket);
        hello(&mut desktop);
        desktop_attachment(&mut desktop, writer.generation());
        let mut idle = connect(socket);
        let endpoint = hello(&mut idle)["endpoint"].clone();
        idle.get_ref()
            .set_read_timeout(Some(Duration::from_secs(7)))
            .unwrap();
        assert!(read_frame(&mut idle).unwrap().is_none());
        assert_eq!(
            result(call(&mut desktop, 3, "session.list", json!({})))["boot"],
            endpoint["boot"]
        );
    });
}

#[test]
fn a_custom_terminal_proxy_is_applied_to_a_disposable_pty() {
    use guild_session::{
        network::{Mode, Network, Scope},
        server::client::{Client, Command, TerminalProxy},
        transport::Stop,
    };
    const CHILD: &str = "GUILD_TEST_SERVER_INHERITED_PROXY";
    if std::env::var_os(CHILD).is_none() {
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "a_custom_terminal_proxy_is_applied_to_a_disposable_pty",
                "--nocapture",
            ])
            .env(CHILD, "1")
            .env("ALL_PROXY", "http://upper.fixture.invalid:4567")
            .env("all_proxy", "http://lower.fixture.invalid:4567")
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        return;
    }
    with_server(|state, socket, _| {
        let writer = state.writer().unwrap();
        let cwd = tempfile::tempdir().unwrap();
        let identity = Identity {
            machine: "fixture-machine".into(),
            state: "fixture-state".into(),
        };
        let mut client =
            Client::connect(socket, &identity, writer.generation(), Stop::new().unwrap()).unwrap();
        let policy = Network {
            mode: Mode::Custom,
            address: "http://fixture.invalid:4567".into(),
            bypass: "local.fixture.invalid".into(),
            ..Network::default()
        };
        let proxy = policy.policy(Scope::Terminal).unwrap().unwrap();
        let mut check = |script: &str, title: &str, proxy| {
            let terminal = client
                .open(&Command {
                    name: "Shell".into(),
                    session: None,
                    program: "/bin/sh".into(),
                    path: None,
                    cwd: cwd.path().into(),
                    args: vec!["-c".into(), script.into()],
                    geometry: [40, 3],
                    display: Default::default(),
                    proxy,
                })
                .unwrap();
            let mut view = Projection::default();
            client.baseline(terminal, &mut view).unwrap();
            let until = std::time::Instant::now() + Duration::from_secs(3);
            while view.current().unwrap().header.title.as_deref() != Some(title) {
                assert!(
                    std::time::Instant::now() < until,
                    "PTY did not report {title}"
                );
                client.delta(terminal, &mut view, || ()).unwrap();
                std::thread::sleep(Duration::from_millis(5));
            }
            client.close(terminal).unwrap();
        };
        check(
            r#"if [ "$ALL_PROXY" = 'http://upper.fixture.invalid:4567' ] && [ "$all_proxy" = 'http://lower.fixture.invalid:4567' ]; then printf '\033]2;proxy-inherited\007'; fi; read -r _"#,
            "proxy-inherited",
            None,
        );
        check(
            r#"if [ "$HTTP_PROXY" = 'http://fixture.invalid:4567' ] && [ "$http_proxy" = "$HTTP_PROXY" ] && [ "$HTTPS_PROXY" = "$HTTP_PROXY" ] && [ "$https_proxy" = "$HTTP_PROXY" ] && [ "$NO_PROXY" = "$no_proxy" ] && [ -z "${ALL_PROXY+x}${all_proxy+x}" ]; then case ",$NO_PROXY," in *,local.fixture.invalid,*) printf '\033]2;proxy-applied\007';; esac; fi; read -r _"#,
            "proxy-applied",
            Some(TerminalProxy::new(&proxy)),
        );
    });
}

#[test]
fn ordinary_login_shell_reports_its_working_directory_and_command_boundaries() {
    use guild_session::{
        server::client::{Client, Command},
        transport::Stop,
    };
    with_server(|state, socket, _| {
        let writer = state.writer().unwrap();
        let start = tempfile::tempdir().unwrap();
        let next = start.path().join("next dir");
        std::fs::create_dir(&next).unwrap();
        let endpoint = Identity {
            machine: "fixture-machine".into(),
            state: "fixture-state".into(),
        };
        let mut client =
            Client::connect(socket, &endpoint, writer.generation(), Stop::new().unwrap()).unwrap();
        let terminal = client
            .open(&Command {
                program: "/bin/zsh".into(),
                path: None,
                cwd: start.path().into(),
                name: "Shell".into(),
                session: None,
                args: vec!["-l".into()],
                geometry: [80, 15],
                display: Default::default(),
                proxy: None,
            })
            .unwrap();
        let mut view = Projection::default();
        client.baseline(terminal, &mut view).unwrap();
        let until = std::time::Instant::now() + Duration::from_secs(3);
        while !view.current().unwrap().header.integrated {
            assert!(
                std::time::Instant::now() < until,
                "login shell did not report its first prompt"
            );
            client.delta(terminal, &mut view, || ()).unwrap();
            std::thread::sleep(Duration::from_millis(5));
        }
        client
            .input(terminal, b"cd 'next dir'; print diary.txt; false\r")
            .unwrap();
        let expected = next.canonicalize().unwrap();
        let until = std::time::Instant::now() + Duration::from_secs(3);
        loop {
            client.delta(terminal, &mut view, || ()).unwrap();
            let screen = view.current().unwrap();
            if screen
                .header
                .cwd
                .as_deref()
                .is_some_and(|p| std::path::Path::new(p) == expected)
                && screen
                    .rows
                    .iter()
                    .any(|row| row.commands.iter().any(|command| command.status == Some(1)))
            {
                break;
            }
            assert!(
                std::time::Instant::now() < until,
                "command boundary or working directory was missing"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
        client.close(terminal).unwrap();
    });
}

#[cfg(target_os = "macos")]
#[test]
fn signed_bundled_processes_hold_the_same_installation_until_both_exit() {
    use guild_session::{
        server::client::Client,
        transport::Stop,
        update::{bundle, installation},
    };
    use std::{
        fs,
        path::Path,
        process::{Child, Command, Stdio},
        sync::atomic::AtomicBool,
        time::Instant,
    };

    struct Owner(Child);
    impl Owner {
        fn exit(&mut self) -> std::process::ExitStatus {
            let until = Instant::now() + Duration::from_secs(5);
            loop {
                if let Some(status) = self.0.try_wait().unwrap() {
                    return status;
                }
                assert!(Instant::now() < until, "bundled server did not exit");
                std::thread::sleep(Duration::from_millis(10));
            }
        }
    }
    impl Drop for Owner {
        fn drop(&mut self) {
            if self.0.try_wait().is_ok_and(|status| status.is_none()) {
                let _ = self.0.kill();
                let _ = self.0.wait();
            }
        }
    }

    let root = tempfile::tempdir().unwrap();
    let app = root.path().join("Guild.app");
    let bin = app.join("Contents/MacOS");
    let resources = app.join("Contents/Resources");
    fs::create_dir_all(&bin).unwrap();
    fs::create_dir_all(&resources).unwrap();
    fs::write(resources.join("session-server"), b"1\n").unwrap();
    fs::write(app.join("Contents/Info.plist"), r#"<?xml version="1.0"?><plist version="1.0"><dict><key>CFBundleIdentifier</key><string>dev.guild.desktop</string><key>CFBundleExecutable</key><string>guild-desktop</string><key>CFBundlePackageType</key><string>APPL</string><key>LSMinimumSystemVersion</key><string>13.0</string></dict></plist>"#).unwrap();
    let cancel = AtomicBool::new(false);
    let sign = |path: &Path| {
        bundle::tool(
            "/usr/bin/codesign",
            &[
                "--force".as_ref(),
                "--sign".as_ref(),
                "-".as_ref(),
                path.as_os_str(),
            ],
            &cancel,
        )
        .unwrap();
    };
    for name in ["guild-desktop", "guild", "guild-server"] {
        let path = bin.join(name);
        fs::copy(env!("CARGO_BIN_EXE_guild-server"), &path).unwrap();
        sign(&path);
    }
    let helper = bin.join("guild-menu");
    let source = root.path().join("menu.c");
    fs::write(
        &source,
        r#"
#include <stdio.h>
#include <string.h>
#include <unistd.h>
int main(int argc, char **argv) {
    if (argc == 2 && !strcmp(argv[1], "--warm")) return 0;
    if (argc != 4 || chdir(argv[2])) return 1;
    dprintf(0, "{\"op\":\"work\",\"seq\":1,\"boot\":\"%s\"}\n", argv[1]);
    char reply[256];
    if (!fgets(reply, sizeof reply, stdin) || !strstr(reply, "\"rows\":[]")) return 2;
    FILE *w = fopen("menu-boots", "a");
    if (!w) return 3;
    fprintf(w, "%s\n", argv[1]);
    fclose(w);
    return 0;
}
"#,
    )
    .unwrap();
    bundle::tool(
        "/usr/bin/clang",
        &[source.as_os_str(), "-o".as_ref(), helper.as_os_str()],
        &cancel,
    )
    .unwrap();
    fs::write(resources.join("session-menu"), b"1\n").unwrap();
    sign(&helper);
    sign(&app);
    let server = bundle::verified_server(&app, &cancel).unwrap();
    warm_fixture(&helper);
    // Without --state-dir the copied server exits before touching the installation lock.
    let warm = Command::new(&server).output().unwrap();
    assert!(
        !warm.status.success() && String::from_utf8_lossy(&warm.stderr).contains("--state-dir")
    );
    let prepare = |name: &str| {
        let state = StateDirectory::open(&root.path().join(name)).unwrap();
        let expected = Endpoint::local(&state, "fixture").unwrap();
        let socket = SocketPath::new(&state, Path::new("/tmp")).unwrap();
        let writer = state.writer().unwrap();
        let mut command = Command::new(&server);
        command.arg("--state-dir").arg(state.path());
        (command, expected, socket, writer)
    };
    let launch = |name: &str| {
        let (mut command, endpoint, socket, writer) = prepare(name);
        let gate = installation::launch(&app).unwrap();
        let mut owner = Owner(command.stdin(gate).spawn().unwrap());
        drop(command);
        let until = Instant::now() + Duration::from_secs(5);
        let client = loop {
            match Client::connect(
                &socket,
                &endpoint.identity,
                writer.generation(),
                Stop::new().unwrap(),
            ) {
                Ok(client) => break client,
                Err(error) => {
                    assert!(
                        owner.0.try_wait().unwrap().is_none(),
                        "server exited before attach: {error}"
                    );
                    assert!(Instant::now() < until, "server did not attach: {error}");
                    std::thread::sleep(Duration::from_millis(10));
                }
            }
        };
        (owner, client, writer)
    };

    let replacement = installation::Replacement::acquire(&app).unwrap();
    assert!(installation::launch(&app).is_err());
    let mut direct = Owner(prepare("unfenced").0.stdin(Stdio::null()).spawn().unwrap());
    assert!(!direct.exit().success());
    drop(replacement);

    let (mut first, mut first_client, _first_writer) = launch("first");
    let (mut second, mut second_client, _second_writer) = launch("second");
    assert_ne!(first_client.endpoint().boot, second_client.endpoint().boot);
    let deadline = Instant::now() + Duration::from_secs(10);
    for (name, boot) in [
        ("first", first_client.endpoint().boot),
        ("second", second_client.endpoint().boot),
    ] {
        loop {
            let boots =
                fs::read_to_string(root.path().join(name).join("menu-boots")).unwrap_or_default();
            if boots.lines().count() >= 2 {
                assert!(boots.lines().all(|line| line == boot.to_string()));
                break;
            }
            assert!(
                Instant::now() < deadline,
                "accessory was not relaunched for {name}"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    }
    assert!(installation::Replacement::acquire(&app).is_err());
    let inventory = first_client.work().unwrap();
    first_client
        .guarded_stop(inventory.boot, inventory.inventory_revision)
        .unwrap();
    assert!(first.exit().success());
    assert!(installation::Replacement::acquire(&app).is_err());
    let inventory = second_client.work().unwrap();
    second_client
        .guarded_stop(inventory.boot, inventory.inventory_revision)
        .unwrap();
    assert!(second.exit().success());
    drop(installation::Replacement::acquire(&app).unwrap());

    let (mut crashed, _client, _writer) = launch("crashed");
    crashed.0.kill().unwrap();
    assert!(!crashed.exit().success());
    assert!(matches!(
        installation::Replacement::acquire(&app),
        Err(installation::Blocked::RestartMac)
    ));
}

#[test]
fn a_saved_lifetime_applies_to_this_boot_and_survives_desktop_loss() {
    with_server(|state, socket, ended| {
        let writer = state.writer().unwrap();
        let mut desktop = connect(socket);
        let welcome = hello(&mut desktop);
        let boot = &welcome["endpoint"]["boot"];
        let attached = call(
            &mut desktop,
            2,
            "desktop.attach",
            json!({"writer": writer.generation()}),
        )["result"]
            .clone();
        let params = json!({"attachment":attached["attachment"], "boot":boot});
        let initial = call(&mut desktop, 3, "server.lifetime", params.clone());
        assert_eq!(initial["result"]["choice"], "minute", "{initial}");
        let saved = json!({"revision":Uuid::new_v4(),"choice":"never"});
        std::fs::write(state.path().join("server-lifetime.json"), saved.to_string()).unwrap();
        let change = json!({"attachment":attached["attachment"],"boot":boot,"operation":operation(&attached),"saved":saved});
        let reply = call(&mut desktop, 4, "server.applyLifetime", change.clone());
        assert_eq!(reply["result"], saved, "{reply}");
        assert_eq!(
            call(&mut desktop, 5, "server.applyLifetime", change)["result"],
            saved
        );
        drop(desktop);
        assert_eq!(
            ended.recv_timeout(GRACE * 2),
            Err(mpsc::RecvTimeoutError::Timeout)
        );
        let mut desktop = connect(socket);
        assert_eq!(hello(&mut desktop)["endpoint"]["boot"], *boot);
        let attached = desktop_attachment(&mut desktop, writer.generation());
        // Lose the response to a different durable choice, then detach again
        // immediately after rename, before the owner has received Never.
        let hour = writer
            .set_lifetime(guild_session::server::lifetime::Choice::Hour)
            .unwrap();
        let request = json!({"jsonrpc":"2.0","id":6,"method":"server.applyLifetime","params":{
            "attachment":attached["attachment"],"boot":boot,"operation":operation(&attached),"saved":hour
        }});
        write_frame(desktop.get_mut(), &serde_json::to_vec(&request).unwrap()).unwrap();
        assert!(!std::io::BufRead::fill_buf(&mut desktop).unwrap().is_empty());
        drop(desktop);
        let mut desktop = connect(socket);
        assert_eq!(hello(&mut desktop)["endpoint"]["boot"], *boot);
        let again = desktop_attachment(&mut desktop, writer.generation());
        let observed = result(call(
            &mut desktop,
            7,
            "server.lifetime",
            json!({"attachment":again["attachment"],"boot":boot}),
        ));
        assert_eq!(observed, json!(hour));
        let committed = writer
            .set_lifetime(guild_session::server::lifetime::Choice::Never)
            .unwrap();
        drop(desktop);
        assert_eq!(
            ended.recv_timeout(GRACE * 2),
            Err(mpsc::RecvTimeoutError::Timeout)
        );
        let mut desktop = connect(socket);
        assert_eq!(hello(&mut desktop)["endpoint"]["boot"], *boot);
        assert_eq!(state.lifetime().unwrap(), committed);
        let attached = call(
            &mut desktop,
            2,
            "desktop.attach",
            json!({"writer": writer.generation()}),
        )["result"]
            .clone();
        assert_eq!(
            result(call(
                &mut desktop,
                8,
                "server.lifetime",
                json!({"attachment":attached["attachment"], "boot":boot})
            )),
            json!(committed)
        );
        let inventory = result(call(
            &mut desktop,
            3,
            "server.work",
            json!({"attachment":attached["attachment"]}),
        ));
        let reply = call(
            &mut desktop,
            4,
            "server.stop",
            json!({"attachment":attached["attachment"],"operation":operation(&attached),"boot":boot,"inventory_revision":inventory["inventory_revision"]}),
        );
        assert_eq!(reply["result"]["stopping"], true, "{reply}");
        ended.recv_timeout(Duration::from_secs(3)).unwrap();
    });
}

#[test]
fn a_forged_menu_ticket_cannot_attach_or_extend_the_server_clock() {
    with_server(|state, socket, ended| {
        let writer = state.writer().unwrap();
        let mut desktop = connect(socket);
        let welcome = hello(&mut desktop);
        let reply = call(
            &mut desktop,
            2,
            "desktop.attach",
            json!({
                "writer": writer.generation(), "boot": welcome["endpoint"]["boot"], "ticket": Uuid::new_v4()
            }),
        );
        assert_eq!(
            reply["error"]["code"],
            guild_session::server::rpc::NOT_QUALIFIED
        );
        ended.recv_timeout(GRACE * 3).unwrap();
    });
}

#[test]
fn hello_and_one_shot_requests_do_not_pin_the_published_server() {
    with_server(|state, socket, ended| {
        let mut client = connect(socket);
        let denied = call(&mut client, 1, "session.list", json!({}));
        assert_eq!(denied["error"]["code"], -32001);
        drop(client);
        let mut client = connect(socket);
        let welcome = hello(&mut client);
        assert_eq!(welcome["generation"], 1);
        let methods = welcome["methods"].as_array().unwrap();
        assert!(methods.contains(&json!("session.list")));
        assert!(methods.contains(&json!("terminal.open")));
        assert_eq!(welcome["capabilities"], json!([]));
        assert_eq!(
            call(&mut client, 2, "session.list", json!({}))["result"]["sessions"],
            json!([])
        );
        ended
            .recv_timeout(GRACE * 3)
            .expect("server hung without an interactive attachment");
        assert!(!socket.path().exists());
        let new_owner = state.runtime().unwrap();
        new_owner.retire().unwrap();
    });
}

#[test]
fn only_a_qualified_desktop_pins_the_server_and_reconnect_cancels_grace() {
    with_server(|state, socket, ended| {
        let writer = state.writer().unwrap();
        let mut unqualified = connect(socket);
        hello(&mut unqualified);
        assert_eq!(
            call(
                &mut unqualified,
                2,
                "desktop.attach",
                json!({"writer": Uuid::new_v4()})
            )["error"]["code"],
            -32002
        );
        let mut desktop = connect(socket);
        let first_boot = hello(&mut desktop)["endpoint"]["boot"].clone();
        let first = call(
            &mut desktop,
            2,
            "desktop.attach",
            json!({"writer": writer.generation()}),
        );
        assert!(first["result"]["attachment"].is_string(), "{first}");
        let mut other = connect(socket);
        hello(&mut other);
        assert_eq!(
            call(
                &mut other,
                2,
                "desktop.attach",
                json!({"writer": writer.generation()})
            )["error"]["code"],
            -32003
        );
        assert_eq!(
            ended.recv_timeout(GRACE * 2),
            Err(mpsc::RecvTimeoutError::Timeout)
        );
        assert_eq!(
            call(&mut desktop, 3, "desktop.detach", json!({}))["result"],
            json!(null)
        );
        drop(desktop);
        let mut desktop = connect(socket);
        assert_eq!(hello(&mut desktop)["endpoint"]["boot"], first_boot);
        let second = call(
            &mut desktop,
            2,
            "desktop.attach",
            json!({"writer": writer.generation()}),
        );
        assert!(second["result"]["attachment"].is_string());
        assert_ne!(
            first["result"]["attachment"],
            second["result"]["attachment"]
        );
        assert_eq!(
            ended.recv_timeout(GRACE * 2),
            Err(mpsc::RecvTimeoutError::Timeout)
        );
        drop(desktop);
        ended
            .recv_timeout(GRACE * 3)
            .expect("server hung after final disconnect");
    });
}

#[test]
fn a_peer_with_an_incomplete_hello_does_not_block_other_connections_or_teardown() {
    with_server(|_, socket, ended| {
        let mut partial = connect(socket);
        partial
            .get_mut()
            .write_all(b"Content-Length: 120\r\n\r\n{")
            .unwrap();
        let mut client = connect(socket);
        assert_eq!(hello(&mut client)["generation"], 1);
        ended
            .recv_timeout(GRACE * 3)
            .expect("shutdown waited for the peer");
        assert!(read_frame(&mut partial).unwrap().is_none());
    });
}

#[test]
fn a_retried_open_keeps_one_pty_and_returns_the_original_runtime() {
    with_server(|state, socket, ended| {
        let fixture = tempfile::tempdir().unwrap();
        let starts = fixture.path().join("starts");
        let writer = state.writer().unwrap();
        let mut desktop = connect(socket);
        hello(&mut desktop);
        let attach = call(
            &mut desktop,
            2,
            "desktop.attach",
            json!({"writer": writer.generation()}),
        );
        let epoch = &attach["result"]["epoch"];
        let mut request = json!({
            "attachment": attach["result"]["attachment"],
            "operation": {"epoch": epoch, "nonce": Uuid::new_v4()},
            "command": {
                "name": "Disposable terminal",
                "program": "/bin/sh",
                "args": ["-c", "printf 'started\\n' >> \"$1\"; IFS= read -r unused", "fixture", starts],
                "cwd": fixture.path(),
                "geometry": [80, 24]
            }
        });
        let opened = call(&mut desktop, 3, "terminal.open", request.clone());
        assert!(
            opened["result"]["terminal"]["generation"].is_string(),
            "{opened}"
        );
        let repeated = call(&mut desktop, 4, "terminal.open", request.clone());
        assert_eq!(repeated["result"], opened["result"]);
        request["command"]["name"] = json!("Different intent");
        let conflict = call(&mut desktop, 5, "terminal.open", request);
        assert_eq!(conflict["error"]["code"], -32007);
        let inventory = call(&mut desktop, 6, "session.list", json!({}));
        assert_eq!(inventory["result"]["sessions"].as_array().unwrap().len(), 1);
        let until = std::time::Instant::now() + Duration::from_secs(2);
        while !starts.exists() && std::time::Instant::now() < until {
            std::thread::sleep(Duration::from_millis(5));
        }
        drop(desktop);
        ended.recv_timeout(Duration::from_secs(4)).unwrap();
        assert_eq!(std::fs::read_to_string(starts).unwrap(), "started\n");
    });
}

#[test]
fn a_complete_screen_unlocks_input_and_reattach_keeps_the_same_pty() {
    with_server(|state, socket, ended| {
        let fixture = tempfile::tempdir().unwrap();
        let writer = state.writer().unwrap();
        let mut desktop = connect(socket);
        hello(&mut desktop);
        let attached = desktop_attachment(&mut desktop, writer.generation());
        let opened = call(
            &mut desktop,
            3,
            "terminal.open",
            json!({
                "attachment": attached["attachment"], "operation": operation(&attached),
                "command": {"name": "Read fixture", "program": "/bin/sh", "cwd": fixture.path(),
                    "geometry": [80, 24], "args": ["-c", "stty -echo; printf 'ready:%s' $$; while IFS= read -r word; do printf '\\nseen:%s\\033[?2004h' \"$word\"; done"] }
            }),
        );
        let terminal = &opened["result"]["terminal"];
        assert!(terminal.is_object(), "{opened}");
        let target = json!({"attachment": attached["attachment"], "terminal": terminal});
        let begin = result(call(&mut desktop, 4, "terminal.attach", target.clone()));
        assert_eq!(begin["kind"], "begin");
        let mut premature = target.clone();
        premature["operation"] = operation(&attached);
        premature["bytes"] = json!("cHJlbWF0dXJlCg==");
        assert_eq!(
            call(&mut desktop, 5, "terminal.input", premature)["error"]["code"],
            -32009
        );
        let mut ack = target.clone();
        ack["transfer"] = begin["transfer"].clone();
        ack["revision"] = begin["header"]["revision"].clone();
        assert_eq!(
            call(&mut desktop, 6, "terminal.ack", ack)["error"]["code"],
            -32009
        );
        let (original, base) = wait_for_screen(&mut desktop, &target, "ready:");
        let mut input = target.clone();
        input["operation"] = operation(&attached);
        input["bytes"] = json!("ZnJlc2gK");
        assert_eq!(
            result(call(&mut desktop, 9, "terminal.input", input))["accepted"],
            true
        );
        let mut from = target.clone();
        from["base"] = base.clone();
        let until = std::time::Instant::now() + Duration::from_secs(2);
        let delta = loop {
            let update = result(call(&mut desktop, 11, "terminal.delta", from.clone()));
            if update["kind"] != "unchanged" {
                break update;
            }
            assert!(
                std::time::Instant::now() < until,
                "terminal did not consume input"
            );
            std::thread::sleep(Duration::from_millis(5));
        };
        assert_eq!(delta["kind"], "delta");
        assert_eq!(delta["base"], base);
        assert_eq!(delta["header"]["modes"]["bracketed_paste"], true);
        let changed: Vec<guild_session::server::screen::Row> =
            serde_json::from_value(delta["rows"].clone()).unwrap();
        assert!(
            changed
                .iter()
                .any(|row| row.plain_text().contains("seen:fresh"))
        );
        assert_eq!(
            call(&mut desktop, 12, "terminal.delta", from)["error"]["code"],
            -32009
        );
        let mut refused = target.clone();
        refused["operation"] = operation(&attached);
        refused["bytes"] = json!("bG9zdAo=");
        assert_eq!(
            call(&mut desktop, 13, "terminal.input", refused)["error"]["code"],
            -32009
        );
        drop(desktop);

        let mut desktop = connect(socket);
        hello(&mut desktop);
        let reattached = desktop_attachment(&mut desktop, writer.generation());
        let target = json!({"attachment": reattached["attachment"], "terminal": terminal});
        let (screen, _) = wait_for_screen(&mut desktop, &target, "seen:fresh");
        assert_eq!(screen.lines().next(), original.lines().next());
        assert!(!screen.contains("premature"));
        let mut resize = target.clone();
        resize["operation"] = operation(&reattached);
        resize["geometry"] = json!([100, 30]);
        result(call(&mut desktop, 14, "terminal.resize", resize));
        let resized = result(call(&mut desktop, 15, "terminal.attach", target.clone()));
        assert_eq!(resized["header"]["geometry"], json!([100, 30]));
        drop(desktop);
        ended.recv_timeout(Duration::from_secs(4)).unwrap();
        state.runtime().unwrap().retire().unwrap();
    });
}

#[test]
fn projected_history_and_semantics_survive_an_alternate_screen_round_trip() {
    with_server(|state, socket, ended| {
        let fixture = tempfile::tempdir().unwrap();
        let writer = state.writer().unwrap();
        let mut desktop = connect(socket);
        hello(&mut desktop);
        let attached = desktop_attachment(&mut desktop, writer.generation());
        let script = r#"
            stty -echo
            printf '\033]7;file:///first\007\033]133;A\007\033]8;id=old;https://example.test/old\007old\033]8;;\007\033]133;C\007\n'
            printf '12345678901界é\nready\n'
            IFS= read -r unused
            printf '\033[?2026hfirst\n\033]133;D;7\007\033]7;file:///next\007\033]7501;state=working\007last\033]2;update\007\033[?2026l'
            IFS= read -r unused
            printf '\033[?1049h\033]7;file:///alternate\007alternate\033]2;alternate\007'
            IFS= read -r unused
            printf '\033[?1049l\033]2;returned\007'
            IFS= read -r unused
        "#;
        let opened = result(call(
            &mut desktop,
            3,
            "terminal.open",
            json!({
                "attachment": attached["attachment"], "operation": operation(&attached),
                "command": {"name":"Projection", "program":"/bin/sh", "cwd":fixture.path(),
                    "geometry":[12,3], "args":["-c", script]}
            }),
        ));
        let target = json!({"attachment": attached["attachment"], "terminal": opened["terminal"]});
        let mut projected = Projection::default();
        wait_for_projection(&mut desktop, &target, &mut projected, |screen| {
            screen
                .rows
                .iter()
                .any(|row| row.plain_text().starts_with("ready"))
        });

        send_projection_input(&mut desktop, &target, &attached);
        wait_for_projection_delta(&mut desktop, &target, &mut projected, "update", false);
        let normal = projected.current().unwrap().clone();
        let old = normal
            .rows
            .iter()
            .find(|row| row.plain_text().starts_with("old"))
            .unwrap();
        assert!(old.line < normal.header.viewport_row);
        assert_eq!(old.runs[0].link.as_ref().unwrap().id, "old");
        assert_eq!(old.locations[0].cwd, "/first");
        assert_eq!(old.commands[0].status, Some(7));
        assert!(normal.rows.iter().any(|row| row.wrapped));
        assert!(
            normal
                .rows
                .iter()
                .flat_map(|row| &row.runs)
                .flat_map(|run| &run.cells)
                .any(|cell| cell.base == '界' && cell.width == Width::Wide)
        );
        assert!(
            normal
                .rows
                .iter()
                .any(|row| row.plain_text().contains("e\u{301}"))
        );
        assert_eq!(normal.header.cwd.as_deref(), Some("/next"));
        assert_eq!(normal.header.reports[0].state, "working");

        let mut baseline = Projection::default();
        wait_for_projection(&mut desktop, &target, &mut baseline, |_| true);
        assert_eq!(baseline.current(), Some(&normal));

        send_projection_input(&mut desktop, &target, &attached);
        wait_for_projection_delta(&mut desktop, &target, &mut projected, "alternate", true);
        assert!(!projected.is_live());
        assert_eq!(projected.current(), Some(&normal));
        wait_for_projection(&mut desktop, &target, &mut projected, |screen| {
            screen.header.title.as_deref() == Some("alternate")
        });
        let alternate = projected.current().unwrap();
        assert!(alternate.header.modes.alternate_screen);
        assert_eq!(alternate.header.first_row, alternate.header.viewport_row);
        assert_ne!(alternate.header.epoch, normal.header.epoch);

        send_projection_input(&mut desktop, &target, &attached);
        wait_for_projection_delta(&mut desktop, &target, &mut projected, "returned", true);
        wait_for_projection(&mut desktop, &target, &mut projected, |screen| {
            screen.header.title.as_deref() == Some("returned")
        });
        let returned = projected.current().unwrap();
        assert!(!returned.header.modes.alternate_screen);
        assert_eq!(returned.header.first_row, normal.header.first_row);
        assert_eq!(returned.header.cwd, normal.header.cwd);
        assert_eq!(
            returned.rows, normal.rows,
            "returning must restore main-screen metadata as well as cells"
        );
        drop(desktop);
        ended.recv_timeout(Duration::from_secs(4)).unwrap();
    });
}

#[test]
fn split_synchronized_output_publishes_cells_and_metadata_together() {
    with_server(|state, socket, _| {
        let fixture = tempfile::tempdir().unwrap();
        let writer = state.writer().unwrap();
        let mut desktop = connect(socket);
        hello(&mut desktop);
        let attached = desktop_attachment(&mut desktop, writer.generation());
        let script = r#"
            stty -echo
            printf '\033]2;before\007ready'
            IFS= read -r unused
            printf '\033[?2026h\r\n\033]7;file:///after\007\033]133;A\007half\033]2;half\007'
            : > started
            IFS= read -r unused
            printf '\r\nfinished\033]7501;state=working\007\033]2;after\007\033[?2026l'
            IFS= read -r unused
        "#;
        let opened = result(call(
            &mut desktop,
            3,
            "terminal.open",
            json!({
                "attachment": attached["attachment"], "operation": operation(&attached),
                "command":{"name":"Synchronized output", "program":"/bin/sh", "cwd":fixture.path(),
                    "geometry":[30,6], "args":["-c", script]}
            }),
        ));
        let target = json!({"attachment": attached["attachment"], "terminal": opened["terminal"]});
        let mut view = Projection::default();
        wait_for_projection(&mut desktop, &target, &mut view, |screen| {
            screen.header.title.as_deref() == Some("before")
                && screen.rows[0].plain_text().starts_with("ready")
        });
        let before = view.current().unwrap().clone();
        send_projection_input(&mut desktop, &target, &attached);
        wait_for_file(&fixture.path().join("started"));
        let until = std::time::Instant::now() + Duration::from_millis(40);
        loop {
            let mut from = target.clone();
            from["base"] = json!(view.current().unwrap().header.revision);
            let reply = result(call(&mut desktop, 11, "terminal.delta", from));
            view.apply(serde_json::from_value(reply).unwrap()).unwrap();
            let visible = view.current().unwrap();
            assert_eq!(visible.header.title, before.header.title);
            assert_eq!(visible.header.cwd, before.header.cwd);
            assert_eq!(visible.header.cursor, before.header.cursor);
            assert_eq!(visible.rows, before.rows);
            if std::time::Instant::now() >= until {
                break;
            }
        }
        send_projection_input(&mut desktop, &target, &attached);
        wait_for_projection_delta(&mut desktop, &target, &mut view, "after", false);
        let after = view.current().unwrap();
        assert_eq!(after.header.cwd.as_deref(), Some("/after"));
        assert_eq!(after.header.reports[0].state, "working");
        assert!(after.rows[1].plain_text().starts_with("half"));
        assert_eq!(after.rows[1].commands[0].prompt, (after.rows[1].line, 0));
        assert!(after.rows[2].plain_text().starts_with("finished"));
        let mut fresh = Projection::default();
        wait_for_projection(&mut desktop, &target, &mut fresh, |_| true);
        assert_eq!(fresh.current(), Some(after));
    });
}

#[test]
fn resize_reflows_cells_and_requires_a_complete_new_basis_for_input() {
    with_server(|state, socket, _| {
        let fixture = tempfile::tempdir().unwrap();
        let writer = state.writer().unwrap();
        let mut desktop = connect(socket);
        hello(&mut desktop);
        let attached = desktop_attachment(&mut desktop, writer.generation());
        let script = r#"
            stty -echo
            printf 'abcdef界éxyz'
            IFS= read -r unused
            printf '\r\nreceived\033]2;received\007'
            IFS= read -r unused
        "#;
        let opened = result(call(
            &mut desktop,
            3,
            "terminal.open",
            json!({
                "attachment": attached["attachment"], "operation": operation(&attached),
                "command":{"name":"Reflow", "program":"/bin/sh", "cwd":fixture.path(),
                    "geometry":[20,5], "args":["-c", script]}
            }),
        ));
        let target = json!({"attachment": attached["attachment"], "terminal": opened["terminal"]});
        let mut view = Projection::default();
        wait_for_projection(&mut desktop, &target, &mut view, |screen| {
            screen.rows[0].plain_text().starts_with("abcdef界éxyz")
        });
        let before = view.current().unwrap().clone();
        let mut resize = target.clone();
        resize["operation"] = operation(&attached);
        resize["geometry"] = json!([8, 5]);
        result(call(&mut desktop, 4, "terminal.resize", resize));
        wait_for_projection_delta(&mut desktop, &target, &mut view, "", true);
        assert_eq!(view.current(), Some(&before));
        assert!(!view.is_live());
        let mut input = target.clone();
        input["operation"] = operation(&attached);
        input["bytes"] = json!("Cg==");
        assert!(call(&mut desktop, 5, "terminal.input", input)["error"].is_object());
        wait_for_projection(&mut desktop, &target, &mut view, |screen| {
            screen.header.geometry == [8, 5]
        });
        let reflowed = view.current().unwrap();
        assert_ne!(reflowed.header.epoch, before.header.epoch);
        assert!(reflowed.rows[0].wrapped);
        assert_eq!(reflowed.rows[0].plain_text().trim_end(), "abcdef界");
        assert_eq!(reflowed.rows[1].plain_text().trim_end(), "éxyz");
        let mut fresh = Projection::default();
        wait_for_projection(&mut desktop, &target, &mut fresh, |_| true);
        assert_eq!(fresh.current(), Some(reflowed));
        send_projection_input(&mut desktop, &target, &attached);
        wait_for_projection_delta(&mut desktop, &target, &mut fresh, "received", false);
        assert!(
            fresh
                .current()
                .unwrap()
                .rows
                .iter()
                .any(|row| row.plain_text().starts_with("received"))
        );
    });
}

#[test]
fn one_scroll_does_not_resend_the_history() {
    with_server(|state, socket, ended| {
        let fixture = tempfile::tempdir().unwrap();
        let writer = state.writer().unwrap();
        let mut desktop = connect(socket);
        hello(&mut desktop);
        let attached = desktop_attachment(&mut desktop, writer.generation());
        let script = r#"
            stty -echo
            n=0
            while [ "$n" -lt 100 ]; do printf 'row-%s\n' "$n"; n=$((n+1)); done
            printf '\033]2;ready\007'
            IFS= read -r unused
            printf 'new row\n\033]2;scrolled\007'
            IFS= read -r unused
        "#;
        let opened = result(call(
            &mut desktop,
            3,
            "terminal.open",
            json!({
                "attachment": attached["attachment"], "operation": operation(&attached),
                "command": {"name":"History", "program":"/bin/sh", "cwd":fixture.path(),
                    "geometry":[100,5], "args":["-c", script]}
            }),
        ));
        let target = json!({"attachment": attached["attachment"], "terminal": opened["terminal"]});
        let mut projected = Projection::default();
        wait_for_projection(&mut desktop, &target, &mut projected, |screen| {
            screen.header.title.as_deref() == Some("ready")
        });
        send_projection_input(&mut desktop, &target, &attached);
        wait_for_projection_delta(&mut desktop, &target, &mut projected, "scrolled", false);
        let mut baseline = Projection::default();
        wait_for_projection(&mut desktop, &target, &mut baseline, |_| true);
        assert_eq!(baseline.current(), projected.current());
        drop(desktop);
        ended.recv_timeout(Duration::from_secs(4)).unwrap();
    });
}

#[test]
fn a_wide_glyph_advances_the_viewport_when_scrollback_is_full() {
    with_server(|state, socket, ended| {
        let fixture = tempfile::tempdir().unwrap();
        let writer = state.writer().unwrap();
        let mut desktop = connect(socket);
        hello(&mut desktop);
        let attached = desktop_attachment(&mut desktop, writer.generation());
        let script = r#"
            stty -echo
            n=0
            while [ "$n" -lt 10004 ]; do printf 'ab\n'; n=$((n+1)); done
            printf '界\033]2;ready\007'
            IFS= read -r unused
            printf '字\033]2;scrolled\007'
            IFS= read -r unused
        "#;
        let opened = result(call(
            &mut desktop,
            3,
            "terminal.open",
            json!({
                "attachment": attached["attachment"], "operation": operation(&attached),
                "command": {"name":"Wide wrap", "program":"/bin/sh", "cwd":fixture.path(),
                    "geometry":[2,2], "args":["-c", script]}
            }),
        ));
        let target = json!({"attachment": attached["attachment"], "terminal": opened["terminal"]});
        let mut projected = Projection::default();
        wait_for_projection(&mut desktop, &target, &mut projected, |screen| {
            screen.header.title.as_deref() == Some("ready")
        });
        let old = &projected.current().unwrap().header;
        let (first, viewport) = (old.first_row, old.viewport_row);
        assert_eq!(viewport - first, 10_000);
        send_projection_input(&mut desktop, &target, &attached);
        wait_for_projection_delta(&mut desktop, &target, &mut projected, "scrolled", false);
        let scrolled = projected.current().unwrap();
        assert_eq!(scrolled.header.viewport_row, viewport + 1);
        assert_eq!(scrolled.header.first_row, first + 1);
        assert_eq!(scrolled.rows.last().unwrap().plain_text(), "字");
        let mut baseline = Projection::default();
        wait_for_projection(&mut desktop, &target, &mut baseline, |_| true);
        assert!(
            baseline.current() == projected.current(),
            "delta differs from a new capture"
        );
        drop(desktop);
        ended.recv_timeout(Duration::from_secs(4)).unwrap();
    });
}

#[test]
fn clipboard_and_bell_only_reach_the_live_terminal_attachment() {
    with_server(|state, socket, ended| {
        let fixture = tempfile::tempdir().unwrap();
        let writer = state.writer().unwrap();
        let mut desktop = connect(socket);
        hello(&mut desktop);
        let attached = desktop_attachment(&mut desktop, writer.generation());
        let script = r#"
            stty -echo
            printf '\007\033]52;c;b2xk\007\033]2;ready\007'
            IFS= read -r unused
            printf '\007\033]52;c;ZnJlc2g=\007\033]2;fresh\007'
            IFS= read -r unused
        "#;
        let opened = result(call(
            &mut desktop,
            3,
            "terminal.open",
            json!({
                "attachment": attached["attachment"], "operation": operation(&attached),
                "command": {"name":"Effects", "program":"/bin/sh", "cwd":fixture.path(),
                    "geometry":[80,24], "args":["-c", script]}
            }),
        ));
        let target = json!({"attachment": attached["attachment"], "terminal": opened["terminal"]});
        let mut projected = Projection::default();
        wait_for_projection(&mut desktop, &target, &mut projected, |screen| {
            screen.header.title.as_deref() == Some("ready")
        });
        let effects =
            |desktop: &mut _| result(call(desktop, 12, "terminal.effects", target.clone()));
        assert_eq!(effects(&mut desktop), json!([]));
        send_projection_input(&mut desktop, &target, &attached);
        wait_for_projection_delta(&mut desktop, &target, &mut projected, "fresh", false);
        assert_eq!(
            effects(&mut desktop),
            json!([
                {"kind":"bell"}, {"kind":"clipboard_store", "text":"fresh"}
            ])
        );
        assert_eq!(effects(&mut desktop), json!([]));
        wait_for_projection(&mut desktop, &target, &mut projected, |_| true);
        assert_eq!(effects(&mut desktop), json!([]));
        drop(desktop);
        ended.recv_timeout(Duration::from_secs(4)).unwrap();
    });
}

#[test]
fn terminal_detach_releases_input_and_close_reaps_only_the_named_pty() {
    with_server(|state, socket, ended| {
        let fixture = tempfile::tempdir().unwrap();
        let pid_file = fixture.path().join("pid");
        let writer = state.writer().unwrap();
        let mut desktop = connect(socket);
        hello(&mut desktop);
        let attached = desktop_attachment(&mut desktop, writer.generation());
        let opened = result(call(
            &mut desktop,
            3,
            "terminal.open",
            json!({
                "attachment": attached["attachment"], "operation": operation(&attached),
                "command": {"name":"Close fixture", "program":"/bin/sh", "cwd":fixture.path(),
                    "geometry":[80,24], "args":["-c", "printf '%s' $$ > \"$1\"; printf ready; IFS= read -r unused", "fixture", pid_file]}
            }),
        ));
        let target = json!({"attachment": attached["attachment"], "terminal": opened["terminal"]});
        let mut projected = Projection::default();
        wait_for_projection(&mut desktop, &target, &mut projected, |screen| {
            screen.rows[0].plain_text().starts_with("ready")
        });
        let pid: i32 = std::fs::read_to_string(pid_file).unwrap().parse().unwrap();
        assert_eq!(
            result(call(&mut desktop, 12, "terminal.detach", target.clone())),
            Value::Null
        );
        let mut input = target.clone();
        input["operation"] = operation(&attached);
        input["bytes"] = json!("Cg==");
        assert_eq!(
            call(&mut desktop, 13, "terminal.input", input)["error"]["code"],
            -32009
        );
        assert_eq!(unsafe { libc::kill(pid, 0) }, 0, "detach closed the PTY");

        let epoch = result(call(
            &mut desktop,
            14,
            "desktop.epoch",
            json!({"attachment": attached["attachment"]}),
        ));
        assert_eq!(epoch["epoch"], attached["epoch"]);
        let mut close = target;
        close["operation"] = operation(&epoch);
        let mut observer = connect(socket);
        hello(&mut observer);
        assert_eq!(
            call(&mut observer, 15, "terminal.close", close.clone())["error"]["code"],
            -32002
        );
        assert_eq!(
            result(call(&mut desktop, 16, "terminal.close", close.clone())),
            json!({"closing":true})
        );
        assert_eq!(
            result(call(&mut desktop, 17, "terminal.close", close)),
            json!({"closing":true})
        );
        let until = std::time::Instant::now() + Duration::from_secs(3);
        loop {
            let inventory = result(call(&mut observer, 18, "session.list", json!({})));
            if inventory["sessions"] == json!([]) {
                break;
            }
            assert!(
                std::time::Instant::now() < until,
                "closed terminal remains in inventory"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(
            unsafe { libc::kill(pid, 0) },
            -1,
            "inventory removed the PTY before reaping"
        );
        drop(desktop);
        ended.recv_timeout(Duration::from_secs(4)).unwrap();
    });
}

#[test]
fn a_row_larger_than_one_wire_frame_survives_attach_intact() {
    with_server(|state, socket, ended| {
        let fixture = tempfile::tempdir().unwrap();
        let writer = state.writer().unwrap();
        let mut desktop = connect(socket);
        hello(&mut desktop);
        let attached = desktop_attachment(&mut desktop, writer.generation());
        let script = r#"
            n=0
            while [ "$n" -lt 150 ]; do
                printf '\033]8;id=%s;https://example.test/%02000d\007x' "$n" "$n"
                n=$((n+1))
            done
            printf '\033]8;;\007\033]2;ready\007'
            IFS= read -r unused
        "#;
        let opened = result(call(
            &mut desktop,
            3,
            "terminal.open",
            json!({
                "attachment": attached["attachment"], "operation": operation(&attached),
                "command": {"name":"Large row", "program":"/bin/sh", "cwd":fixture.path(),
                    "geometry":[200,3], "args":["-c", script]}
            }),
        ));
        let target = json!({"attachment": attached["attachment"], "terminal": opened["terminal"]});
        let mut projected = Projection::default();
        wait_for_projection(&mut desktop, &target, &mut projected, |screen| {
            screen.header.title.as_deref() == Some("ready")
        });
        let row = &projected.current().unwrap().rows[0];
        assert_eq!(row.plain_text().trim_end(), "x".repeat(150));
        let links: Vec<_> = row
            .runs
            .iter()
            .filter_map(|run| run.link.as_ref())
            .collect();
        assert_eq!(links.len(), 150);
        for (n, link) in links.iter().enumerate() {
            assert_eq!(link.id, n.to_string());
            assert_eq!(link.uri, format!("https://example.test/{n:02000}"));
        }
        drop(desktop);
        ended.recv_timeout(Duration::from_secs(4)).unwrap();
    });
}

#[test]
fn the_owner_replies_to_display_queries_without_a_screen_subscriber() {
    with_server(|state, socket, ended| {
        let fixture = tempfile::tempdir().unwrap();
        let answers = fixture.path().join("answers");
        let done = fixture.path().join("done");
        let writer = state.writer().unwrap();
        let mut desktop = connect(socket);
        hello(&mut desktop);
        let attached = desktop_attachment(&mut desktop, writer.generation());
        let expected = b"\x1b[4;384;640t\x1b]10;rgb:0101/0202/0303\x07\x1b[0n";
        let opened = call(
            &mut desktop,
            3,
            "terminal.open",
            json!({
                "attachment": attached["attachment"], "operation": operation(&attached),
                "command": {"name":"VT queries", "program":"/bin/sh", "cwd":fixture.path(), "geometry":[80,24],
                "display": {"cell_pixels":[8,16], "colours": vec![[1u8,2,3]; 259]},
                "args":["-c", "stty raw -echo min 0 time 5; printf '\\033[14t\\033]10;?\\007\\033[5n'; /bin/cat > \"$1\"; : > \"$2\"", "fixture", answers, done]}
            }),
        );
        result(opened);
        wait_for_file(&done);
        assert_eq!(std::fs::read(answers).unwrap(), expected);
        drop(desktop);
        ended.recv_timeout(Duration::from_secs(4)).unwrap();
    });
}

#[test]
fn a_client_that_stops_reading_screen_frames_does_not_pin_pty_output() {
    with_server(|state, socket, ended| {
        let fixture = tempfile::tempdir().unwrap();
        let go = fixture.path().join("go");
        let finished = fixture.path().join("finished");
        let writer = state.writer().unwrap();
        let mut desktop = connect(socket);
        hello(&mut desktop);
        let attached = desktop_attachment(&mut desktop, writer.generation());
        let opened = result(call(
            &mut desktop,
            3,
            "terminal.open",
            json!({
                "attachment": attached["attachment"], "operation": operation(&attached),
                "command": {"name":"Output fixture", "program":"/bin/sh", "cwd":fixture.path(),
                "geometry":[160, 32], "args":["-c", "while [ ! -f \"$1\" ]; do sleep .01; done; n=0; while [ \"$n\" -lt 1400 ]; do printf '\\033]2;event-%s\\007line-%s\\n' \"$n\" \"$n\"; n=$((n+1)); done; : > \"$2\"; IFS= read -r unused", "fixture", go, finished]}
            }),
        ));
        let target = json!({"attachment": attached["attachment"], "terminal": opened["terminal"]});
        let begin = result(call(&mut desktop, 4, "terminal.attach", target.clone()));
        let mut next = target;
        next["transfer"] = begin["transfer"].clone();
        next["offset"] = json!(0);
        let request = json!({"jsonrpc":"2.0", "id":5, "method":"terminal.next", "params":next});
        write_frame(desktop.get_mut(), &serde_json::to_vec(&request).unwrap()).unwrap();
        std::fs::write(go, []).unwrap();

        let mut one_shot = connect(socket);
        hello(&mut one_shot);
        let listed = result(call(&mut one_shot, 2, "session.list", json!({})));
        assert_eq!(listed["sessions"][0]["terminal"], opened["terminal"]);
        wait_for_file(&finished);
        drop(desktop);
        ended.recv_timeout(Duration::from_secs(4)).unwrap();
    });
}

#[test]
fn multipart_delta_matches_a_fresh_snapshot_without_resending_history() {
    with_server(|state, socket, _| {
        let fixture = tempfile::tempdir().unwrap();
        let writer = state.writer().unwrap();
        let mut desktop = connect(socket);
        let (target, attached, mut projection, begin) =
            burst_delta(&mut desktop, writer.generation(), fixture.path(), true);
        let before = projection.current().unwrap().clone();
        let mut next = target.clone();
        next["transfer"] = begin["transfer"].clone();
        let mut ack = next.clone();
        ack["revision"] = begin["revision"].clone();
        projection
            .apply(serde_json::from_value(begin).unwrap())
            .unwrap();
        let mut offset = 0;
        let mut chunks = 0;
        loop {
            assert!(!projection.is_live());
            assert_eq!(projection.current(), Some(&before));
            next["offset"] = json!(offset);
            let part = result(call(&mut desktop, 31, "terminal.next", next.clone()));
            if let Some(rows) = part["rows"].as_array() {
                chunks += 1;
                offset += rows.len();
            }
            if let Some((transfer, revision)) = projection
                .apply(serde_json::from_value(part).unwrap())
                .unwrap()
            {
                assert_eq!(ack["transfer"], json!(transfer));
                assert_eq!(ack["revision"], revision);
                break;
            }
        }
        assert!(chunks > 1, "the burst must span multiple bounded frames");
        let mut input = target.clone();
        input["operation"] = operation(&attached);
        input["bytes"] = json!("cHJlbWF0dXJlCg==");
        assert_eq!(
            call(&mut desktop, 32, "terminal.input", input.clone())["error"]["code"],
            -32009
        );
        result(call(&mut desktop, 33, "terminal.ack", ack));

        let screen = projection.current().unwrap();
        assert!(screen.rows[0].plain_text().starts_with("old history"));
        assert!(std::sync::Arc::ptr_eq(&before.rows[0], &screen.rows[0]));
        assert_eq!(screen.header.title.as_deref(), Some("burst complete"));
        assert!(screen.header.modes.bracketed_paste);
        assert!(
            screen
                .rows
                .iter()
                .any(|row| row.runs.iter().any(|run| run.link.is_some()))
        );
        std::fs::write(fixture.path().join("use-input"), []).unwrap();
        input["operation"] = operation(&attached);
        input["bytes"] = json!("ZnJlc2gK");
        assert_eq!(
            result(call(&mut desktop, 34, "terminal.input", input))["accepted"],
            true
        );
        wait_for_file(&fixture.path().join("seen"));
        assert_eq!(
            std::fs::read_to_string(fixture.path().join("seen")).unwrap(),
            "fresh\n"
        );
        let mut fresh = Projection::default();
        wait_for_projection(&mut desktop, &target, &mut fresh, |screen| {
            screen.header.title.as_deref() == Some("burst complete")
        });
        assert_eq!(fresh.current(), Some(screen));
    });
}

#[test]
fn multipart_delta_reset_or_disconnect_keeps_the_old_screen_and_refuses_input() {
    for disconnect in [false, true] {
        with_server(|state, socket, _| {
            let fixture = tempfile::tempdir().unwrap();
            let writer = state.writer().unwrap();
            let mut desktop = connect(socket);
            let (mut target, mut attached, mut projection, begin) =
                burst_delta(&mut desktop, writer.generation(), fixture.path(), true);
            let before = projection.current().unwrap().clone();
            let mut next = target.clone();
            next["transfer"] = begin["transfer"].clone();
            next["offset"] = json!(0);
            let mut ack = target.clone();
            ack["transfer"] = begin["transfer"].clone();
            ack["revision"] = begin["revision"].clone();
            projection
                .apply(serde_json::from_value(begin).unwrap())
                .unwrap();
            let first = result(call(&mut desktop, 30, "terminal.next", next.clone()));
            assert_eq!(first["kind"], "chunk");
            projection
                .apply(serde_json::from_value(first).unwrap())
                .unwrap();
            assert_eq!(
                call(&mut desktop, 31, "terminal.ack", ack.clone())["error"]["code"],
                -32009
            );
            let mut input = target.clone();
            input["operation"] = operation(&attached);
            input["bytes"] = json!("cHJlbWF0dXJlCg==");
            assert_eq!(
                call(&mut desktop, 32, "terminal.input", input.clone())["error"]["code"],
                -32009
            );
            assert!(!projection.is_live());
            assert_eq!(projection.current(), Some(&before));
            if disconnect {
                drop(desktop);
                desktop = connect(socket);
                hello(&mut desktop);
                attached = desktop_attachment(&mut desktop, writer.generation());
                target["attachment"] = attached["attachment"].clone();
                ack["attachment"] = attached["attachment"].clone();
            } else {
                assert_eq!(
                    call(&mut desktop, 33, "terminal.next", next)["error"]["code"],
                    -32009
                );
            }
            projection.invalidate();
            assert_eq!(
                call(&mut desktop, 34, "terminal.ack", ack)["error"]["code"],
                -32009
            );
            input["attachment"] = target["attachment"].clone();
            input["operation"] = operation(&attached);
            assert_eq!(
                call(&mut desktop, 35, "terminal.input", input)["error"]["code"],
                -32009
            );
            assert!(!fixture.path().join("seen").exists());
            assert_eq!(projection.current(), Some(&before));
            wait_for_projection(&mut desktop, &target, &mut projection, |screen| {
                screen.header.title.as_deref() == Some("burst complete")
            });
            assert!(projection.is_live());
        });
    }
}

#[test]
fn multipart_delta_backpressure_does_not_block_the_owner_or_pty() {
    use guild_session::server::{handshake::Limits, wire::read_length};
    use std::{io::Read, os::fd::AsRawFd, time::Instant};
    with_server(|state, socket, _| {
        let fixture = tempfile::tempdir().unwrap();
        let writer = state.writer().unwrap();
        let mut desktop = connect(socket);
        let (mut next, _, _, begin) =
            burst_delta(&mut desktop, writer.generation(), fixture.path(), true);
        next["transfer"] = begin["transfer"].clone();
        next["offset"] = json!(0);
        let buffer = 4096_i32;
        assert_eq!(
            unsafe {
                libc::setsockopt(
                    desktop.get_ref().as_raw_fd(),
                    libc::SOL_SOCKET,
                    libc::SO_RCVBUF,
                    (&raw const buffer).cast(),
                    std::mem::size_of_val(&buffer) as libc::socklen_t,
                )
            },
            0
        );
        let request = json!({"jsonrpc":"2.0", "id":30, "method":"terminal.next", "params":next});
        write_frame(desktop.get_mut(), &serde_json::to_vec(&request).unwrap()).unwrap();
        let length = read_length(&mut desktop).unwrap().unwrap();
        assert!((128 * 1024..=Limits::V1.terminal_frame_bytes).contains(&length));
        let mut prefix = [0; 1];
        desktop.read_exact(&mut prefix).unwrap();
        assert_eq!(prefix, *b"{");
        std::fs::write(fixture.path().join("go-again"), []).unwrap();
        let started = Instant::now();
        let mut control = connect(socket);
        hello(&mut control);
        let listed = result(call(&mut control, 2, "session.list", json!({})));
        assert_eq!(listed["sessions"][0]["terminal"], next["terminal"]);
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "owner waited on the screen writer"
        );
        wait_for_file(&fixture.path().join("kept-reading"));
        let mut rest = vec![0; length - 1];
        desktop.read_exact(&mut rest).unwrap();
        assert_eq!(
            serde_json::from_slice::<Value>(&[prefix.as_slice(), &rest].concat()).unwrap()["result"]
                ["kind"],
            "chunk"
        );
        let listed = result(call(&mut desktop, 31, "session.list", json!({})));
        assert_eq!(listed["sessions"][0]["terminal"], next["terminal"]);
    });
}

#[test]
fn a_legacy_peer_gets_resync_not_an_unnegotiated_multipart_delta() {
    with_server(|state, socket, _| {
        let fixture = tempfile::tempdir().unwrap();
        let writer = state.writer().unwrap();
        let mut desktop = connect(socket);
        let (target, _, mut projection, reply) =
            burst_delta(&mut desktop, writer.generation(), fixture.path(), false);
        assert_eq!(reply["error"]["code"], -32009);
        wait_for_projection(&mut desktop, &target, &mut projection, |screen| {
            screen.header.title.as_deref() == Some("burst complete")
        });
    });
}

fn burst_delta(
    desktop: &mut BufReader<UnixStream>,
    writer: Uuid,
    fixture: &std::path::Path,
    multipart: bool,
) -> (Value, Value, Projection, Value) {
    let capabilities = if multipart {
        json!(["terminal.screen.v1", "terminal.delta.parts.v1"])
    } else {
        json!(["terminal.screen.v1"])
    };
    let _welcome = result(call(
        desktop,
        1,
        "hello",
        json!({"generations":[1],"build":"fixture","capabilities":capabilities}),
    ));
    let attached = desktop_attachment(desktop, writer);
    std::fs::write(
        fixture.join("burst"),
        format!("{}\r\n", "0123456789".repeat(14)).repeat(2400),
    )
    .unwrap();
    let script = r#"stty -echo; printf 'old history\n\033]2;before burst\007';
        while [ ! -f go ]; do sleep .01; done;
        stty raw -echo; /bin/cat burst;
        printf '\033]8;id=burst;file:///fixture\007linked\033]8;;\007\r\n\033[?2004h\033]2;burst complete\007\033[5n';
        dd bs=1 count=4 of=answer 2>/dev/null; stty icanon; : > done;
        while [ ! -f go-again ]; do
            if [ -f use-input ]; then IFS= read -r line; printf '%s\n' "$line" > seen; IFS= read -r unused; exit; fi;
            sleep .01;
        done;
        stty raw -echo; /bin/cat burst; printf '\033[5n';
        dd bs=1 count=4 of=answer-again 2>/dev/null; : > kept-reading; IFS= read -r unused"#;
    let opened = result(call(
        desktop,
        2,
        "terminal.open",
        json!({
            "attachment":attached["attachment"], "operation":operation(&attached),
            "command":{"name":"Burst fixture","program":"/bin/sh","cwd":fixture,"geometry":[160,24],"args":["-c",script]}
        }),
    ));
    let target = json!({"attachment":attached["attachment"], "terminal":opened["terminal"]});
    let mut projection = Projection::default();
    wait_for_projection(desktop, &target, &mut projection, |screen| {
        screen.header.title.as_deref() == Some("before burst")
    });
    std::fs::write(fixture.join("go"), []).unwrap();
    wait_for_file(&fixture.join("done"));
    assert_eq!(std::fs::read(fixture.join("answer")).unwrap(), b"\x1b[0n");
    let mut from = target.clone();
    from["base"] = json!(projection.current().unwrap().header.revision);
    let reply = call(desktop, 11, "terminal.delta", from);
    let begin = if multipart {
        assert_eq!(
            reply["result"]["kind"], "delta_begin",
            "large PTY burst must not require a new snapshot: {reply}"
        );
        assert_eq!(
            reply["result"]["base"],
            projection.current().unwrap().header.revision
        );
        result(reply)
    } else {
        reply
    };
    (target, attached, projection, begin)
}

#[test]
fn disconnect_revokes_server_input_even_while_the_pty_writer_is_full() {
    blocked_writer(false);
}

#[test]
fn stop_after_manual_enter_requires_new_consent_before_working() {
    stop_after_manual_input(false);
}

#[test]
fn stop_after_staged_paste_requires_new_consent_only_once_complete() {
    stop_after_manual_input(true);
}

fn stop_after_manual_input(paste: bool) {
    use base64::{Engine as _, engine::general_purpose::STANDARD};
    use guild_session::server::{handshake::PASTE_PART_BYTES, rpc};
    with_server(|state, socket, ended| {
        let writer = state.writer().unwrap();
        let mut desktop = connect(socket);
        result(call(
            &mut desktop,
            1,
            "hello",
            json!({"generations":[1],"build":"fixture",
            "capabilities":["agent.runtime.v1","terminal.paste.parts.v1"]}),
        ));
        let attached = desktop_attachment(&mut desktop, writer.generation());
        let attachment = &attached["attachment"];
        let opened = result(call(
            &mut desktop,
            3,
            "agent.open",
            json!({
                "attachment":attachment,"operation":operation(&attached),
                "command":{"session":guild_session::SessionId::new(),"name":"Waiting","program":"/bin/sh",
                    "cwd":state.path(),"geometry":[80,24],"args":["-c","stty -echo; printf ready; while read -r line; do :; done"]},
                "agent":{"harness":"codex","workspace":Uuid::new_v4(),"resume":false}
            }),
        ));
        let terminal = &opened["terminal"];
        let target = json!({"attachment":attachment,"terminal":terminal});
        let work = |desktop: &mut BufReader<UnixStream>| {
            result(call(
                desktop,
                4,
                "server.work",
                json!({"attachment":attachment}),
            ))
        };
        let stop = |desktop: &mut BufReader<UnixStream>, snapshot: &Value| {
            call(
                desktop,
                5,
                "server.stop",
                json!({
                    "attachment":attachment,"operation":operation(&attached),"boot":snapshot["boot"],"inventory_revision":snapshot["inventory_revision"]
                }),
            )
        };
        let before = work(&mut desktop);
        let enter = || json!({"attachment":attachment,"terminal":terminal,"operation":operation(&attached),"bytes":STANDARD.encode(b"\r")});
        assert!(call(&mut desktop, 6, "terminal.input", enter())["error"].is_object());
        wait_for_screen(&mut desktop, &target, "ready");
        let (method, request) = if paste {
            let begun = result(call(
                &mut desktop,
                7,
                "terminal.paste.begin",
                json!({"attachment":attachment,"terminal":terminal,"total":PASTE_PART_BYTES+1}),
            ));
            let part = |offset, bytes: &[u8]| json!({"attachment":attachment,"transfer":begun["transfer"],"offset":offset,"bytes":STANDARD.encode(bytes)});
            assert_eq!(
                result(call(
                    &mut desktop,
                    8,
                    "terminal.paste.part",
                    part(0, &vec![b'x'; PASTE_PART_BYTES])
                ))["accepted"],
                false
            );
            ("terminal.paste.part", part(PASTE_PART_BYTES, b"\r"))
        } else {
            ("terminal.input", enter())
        };
        assert_eq!(
            work(&mut desktop),
            before,
            "refusal or staging changed the inventory"
        );
        assert_eq!(
            result(call(&mut desktop, 9, method, request.clone()))["accepted"],
            true
        );
        let stale = stop(&mut desktop, &before);
        assert_eq!(stale["error"]["code"], rpc::INVENTORY_CHANGED, "{stale}");
        let after = work(&mut desktop);
        assert_eq!(after["affected_work"], before["affected_work"]);
        assert_ne!(after["inventory_revision"], before["inventory_revision"]);
        let replay = call(&mut desktop, 10, method, request);
        if paste {
            assert!(replay["error"].is_object());
        } else {
            assert_eq!(result(replay)["accepted"], true);
        }
        assert_eq!(result(stop(&mut desktop, &after))["stopping"], true);
        ended.recv_timeout(Duration::from_secs(4)).unwrap();
    });
}

#[test]
fn managed_input_epoch_counts_bytes_started_by_the_writer_not_queued_requests() {
    blocked_writer(true);
}

fn blocked_writer(managed: bool) {
    use base64::Engine as _;
    with_server(|state, socket, ended| {
        let fixture = tempfile::tempdir().unwrap();
        let go = fixture.path().join("go");
        let wrote = fixture.path().join("wrote");
        let writer = state.writer().unwrap();
        let mut desktop = connect(socket);
        let greet = |desktop: &mut BufReader<UnixStream>| {
            if managed {
                managed_hello(desktop);
            } else {
                hello(desktop);
            }
        };
        greet(&mut desktop);
        let attached = desktop_attachment(&mut desktop, writer.generation());
        let session = guild_session::SessionId::new();
        let mut open = json!({
            "attachment": attached["attachment"], "operation": operation(&attached),
            "command": {"name":"Blocked input fixture", "session":session, "program":"/bin/sh", "cwd":fixture.path(),
            "geometry":[80, 24], "args":["-c", "stty raw -echo; printf ready; while [ ! -f \"$1\" ]; do sleep .01; done; IFS= read -r row; printf '\\r\\nresult:%s' \"${row##*x}\"; : > \"$2\"; IFS= read -r unused", "fixture", go, wrote]}
        });
        let method = if managed {
            open["agent"] = json!({"harness":"claude", "workspace":Uuid::new_v4(), "conversation":session.to_string(), "resume":false});
            "agent.open"
        } else {
            "terminal.open"
        };
        let opened = result(call(&mut desktop, 3, method, open));
        let clock = |desktop: &mut BufReader<UnixStream>| {
            result(call(desktop, 21, "agent.status", json!({})))["agents"][0]["input"].clone()
        };
        if managed {
            assert_eq!(
                clock(&mut desktop),
                json!({"epoch":0,"pending":0,"started_epoch":null})
            );
        }
        let terminal = opened["terminal"].clone();
        let target = json!({"attachment": attached["attachment"], "terminal": terminal});
        wait_for_screen(&mut desktop, &target, "ready");
        let filler = base64::engine::general_purpose::STANDARD.encode(vec![b'x'; 16 * 1024]);
        let send =
            |desktop: &mut BufReader<UnixStream>, target: &Value, attached: &Value, bytes: &str| {
                let mut input = target.clone();
                input["operation"] = operation(attached);
                input["bytes"] = json!(bytes);
                assert_eq!(
                    result(call(desktop, 9, "terminal.input", input))["accepted"],
                    true
                );
            };
        for _ in 0..8 {
            send(&mut desktop, &target, &attached, &filler);
        }
        send(&mut desktop, &target, &attached, "c3RhbGUK");
        let blocked_epoch = managed.then(|| {
            let blocked = clock(&mut desktop);
            let epoch = blocked["epoch"].as_u64().unwrap();
            assert!((1..9).contains(&epoch), "{blocked}");
            assert!(blocked["pending"].as_u64().unwrap() > 0, "{blocked}");
            epoch
        });
        drop(desktop);
        let mut second = connect(socket);
        greet(&mut second);
        let attached = desktop_attachment(&mut second, writer.generation());
        let target = json!({"attachment": attached["attachment"], "terminal": terminal});
        wait_for_screen(&mut second, &target, "ready");
        send(&mut second, &target, &attached, "ZnJlc2gK");
        std::fs::write(go, []).unwrap();
        wait_for_file(&wrote);
        let (text, _) = wait_for_screen(&mut second, &target, "result:fresh");
        assert!(!text.contains("stale"));
        if let Some(epoch) = blocked_epoch {
            assert_eq!(
                clock(&mut second),
                json!({"epoch":epoch + 1,"pending":0,"started_epoch":null})
            );
        }
        drop(second);
        ended.recv_timeout(Duration::from_secs(4)).unwrap();
    });
}

fn wait_for_file(path: &std::path::Path) {
    let until = std::time::Instant::now() + Duration::from_secs(2);
    while !path.exists() {
        assert!(std::time::Instant::now() < until, "fixture did not finish");
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn stop_rechecks_a_new_job_and_saves_its_final_receipt() {
    with_server(|state, socket, ended| {
        let writer = state.writer().unwrap();
        let mut desktop = connect(socket);
        managed_hello(&mut desktop);
        let attached = desktop_attachment(&mut desktop, writer.generation());
        let proof = json!({"attachment":attached["attachment"]});
        let owner = guild_session::SessionId::new();
        let cwd = state.path();
        let caller=result(call(&mut desktop,3,"terminal.open",json!({"attachment":attached["attachment"],"operation":operation(&attached),"command":{"name":"Owner","session":owner,"program":"/bin/sh","cwd":cwd,"geometry":[40,10],"args":["-c","echo $$ > shell-pid; read line"]}})))["terminal"].clone();
        let before = result(call(&mut desktop, 4, "server.work", proof.clone()));
        assert_eq!(before["affected_work"].as_array().unwrap().len(), 1);
        let job = result(call(
            &mut desktop,
            5,
            "job.start",
            json!({"attachment":attached["attachment"],"operation":operation(&attached),"owner":owner,"caller":caller,"project":Uuid::new_v4(),"spec":{"program":"/bin/sh","version":1,"request_id":"stop-job","cwd":cwd,"title":"Build","target":{"kind":"session","id":owner},"args":["-c","echo $$ > job-pid; read line"]}}),
        ));
        let stop = |inventory: &Value| json!({"attachment":attached["attachment"],"operation":operation(&attached),"boot":inventory["boot"],"inventory_revision":inventory["inventory_revision"]});
        let stale = call(&mut desktop, 6, "server.stop", stop(&before));
        assert_eq!(
            stale["error"]["code"],
            guild_session::server::rpc::INVENTORY_CHANGED
        );
        let pids = ["shell-pid", "job-pid"].map(|file| {
            wait_for_file(&cwd.join(file));
            std::fs::read_to_string(cwd.join(file))
                .unwrap()
                .trim()
                .parse::<i32>()
                .unwrap()
        });
        for pid in pids {
            assert_eq!(unsafe { libc::kill(pid, 0) }, 0);
        }
        let legacy = result(call(&mut desktop, 7, "session.list", json!({})));
        assert_eq!(
            call(&mut desktop, 8, "server.stop", stop(&legacy))["error"]["code"],
            guild_session::server::rpc::INVENTORY_CHANGED
        );
        let current = result(call(&mut desktop, 7, "server.work", proof));
        let rows = current["affected_work"].as_array().unwrap();
        assert_eq!(rows.len(), 2, "{rows:?}");
        assert!(rows.iter().any(|r| r["id"] == job["receipt"]["id"]
            && r["name"] == "Build"
            && r["state"] == "running"));
        assert_eq!(
            result(call(&mut desktop, 8, "server.stop", stop(&current)))["stopping"],
            true
        );
        ended.recv_timeout(Duration::from_secs(5)).unwrap();
        for pid in pids {
            assert_eq!(unsafe { libc::kill(pid, 0) }, -1);
        }
        let final_book: Value =
            serde_json::from_slice(&std::fs::read(cwd.join("server-jobs.json")).unwrap()).unwrap();
        assert_eq!(final_book["jobs"][0]["id"], job["receipt"]["id"]);
        assert_eq!(final_book["jobs"][0]["state"], "exited");
    });
}

#[test]
fn stopping_requires_the_displayed_inventory_and_reaps_the_owned_job() {
    with_server(|state, socket, ended| {
        let fixture = tempfile::tempdir().unwrap();
        let pids = fixture.path().join("pids");
        let writer = state.writer().unwrap();
        let mut desktop = connect(socket);
        let welcome = hello(&mut desktop);
        let attached = desktop_attachment(&mut desktop, writer.generation());
        let empty = result(call(&mut desktop, 3, "session.list", json!({})));
        result(call(
            &mut desktop,
            4,
            "terminal.open",
            json!({
                "attachment": attached["attachment"], "operation": operation(&attached),
                "command": {"name":"Background job", "program":"/bin/zsh", "cwd":fixture.path(),
                "geometry":[80, 24], "args":["-fmc", "/bin/sleep 30 & child=$!; printf '%s %s\\n' $$ $child > \"$1\"; wait", "fixture", pids]}
            }),
        ));
        let until = std::time::Instant::now() + Duration::from_secs(2);
        let [shell, job] = loop {
            if let Ok(line) = std::fs::read_to_string(&pids)
                && let [shell, job] = line
                    .split_whitespace()
                    .map(str::parse::<i32>)
                    .collect::<Vec<_>>()
                    .as_slice()
                && let (Ok(shell), Ok(job)) = (shell, job)
            {
                break [*shell, *job];
            }
            assert!(std::time::Instant::now() < until, "test job did not start");
            std::thread::sleep(Duration::from_millis(5));
        };
        assert_eq!(
            unsafe { libc::getpgid(job) },
            job,
            "fixture must exercise a separate group"
        );
        let mut stop = json!({
            "attachment": attached["attachment"], "operation": operation(&attached),
            "boot": welcome["endpoint"]["boot"], "inventory_revision": empty["inventory_revision"]
        });
        assert_eq!(
            call(&mut desktop, 5, "server.stop", stop.clone())["error"]["code"],
            -32010
        );
        assert_eq!(unsafe { libc::kill(job, 0) }, 0);
        let inventory = result(call(&mut desktop, 6, "session.list", json!({})));
        assert_eq!(inventory["sessions"][0]["name"], "Background job");
        stop["operation"] = operation(&attached);
        stop["inventory_revision"] = inventory["inventory_revision"].clone();
        assert_eq!(
            call(&mut desktop, 7, "server.stop", stop.clone())["error"]["code"],
            -32010
        );
        let inventory = result(call(
            &mut desktop,
            8,
            "server.work",
            json!({"attachment":attached["attachment"]}),
        ));
        assert_eq!(inventory["affected_work"][0]["name"], "Background job");
        stop["operation"] = operation(&attached);
        stop["inventory_revision"] = inventory["inventory_revision"].clone();
        assert_eq!(
            result(call(&mut desktop, 7, "server.stop", stop))["stopping"],
            true
        );
        ended.recv_timeout(Duration::from_secs(4)).unwrap();
        assert_eq!(unsafe { libc::kill(shell, 0) }, -1);
        assert_eq!(unsafe { libc::kill(job, 0) }, -1);
        state.runtime().unwrap().retire().unwrap();
    });
}

#[test]
fn grace_shutdown_confirms_cleanup_after_the_shell_exits_first() {
    with_server(|state, socket, ended| {
        let fixture = tempfile::tempdir().unwrap();
        let pids = fixture.path().join("pids");
        let writer = state.writer().unwrap();
        let mut desktop = connect(socket);
        hello(&mut desktop);
        let attached = desktop_attachment(&mut desktop, writer.generation());
        result(call(
            &mut desktop,
            3,
            "terminal.open",
            json!({
                "attachment": attached["attachment"], "operation": operation(&attached),
                "command": {"name":"Background job after shell exit", "program":"/bin/zsh",
                "cwd":fixture.path(), "geometry":[80,24], "args":["-fmc",
                    "unsetopt HUP; /bin/sleep 8 & printf '%s %s\\n' $$ $! > \"$1\"; exit",
                    "fixture", pids]}
            }),
        ));
        wait_for_file(&pids);
        let pids = std::fs::read_to_string(&pids).unwrap();
        let ids: Vec<i32> = pids
            .split_whitespace()
            .map(|p| p.parse().unwrap())
            .collect();
        let [shell, job] = ids.try_into().unwrap();
        let until = std::time::Instant::now() + Duration::from_secs(2);
        loop {
            let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
            assert_eq!(
                unsafe {
                    libc::waitid(
                        libc::P_PID,
                        shell as libc::id_t,
                        &mut info,
                        libc::WEXITED | libc::WNOHANG | libc::WNOWAIT,
                    )
                },
                0
            );
            if info.si_pid == shell {
                break;
            }
            assert!(std::time::Instant::now() < until, "shell did not exit");
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(unsafe { libc::getsid(job) }, shell);
        assert_eq!(unsafe { libc::getpgid(job) }, job);
        drop(desktop);
        ended.recv_timeout(Duration::from_secs(4)).unwrap();
        assert_eq!(
            unsafe { libc::kill(job, 0) },
            -1,
            "background job outlived the runtime"
        );
        state.runtime().unwrap().retire().unwrap();
    });
}

#[test]
fn grace_shutdown_kills_a_hup_resistant_job_in_the_leaders_group() {
    with_server(|state, socket, ended| {
        let fixture = tempfile::tempdir().unwrap();
        let ready = fixture.path().join("ready");
        let writer = state.writer().unwrap();
        let mut desktop = connect(socket);
        hello(&mut desktop);
        let attached = desktop_attachment(&mut desktop, writer.generation());
        result(call(
            &mut desktop,
            3,
            "terminal.open",
            json!({
                "attachment": attached["attachment"], "operation": operation(&attached),
                "command": {"name":"Same-group job", "program":"/bin/sh", "cwd":fixture.path(), "geometry":[80,24],
                "args":["-c", "(trap '' HUP; exec /bin/sleep 4) & child=$!; printf '%s %s\\n' $$ $child > \"$1\"; wait", "fixture", ready]}
            }),
        ));
        wait_for_file(&ready);
        let pids = std::fs::read_to_string(ready).unwrap();
        let pids: Vec<i32> = pids
            .split_whitespace()
            .map(|word| word.parse().unwrap())
            .collect();
        assert_eq!(unsafe { libc::getpgid(pids[1]) }, pids[0]);
        drop(desktop);
        ended
            .recv_timeout(Duration::from_secs(3))
            .expect("owned group did not finish before its fixture timeout");
        assert_eq!(unsafe { libc::kill(pids[1], 0) }, -1);
        state.runtime().unwrap().retire().unwrap();
    });
}

fn operation(attached: &Value) -> Value {
    json!({"epoch": attached["epoch"], "nonce": Uuid::new_v4()})
}

fn result(reply: Value) -> Value {
    assert!(reply.get("error").is_none(), "{reply}");
    reply["result"].clone()
}

fn desktop_attachment(desktop: &mut BufReader<UnixStream>, writer: Uuid) -> Value {
    let until = std::time::Instant::now() + GRACE;
    loop {
        let reply = call(desktop, 2, "desktop.attach", json!({"writer": writer}));
        if reply["error"]["code"] != -32003 || std::time::Instant::now() >= until {
            return result(reply);
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn wait_for_screen(
    desktop: &mut BufReader<UnixStream>,
    target: &Value,
    text: &str,
) -> (String, Value) {
    use guild_session::server::screen::Row;
    let until = std::time::Instant::now() + Duration::from_secs(2);
    loop {
        let begin = result(call(desktop, 7, "terminal.attach", target.clone()));
        let mut next = target.clone();
        next["transfer"] = begin["transfer"].clone();
        let mut rows: Vec<Row> = Vec::new();
        loop {
            next["offset"] = json!(rows.len());
            let part = result(call(desktop, 8, "terminal.next", next.clone()));
            match part["kind"].as_str() {
                Some("chunk") => {
                    assert_eq!(part["offset"], rows.len());
                    rows.extend(serde_json::from_value::<Vec<Row>>(part["rows"].clone()).unwrap());
                }
                Some("end") => {
                    assert_eq!(begin["rows"], rows.len());
                    assert_eq!(begin["header"]["revision"], part["revision"]);
                    break;
                }
                _ => panic!("unexpected terminal part: {part}"),
            }
        }
        let screen = rows
            .iter()
            .map(|row| row.plain_text().trim_end().to_owned())
            .collect::<Vec<_>>()
            .join("\n");
        if screen.contains(text) {
            let mut ack = target.clone();
            ack["transfer"] = begin["transfer"].clone();
            ack["revision"] = begin["header"]["revision"].clone();
            result(call(desktop, 10, "terminal.ack", ack));
            return (screen, begin["header"]["revision"].clone());
        }
        assert!(
            std::time::Instant::now() < until,
            "terminal never produced {text}: {screen}"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn send_projection_input(desktop: &mut BufReader<UnixStream>, target: &Value, attached: &Value) {
    let mut input = target.clone();
    input["operation"] = operation(attached);
    input["bytes"] = json!("Cg==");
    assert_eq!(
        result(call(desktop, 9, "terminal.input", input))["accepted"],
        true
    );
}

fn wait_for_projection(
    desktop: &mut BufReader<UnixStream>,
    target: &Value,
    projection: &mut Projection,
    ready: impl Fn(&Screen) -> bool,
) {
    let until = std::time::Instant::now() + Duration::from_secs(2);
    loop {
        let previous = projection.current().cloned();
        let begin = result(call(desktop, 7, "terminal.attach", target.clone()));
        let mut next = target.clone();
        next["transfer"] = begin["transfer"].clone();
        assert!(
            projection
                .apply(serde_json::from_value(begin).unwrap())
                .unwrap()
                .is_none()
        );
        let mut offset = 0;
        let (transfer, revision) = loop {
            assert!(!projection.is_live());
            assert_eq!(projection.current(), previous.as_ref());
            next["offset"] = json!(offset);
            let part = result(call(desktop, 8, "terminal.next", next.clone()));
            let frame: Frame = serde_json::from_value(part).unwrap();
            match &frame {
                Frame::Chunk { rows, .. } => offset += rows.len(),
                Frame::Fragment {
                    item: Item::Row { .. },
                    last: true,
                    ..
                } => offset += 1,
                _ => {}
            }
            if let Some(ticket) = projection.apply(frame).unwrap() {
                break ticket;
            }
        };
        if ready(projection.current().unwrap()) {
            let mut ack = target.clone();
            ack["transfer"] = json!(transfer);
            ack["revision"] = json!(revision);
            result(call(desktop, 10, "terminal.ack", ack));
            return;
        }
        assert!(
            std::time::Instant::now() < until,
            "baseline condition not met"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn wait_for_projection_delta(
    desktop: &mut BufReader<UnixStream>,
    target: &Value,
    projection: &mut Projection,
    title: &str,
    expect_resync: bool,
) {
    let until = std::time::Instant::now() + Duration::from_secs(2);
    loop {
        let mut from = target.clone();
        from["base"] = json!(projection.current().unwrap().header.revision);
        let reply = call(desktop, 11, "terminal.delta", from);
        if expect_resync && reply["error"]["code"] == -32009 {
            projection.invalidate();
            return;
        }
        let frame = serde_json::from_value(result(reply)).unwrap();
        assert!(projection.apply(frame).unwrap().is_none());
        if projection.current().unwrap().header.title.as_deref() == Some(title) {
            assert!(!expect_resync, "surface changed without a new baseline");
            return;
        }
        assert!(
            std::time::Instant::now() < until,
            "terminal never produced {title}"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
#[ignore = "opt-in release A/B on an otherwise quiet host"]
fn release_cat_and_build_log_throughput() {
    use guild_session::{
        server::client::{Client, Command as Request},
        transport::Stop,
    };
    use guild_terminal::terminal::emulator::{Emulator, GridSize, Launch, TerminalEvent};
    use std::{
        cell::Cell,
        fs,
        path::Path,
        process::{Command, Stdio},
        time::Instant,
    };
    fn peak_rss(who: libc::c_int) -> u64 {
        let mut usage = std::mem::MaybeUninit::<libc::rusage>::uninit();
        assert_eq!(unsafe { libc::getrusage(who, usage.as_mut_ptr()) }, 0);
        let maximum = unsafe { usage.assume_init() }.ru_maxrss as u64;
        if cfg!(target_os = "macos") {
            maximum
        } else {
            maximum * 1024
        }
    }
    fn wait(mut check: impl FnMut() -> bool) -> Duration {
        let start = Instant::now();
        while !check() {
            assert!(
                start.elapsed() < Duration::from_secs(20),
                "timed out awaiting PTY output"
            );
            std::thread::sleep(Duration::from_millis(1));
        }
        start.elapsed()
    }
    fn rss(pid: u32) -> u64 {
        let output = Command::new("ps")
            .args(["-o", "rss=", "-p", &pid.to_string()])
            .output()
            .unwrap();
        String::from_utf8(output.stdout)
            .unwrap()
            .trim()
            .parse()
            .unwrap()
    }
    let fixture = tempfile::tempdir().unwrap();
    let cwd = fixture.path();
    let cat = cwd.join("cat");
    let build = cwd.join("build");
    fs::write(
        &cat,
        b"The quick brown fox jumps over the lazy dog. 0123456789 abcdefghijklmnopqr\n"
            .repeat(110_000),
    )
    .unwrap();
    let recorded = std::env::var_os("GUILD_BENCH_BUILD_LOG").expect("path to a captured build log");
    let log = fs::read(recorded).unwrap();
    assert!(!log.is_empty());
    fs::write(&build, log.repeat((8 * 1024 * 1024 / log.len()).max(1))).unwrap();
    let instructions = r#"stty -echo; printf '\033]2;ready\007'; while IFS= read -r line; do case "$line" in cat|build) /bin/cat "$line";; esac; printf '\033]2;%s\007' "$line"; done"#;
    let self_pid = std::process::id();
    let volumes = ["cat", "build"].map(|name| (name, fs::metadata(cwd.join(name)).unwrap().len()));

    let side = std::env::var("GUILD_BENCH_SIDE").unwrap_or_else(|_| "both".into());
    assert!(matches!(side.as_str(), "both" | "standalone" | "server"));
    if side != "server" {
        let mut local_command = portable_pty::CommandBuilder::new("/bin/sh");
        local_command.args(["-c", instructions]);
        let idle = rss(self_pid);
        let mut local = Emulator::spawn_with(
            local_command,
            cwd,
            GridSize::new(100, 30),
            Launch::default(),
            false,
        )
        .unwrap();
        let local_title = |term: &Emulator, wanted: &str| {
            while let Some(event) = term.next_event() {
                if matches!(event, TerminalEvent::Title(ref title) if title == wanted) {
                    return true;
                }
            }
            false
        };
        println!(
            "standalone shell ready: {:?}",
            wait(|| local_title(&local, "ready"))
        );
        assert!(local.send(b"ping\n"));
        println!(
            "standalone input → title: {:?}",
            wait(|| local_title(&local, "ping"))
        );
        for (name, bytes) in volumes {
            assert!(local.send(format!("{name}\n").as_bytes()));
            let elapsed = wait(|| local_title(&local, name));
            println!(
                "standalone {name}: {bytes} bytes in {elapsed:?}, rss delta {} KiB",
                rss(self_pid).saturating_sub(idle)
            );
        }
        assert!(local.send(&[4]));
        wait(|| local.exit_status().is_some());
        drop(local);
        if side == "standalone" {
            println!("standalone peak RSS: {} bytes", peak_rss(libc::RUSAGE_SELF));
            return;
        }
    }

    let state = StateDirectory::open(&cwd.join("state")).unwrap();
    let socket = SocketPath::new(&state, Path::new("/tmp")).unwrap();
    let endpoint = Endpoint::local(&state, "bench").unwrap();
    let writer = state.writer().unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_guild-server"))
        .arg("--state-dir")
        .arg(state.path())
        .stdin(Stdio::null())
        .spawn()
        .unwrap();
    let mut client = None;
    let connect = wait(|| {
        client = Client::connect(
            &socket,
            &endpoint.identity,
            writer.generation(),
            Stop::new().unwrap(),
        )
        .ok();
        client.is_some()
    });
    let mut client = client.unwrap();
    let terminal = client
        .open(&Request {
            name: "bench".into(),
            program: "/bin/sh".into(),
            path: None,
            cwd: cwd.into(),
            session: None,
            args: vec!["-c".into(), instructions.into()],
            geometry: [100, 30],
            display: Default::default(),
            proxy: None,
        })
        .unwrap();
    let mut view = Projection::default();
    let now = Instant::now();
    client.baseline(terminal, &mut view).unwrap();
    println!(
        "server connect: {connect:?}; baseline/ack: {:?}",
        now.elapsed()
    );
    let multipart = Cell::new(0);
    let resync = Cell::new(0);
    let ready = |client: &mut Client, view: &mut Projection, title: &str| {
        if view.current().unwrap().header.title.as_deref() == Some(title) {
            return true;
        }
        if let Err(error) = client.delta(terminal, view, || multipart.set(multipart.get() + 1)) {
            assert!(error.needs_baseline(), "{error}");
            resync.set(resync.get() + 1);
            client.baseline(terminal, view).unwrap();
        }
        view.current().unwrap().header.title.as_deref() == Some(title)
    };
    wait(|| ready(&mut client, &mut view, "ready"));
    let started = Instant::now();
    client.input(terminal, b"ping\n").unwrap();
    wait(|| ready(&mut client, &mut view, "ping"));
    println!("server input → title: {:?}", started.elapsed());
    for (name, bytes) in volumes {
        client
            .input(terminal, format!("{name}\n").as_bytes())
            .unwrap();
        multipart.set(0);
        resync.set(0);
        let elapsed = wait(|| ready(&mut client, &mut view, name));
        println!(
            "server {name}: {bytes} bytes in {elapsed:?}, server rss {} KiB, client rss {} KiB, multipart {}, resync {}",
            rss(child.id()),
            rss(self_pid),
            multipart.get(),
            resync.get()
        );
    }
    let inventory = client.work().unwrap();
    client
        .guarded_stop(inventory.boot, inventory.inventory_revision)
        .unwrap();
    wait(|| {
        child
            .try_wait()
            .unwrap()
            .is_some_and(|status| status.success())
    });
    assert!(state.runtime_is_clear().unwrap());
    if side == "server" {
        println!(
            "client peak RSS: {} bytes; child peak RSS: {} bytes",
            peak_rss(libc::RUSAGE_SELF),
            peak_rss(libc::RUSAGE_CHILDREN)
        );
    }
}

fn with_server(test: impl FnOnce(&StateDirectory, &SocketPath, &mpsc::Receiver<()>)) {
    with_adapter(None, test);
}

fn with_adapter(
    adapter: Option<&std::path::Path>,
    test: impl FnOnce(&StateDirectory, &SocketPath, &mpsc::Receiver<()>),
) {
    let temp = tempfile::tempdir_in("/tmp").unwrap();
    let state = StateDirectory::open(&temp.path().join("state")).unwrap();
    let socket = SocketPath::new(&state, temp.path()).unwrap();
    let (published, ready) = mpsc::sync_channel(0);
    let (completed, ended) = mpsc::channel();
    std::thread::scope(|scope| {
        let state = &state;
        let socket = &socket;
        scope.spawn(move || {
            let runtime = state.runtime().unwrap();
            let listener = socket.listen(&runtime).unwrap();
            published.send(()).unwrap();
            let endpoint = Endpoint {
                identity: Identity {
                    machine: "fixture-machine".into(),
                    state: "fixture-state".into(),
                },
                machine_label: "Fixture".into(),
                build: "fixture-server".into(),
                boot: Uuid::new_v4(),
            };
            if let Some(binary) = adapter {
                std::fs::write(
                    state.path().join("address"),
                    socket.path().as_os_str().as_encoded_bytes(),
                )
                .unwrap();
                guild_server::serve_with_local_ide(listener, state, endpoint, GRACE, binary)
                    .unwrap();
            } else {
                serve(listener, state, endpoint, GRACE).unwrap();
            }
            runtime.retire().unwrap();
            completed.send(()).unwrap();
        });
        ready.recv().unwrap();
        test(state, socket, &ended);
    });
}

fn connect_starting_server(socket: &SocketPath, timeout: Duration) -> BufReader<UnixStream> {
    use std::{io::ErrorKind, time::Instant};

    // bind publishes the path before the server sets mode 0600 and listens.
    let deadline = Instant::now() + timeout;
    let mut remaining = timeout;
    loop {
        match socket.connect(remaining.min(Duration::from_secs(2))) {
            Ok(stream) => return control_reader(stream),
            Err(error) => {
                assert!(
                    matches!(
                        error.kind(),
                        ErrorKind::NotFound
                            | ErrorKind::PermissionDenied
                            | ErrorKind::ConnectionRefused
                    ),
                    "fixture server connect: {error}"
                );
                std::thread::sleep(Duration::from_millis(5));
                remaining = deadline.saturating_duration_since(Instant::now());
                assert!(!remaining.is_zero(), "fixture server not ready: {error}");
            }
        }
    }
}

fn connect(socket: &SocketPath) -> BufReader<UnixStream> {
    control_reader(socket.connect(Duration::from_secs(2)).unwrap())
}

fn control_reader(stream: UnixStream) -> BufReader<UnixStream> {
    stream
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    stream
        .set_write_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    BufReader::new(stream)
}

fn hello(client: &mut BufReader<UnixStream>) -> Value {
    let welcome = call(
        client,
        1,
        "hello",
        json!({"generations": [1], "build": "fixture"}),
    );
    assert!(welcome.get("error").is_none(), "{welcome}");
    welcome["result"].clone()
}

fn call(client: &mut BufReader<UnixStream>, id: u32, method: &str, params: Value) -> Value {
    let request =
        serde_json::to_vec(&json!({"jsonrpc":"2.0", "id":id, "method":method, "params":params}))
            .unwrap();
    write_frame(client.get_mut(), &request).unwrap();
    let message = read_frame(client).unwrap().unwrap();
    let reply: Value = serde_json::from_slice(&message).unwrap();
    assert_eq!(reply["jsonrpc"], "2.0");
    assert_eq!(reply["id"], id);
    reply
}

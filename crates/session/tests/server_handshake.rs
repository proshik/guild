use guild_session::server::handshake::{
    Capability, Endpoint, HandshakeError, Hello, Identity, negotiate,
};
use uuid::Uuid;

#[test]
fn hello_chooses_a_common_generation_and_does_not_enable_unknown_features() {
    let hello: Hello = serde_json::from_str(
        r#"{"generations":[2,1],"build":"next-guild","capabilities":["terminal.screen.v1","terminal.screen.v2"],"an_optional_field":{"added":true}}"#,
    )
    .unwrap();
    let endpoint = endpoint();

    let welcome = negotiate(&hello, &endpoint, &[Capability::TerminalScreenV1], &[]).unwrap();
    assert_eq!(welcome.generation, 1);
    assert_eq!(welcome.capabilities, vec![Capability::TerminalScreenV1]);
    assert_eq!(welcome.endpoint, endpoint);
    assert_eq!(welcome.limits.header_bytes, 8192);
    assert_eq!(welcome.limits.body_bytes, 16 * 1024 * 1024);
    assert!(welcome.limits.terminal_frame_bytes < welcome.limits.body_bytes);
}

#[test]
fn hello_refuses_incompatible_generations_and_a_different_state_identity() {
    let endpoint = endpoint();
    let mut hello = Hello {
        generations: vec![2],
        build: "next-guild".into(),
        capabilities: vec![],
        expected: None,
    };
    assert_eq!(
        negotiate(&hello, &endpoint, &[], &[]).unwrap_err(),
        HandshakeError::IncompatibleGeneration
    );

    hello.generations.push(1);
    hello.expected = Some(Identity {
        machine: endpoint.identity.machine.clone(),
        state: "different".into(),
    });
    assert_eq!(
        negotiate(&hello, &endpoint, &[], &[]).unwrap_err(),
        HandshakeError::UnexpectedEndpoint
    );
}

#[test]
fn canonical_state_identity_is_stable_but_each_instance_gets_a_new_boot() {
    use guild_session::server::local::StateDirectory;
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("real");
    let alias = temp.path().join("alias");
    let state = StateDirectory::open(&path).unwrap();
    std::os::unix::fs::symlink(path, &alias).unwrap();
    let alias = StateDirectory::open(&alias).unwrap();
    let other = StateDirectory::open(&temp.path().join("other")).unwrap();
    let a = Endpoint::local(&state, "test").unwrap();
    let b = Endpoint::local(&alias, "test").unwrap();
    let c = Endpoint::local(&other, "test").unwrap();
    assert_eq!(a.identity, b.identity);
    assert_ne!(a.boot, b.boot);
    assert_eq!(a.identity.machine, c.identity.machine);
    assert_ne!(a.identity.state, c.identity.state);
}

fn endpoint() -> Endpoint {
    Endpoint {
        identity: Identity {
            machine: "machine-local-id".into(),
            state: "state-local-id".into(),
        },
        machine_label: "test machine".into(),
        build: "guild-server test".into(),
        boot: Uuid::new_v4(),
    }
}

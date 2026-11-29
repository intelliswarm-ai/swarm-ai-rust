use swarm_ai::slash::*;

#[test]
fn parser_preserves_raw_input_and_multiline_arguments() {
    let raw = "  /a-2_b\t \t first\nsecond  ";
    let command = SlashCommand::parse(raw).unwrap();
    assert_eq!(
        (command.raw, command.name, command.args),
        (raw, "a-2_b", "first\nsecond  ")
    );
    for bad in [
        "/",
        "/Help",
        "/a.b",
        "/cmd\nbody",
        "/cmd/extra",
        "/π",
        "plain /cmd",
    ] {
        assert!(SlashCommand::parse(bad).is_none());
    }
    assert_eq!(SlashCommand::parse("/help  ").unwrap().args, "");
}

#[test]
fn registry_replacement_and_removal_are_visible_to_help() {
    let mut r = SlashRegistry::default();
    r.register_strict(SlashSkill::help("commands").unwrap())
        .unwrap();
    r.register(SlashSkill::new("echo", "echo the input", |s| Ok(s.into())).unwrap());
    assert!(r
        .register_strict(SlashSkill::help("echo").unwrap())
        .is_err());
    assert_eq!(
        r.route("/echo hello").unwrap(),
        Route::Executed {
            name: "echo",
            output: "hello".into()
        }
    );
    assert_eq!(r.route("  chat").unwrap(), Route::PassThrough("  chat"));
    r.register(SlashSkill::new("echo", "always fail", |_| Err("failed".into())).unwrap());
    assert_eq!(r.route("/echo").unwrap_err(), "failed");
    assert_eq!(r.route("/commands").unwrap(),Route::Executed{name:"commands",output:"Available commands:\n  /commands  — list available commands\n  /echo      — always fail".into()});
    r.unregister("echo");
    assert!(!r.help().contains("echo"));
    assert_eq!(r.route("/echo missing").unwrap(), Route::Unknown("echo"));
}

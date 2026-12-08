use novidia_boot::cmdline::{Cmdline, Invocation, MarketAction, PluginAction};

fn args(list: &[&str]) -> Vec<String> {
    list.iter().map(|value| value.to_string()).collect()
}

#[test]
fn parses_the_serve_subcommand_with_its_flags() {
    let cmdline = Cmdline::parse(&args(&[
        "serve",
        "--profile",
        "work",
        "--patch",
        "a.yml",
        "--patch",
        "b.yml",
        "--port",
        "8080",
        "--model",
        "kimi",
        "--base-url",
        "http://127.0.0.1:8788",
        "--verbose",
        "--json",
    ]))
    .unwrap();

    match cmdline.invocation {
        Invocation::Serve {
            profile,
            model,
            base_url,
            port,
            patches,
            verbose,
            json,
            app_args,
        } => {
            assert_eq!(profile.as_deref(), Some("work"));
            assert_eq!(model.as_deref(), Some("kimi"));
            assert_eq!(base_url.as_deref(), Some("http://127.0.0.1:8788"));
            assert_eq!(port, 8080);
            assert_eq!(patches.len(), 2);
            assert_eq!(patches[0].to_string_lossy(), "a.yml");
            assert!(verbose);
            assert!(json);
            assert!(app_args.is_empty());
        }
        other => panic!("unexpected invocation: {other:?}"),
    }
}

#[test]
fn forwards_the_arguments_after_the_double_dash() {
    let cmdline = Cmdline::parse(&args(&[
        "serve",
        "--profile",
        "tui",
        "--",
        "--resume",
        "abc",
    ]))
    .unwrap();
    match cmdline.invocation {
        Invocation::Serve { app_args, .. } => assert_eq!(app_args, vec!["--resume", "abc"]),
        other => panic!("unexpected invocation: {other:?}"),
    }
}

#[test]
fn parses_the_ask_subcommand() {
    let cmdline = Cmdline::parse(&args(&["ask", "run the tests", "--profile", "work"])).unwrap();
    match cmdline.invocation {
        Invocation::Ask {
            prompt, profile, ..
        } => {
            assert_eq!(prompt.as_deref(), Some("run the tests"));
            assert_eq!(profile.as_deref(), Some("work"));
        }
        other => panic!("unexpected invocation: {other:?}"),
    }
}

#[test]
fn parses_the_plugin_and_market_subcommands() {
    let plugins = Cmdline::parse(&args(&[
        "plugins",
        "install",
        "demo",
        "other",
        "--profile",
        "work",
    ]))
    .unwrap();
    match plugins.invocation {
        Invocation::Plugins {
            action, profile, ..
        } => {
            assert_eq!(
                action,
                PluginAction::Install(vec!["demo".into(), "other".into()])
            );
            assert_eq!(profile.as_deref(), Some("work"));
        }
        other => panic!("unexpected invocation: {other:?}"),
    }

    let market = Cmdline::parse(&args(&["market", "search", "demo", "--tag", "tool"])).unwrap();
    match market.invocation {
        Invocation::Market { action, .. } => match action {
            MarketAction::Search { query, tags } => {
                assert_eq!(query.as_deref(), Some("demo"));
                assert_eq!(tags, vec!["tool".to_string()]);
            }
            other => panic!("unexpected action: {other:?}"),
        },
        other => panic!("unexpected invocation: {other:?}"),
    }

    let install =
        Cmdline::parse(&args(&["market", "install", "demo", "--version", "1.0.0"])).unwrap();
    match install.invocation {
        Invocation::Market { action, .. } => match action {
            MarketAction::Install { name, version } => {
                assert_eq!(name, "demo");
                assert_eq!(version.as_deref(), Some("1.0.0"));
            }
            other => panic!("unexpected action: {other:?}"),
        },
        other => panic!("unexpected invocation: {other:?}"),
    }
}

#[test]
fn reports_help_and_version_without_failing() {
    let help = Cmdline::parse(&args(&["--help"])).unwrap();
    assert!(matches!(help.invocation, Invocation::Help { topic: None }));
    assert!(help.is_terminal());

    let topic = Cmdline::parse(&args(&["serve", "--help"])).unwrap();
    assert!(matches!(
        topic.invocation,
        Invocation::Help { topic: Some(ref name) } if name == "serve"
    ));

    let version = Cmdline::parse(&args(&["--version"])).unwrap();
    assert!(matches!(version.invocation, Invocation::Version));
}

#[test]
fn reports_clear_errors() {
    let unknown = Cmdline::parse(&args(&["frobnicate"])).unwrap_err();
    assert!(unknown.to_string().contains("unknown command"), "{unknown}");

    let unknown_option = Cmdline::parse(&args(&["serve", "--wat"])).unwrap_err();
    assert!(
        unknown_option.to_string().contains("unknown option"),
        "{unknown_option}"
    );

    let bad_port = Cmdline::parse(&args(&["serve", "--port", "not-a-port"])).unwrap_err();
    assert!(bad_port.to_string().contains("--port"), "{bad_port}");

    let missing_value = Cmdline::parse(&args(&["serve", "--profile"])).unwrap_err();
    assert!(
        missing_value
            .to_string()
            .contains("--profile needs a value"),
        "{missing_value}"
    );

    let missing_command = Cmdline::parse(&args(&[])).unwrap_err();
    assert!(
        missing_command
            .to_string()
            .contains("a command is required"),
        "{missing_command}"
    );
}

#[test]
fn parses_the_acp_subcommand() {
    let cmdline = Cmdline::parse(&args(&[
        "acp",
        "--profile",
        "work",
        "--model",
        "deepseek-v3",
        "--json",
    ]))
    .unwrap();
    match cmdline.invocation {
        Invocation::Acp {
            profile,
            model,
            json,
            ..
        } => {
            assert_eq!(profile.as_deref(), Some("work"));
            assert_eq!(model.as_deref(), Some("deepseek-v3"));
            assert!(json);
        }
        other => panic!("unexpected invocation: {other:?}"),
    }
}

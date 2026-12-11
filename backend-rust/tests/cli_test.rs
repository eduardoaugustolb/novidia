use novidia_backend_rust::cli::*;

fn argv(parts: &[&str]) -> Vec<String> {
    parts.iter().map(|s| s.to_string()).collect()
}

#[test]
fn ajuda_geral_e_por_comando_existem() {
    assert!(matches!(parse_args(&argv(&[])).unwrap(), ParseOutcome::Help(None)));
    assert!(matches!(parse_args(&argv(&["--help"])).unwrap(), ParseOutcome::Help(None)));
    assert!(matches!(
        parse_args(&argv(&["serve", "--help"])).unwrap(),
        ParseOutcome::Help(Some(ref c)) if c == "serve"
    ));
    assert!(matches!(
        parse_args(&argv(&["help", "ask"])).unwrap(),
        ParseOutcome::Help(Some(ref c)) if c == "ask"
    ));
    assert!(matches!(parse_args(&argv(&["models"])).unwrap(), ParseOutcome::Models));
    // serve não expõe mais opções do Lightpanda (paridade com cli.test.ts)
    assert!(!command_help("serve").unwrap().contains("lightpanda"));
    assert!(!command_help("serve").unwrap().contains("Lightpanda"));
}

#[test]
fn erros_de_parsing_batem_com_o_ts() {
    let err = parse_args(&argv(&["desconhecido"])).unwrap_err();
    assert_eq!(err, "Comando desconhecido: desconhecido\nConsulte bun run playground --help.");
    let err = parse_args(&argv(&["serve", "--luz"])).unwrap_err();
    assert_eq!(err, "Opção inválida para serve: --luz\nConsulte bun run playground serve --help.");
    let err = parse_args(&argv(&["ask", "--model"])).unwrap_err();
    assert_eq!(err, "Informe o ID após --model.\nConsulte bun run playground ask --help.");
    let err = parse_args(&argv(&["ask", "--account"])).unwrap_err();
    assert_eq!(err, "Informe o nome após --account.\nConsulte bun run playground ask --help.");
    let err = parse_args(&argv(&["ask"])).unwrap_err();
    assert_eq!(err, "Informe a pergunta após ask.\nConsulte bun run playground ask --help.");
    let err = parse_args(&argv(&["serve", "extra"])).unwrap_err();
    assert_eq!(err, "Argumentos extras para serve.\nConsulte bun run playground serve --help.");
    let err = parse_args(&argv(&["serve", "--glm-min-output-tokens", "abc"])).unwrap_err();
    assert_eq!(
        err,
        "Informe um inteiro positivo após --glm-min-output-tokens.\nConsulte bun run playground serve --help."
    );
    let err = parse_args(&argv(&["ask", "--model", "foo", "pergunta"])).unwrap_err();
    assert!(err.starts_with("Modelo inválido. Escolha "));
    let err = parse_args(&argv(&["rename", "só-um"])).unwrap_err();
    assert_eq!(err, "Argumentos extras para rename.\nConsulte bun run playground rename --help.");
    let err = parse_args(&argv(&["models", "extra"])).unwrap_err();
    assert_eq!(err, "Argumentos extras para models.\nConsulte bun run playground models --help.");
}

#[test]
fn parseia_flags_validas() {
    match parse_args(&argv(&["serve", "--all-accounts", "--nvidia-api", "--glm-min-output-tokens", "8192"])).unwrap() {
        ParseOutcome::Parsed(p) => {
            assert!(p.all_accounts && p.nvidia_api);
            assert_eq!(p.glm_min_output_tokens, Some(8192));
        }
        _ => panic!("esperava Parsed"),
    }
    match parse_args(&argv(&["serve", "--account", "default", "--account", "equipe-b"])).unwrap() {
        ParseOutcome::Parsed(p) => assert_eq!(p.selected_accounts, vec!["default", "equipe-b"]),
        _ => panic!("esperava Parsed"),
    }
    match parse_args(&argv(&["ask", "--headed", "--tools", "olá", "mundo"])).unwrap() {
        ParseOutcome::Parsed(p) => {
            assert!(p.headed && p.tools);
            assert_eq!(p.prompt, "olá mundo");
        }
        _ => panic!("esperava Parsed"),
    }
    match parse_args(&argv(&["login"])).unwrap() {
        ParseOutcome::Parsed(p) => assert!(p.headed, "login é headed por padrão"),
        _ => panic!("esperava Parsed"),
    }
    match parse_args(&argv(&["rename", "a", "b"])).unwrap() {
        ParseOutcome::Parsed(p) => assert_eq!(p.rest, vec!["a", "b"]),
        _ => panic!("esperava Parsed"),
    }
}

#[test]
fn update_tem_parsing_proprio() {
    let u = parse_update_args(&argv(&["--check", "--force", "--tag=v1.2.3"])).unwrap();
    assert!(u.check_only && u.force);
    assert_eq!(u.requested_tag.as_deref(), Some("v1.2.3"));
    let err = parse_update_args(&argv(&["--tag"])).unwrap_err();
    assert_eq!(err, "Informe a tag após --tag.\nConsulte bun run playground update --help.");
    let err = parse_update_args(&argv(&["--zzz"])).unwrap_err();
    assert_eq!(err, "Opção desconhecida para update: --zzz\nConsulte bun run playground update --help.");
}

#[test]
fn nomes_de_conta_validos() {
    assert!(valid_account_name("default"));
    assert!(valid_account_name("equipe-b_1"));
    assert!(!valid_account_name(""));
    assert!(!valid_account_name("-abc"));
    assert!(!valid_account_name("Abc"));
    assert!(!valid_account_name(&"a".repeat(65)));
    assert!(valid_account_name(&"a".repeat(64)));
}

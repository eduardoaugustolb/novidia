//! CLI — port de `backend/cli.ts` (ajuda, parsing e comandos).
//!
//! A saída textual reproduz o TS byte a byte (`bun run playground` inclusive),
//! para o diff de paridade ser limpo. A execução de comandos que dependem de
//! navegador/servidor é ligada aos módulos correspondentes à medida que são
//! portados; até lá, [`run`] devolve erro explícito em vez de simular sucesso.

pub mod dashboard;
pub mod execute;
pub mod paths;

use crate::models::{default_model, select_model};
use crate::proxy::config::print_configuration;

pub const COMMANDS: &[&str] = &[
    "login", "logout", "rename", "serve", "restart", "models", "ask", "worker", "update",
];

pub fn command_help(command: &str) -> Option<&'static str> {
    match command {
        "login" => Some("login [--account NOME] [--model ID] [--record]\n  Abre o Chromium para autenticar ou renovar uma conta. Sem --account, usa default.\n  O primeiro login é assistido e gravado; os próximos são reproduzidos sozinhos.\n  --record ignora o fluxo gravado e grava um novo."),
        "logout" => Some("logout --account NOME\n  Apaga o perfil local do Chromium, incluindo cookies e dados de login. Use --account default para sair da conta principal."),
        "rename" => Some("rename NOME_ATUAL NOVO_NOME\n  Renomeia um perfil local. Pare o proxy antes de usar este comando."),
        "serve" => Some("serve [--all-accounts | --account NOME ...] [--nvidia-api] [--glm-min-output-tokens N]\n  Inicia o proxy em http://127.0.0.1:8788.\n  --all-accounts carrega todos os perfis locais. Repita --account para selecionar perfis.\n  Chaves NVIDIA configuradas são carregadas no boot. NOVIDIA_BACKEND_NVIDIA_API=0 desativa essa carga automática; --nvidia-api a solicita explicitamente.\n  PLAYGROUND_KEYS_FILE aponta um arquivo NOME=valor, lido no boot e pelo botão Sincronizar do painel.\n  --glm-min-output-tokens altera o mínimo de saída do GLM-5.3-Flash (padrão: 16384).\n  Sem seleção de contas, usa PLAYGROUND_ACCOUNTS se definida. Caso contrário, carrega todos os perfis locais."),
        "restart" => Some("restart [--dashboard-only]\n  Reinicia o proxy sem derrubar requisições em andamento (drena as ativas, segura novas requisições na fila e sobe o núcleo novo).\n  --dashboard-only recompila e recarrega apenas o dashboard imediatamente, sem aguardar nem interromper agentes."),
        "models" => Some("models\n  Lista os IDs aceitos por --model. Consulte /v1/models no proxy para os limites."),
        "ask" => Some("ask [--account NOME] [--model ID] [--headed] [--tools] \"pergunta\"\n  Envia uma pergunta pelo perfil escolhido. --headed mostra o navegador; --tools ativa as ferramentas da página."),
        "worker" => Some("worker [--model ID] [--headed]\n  Inicia o worker de destilação. --headed mostra o navegador."),
        "update" => Some("update [--check] [--tag vX.Y.Z] [--force]\n  Verifica ou aplica atualizações do backend a partir das releases do GitHub.\n  --check apenas verifica sem aplicar. --tag força uma tag específica. --force ignora o cache."),
        _ => None,
    }
}

pub fn show_help(command: Option<&str>) {
    let known = command.filter(|c| command_help(c).is_some());
    let config: Vec<(&str, String)> = match known {
        Some(c) => vec![("Comando", c.to_string())],
        None => Vec::new(),
    };
    print_configuration("ajuda", &config);
    let usage = "novidia-backend";
    if let Some(cmd) = known {
        println!("Uso\n  {usage} {}", command_help(cmd).unwrap());
        return;
    }
    println!(
        "NVIDIA Playground Proxy\n\nUso\n  {usage} <comando> [opções]\n  {usage} <comando> --help\n\nComandos\n  login    Autentica uma conta no Chromium\n  logout   Apaga a sessão local de uma conta\n  rename   Renomeia um perfil local\n  serve    Inicia o proxy local\n  restart  Reinicia o proxy ou só o dashboard sem quebrar agentes\n  models   Lista os IDs disponíveis\n  ask      Envia uma pergunta pelo Playground\n  worker   Inicia o worker de destilação\n\nPrimeiro uso\n  {usage} login\n  {usage} serve\n\nVárias contas\n  {usage} login --account equipe-b\n  {usage} serve --all-accounts\n  {usage} serve --account default --account equipe-b\n\nEndereços padrão\n  API OpenAI          http://127.0.0.1:8788/v1\n  Dashboard           http://127.0.0.1:8788/\n  API Anthropic       http://127.0.0.1:8788\n  Catálogo Kimi Code  http://127.0.0.1:8788/api.json\n"
    );
}

#[derive(Debug, Clone, PartialEq)]
pub struct ParsedArgs {
    pub command: String,
    pub model: String,
    pub account: String,
    pub selected_accounts: Vec<String>,
    pub all_accounts: bool,
    pub nvidia_api: bool,
    pub core_mode: bool,
    pub dashboard_only: bool,
    pub glm_min_output_tokens: Option<i64>,
    pub headed: bool,
    pub tools: bool,
    pub record_login: bool,
    /// Argumentos posicionais restantes (prompt do ask / FROM TO do rename).
    pub rest: Vec<String>,
    pub prompt: String,
}

#[derive(Debug, Clone, PartialEq)]
pub enum ParseOutcome {
    Help(Option<String>),
    Models,
    Parsed(ParsedArgs),
}

/// Port fiel do parsing de `main()` em cli.ts (sem `update`, tratado à parte
/// em [`parse_update_args`]).
pub fn parse_args(argv: &[String]) -> Result<ParseOutcome, String> {
    let (command, args) = match argv.split_first() {
        None => return Ok(ParseOutcome::Help(None)),
        Some((c, rest)) => (c.as_str(), rest.to_vec()),
    };
    if command.is_empty() || ["--help", "-h", "help"].contains(&command) {
        let help_cmd = if command == "help" { args.first().cloned() } else { None };
        return Ok(ParseOutcome::Help(help_cmd));
    }
    let help_hint = format!(
        "Consulte novidia-backend {}--help.",
        if command_help(command).is_some() { format!("{command} ") } else { String::new() }
    );
    if command_help(command).is_none() {
        return Err(format!("Comando desconhecido: {command}\n{help_hint}"));
    }
    if matches!(args.first().map(|a| a.as_str()), Some("--help") | Some("-h")) {
        return Ok(ParseOutcome::Help(Some(command.to_string())));
    }
    if command == "models" && args.is_empty() {
        return Ok(ParseOutcome::Models);
    }

    let mut headed = command == "login";
    let mut tools = false;
    let mut record_login = false;
    let mut model = default_model().to_string();
    let mut account = "default".to_string();
    let mut all_accounts = false;
    let mut nvidia_api = false;
    let mut core_mode = false;
    let mut dashboard_only = false;
    let mut glm_min_output_tokens: Option<i64> = None;
    let mut selected_accounts: Vec<String> = Vec::new();

    let mut rest = args;
    while rest.first().map(|a| a.starts_with("--")).unwrap_or(false) {
        let flag = rest.remove(0);
        if flag == "--" {
            break;
        }
        if flag == "--help" {
            return Ok(ParseOutcome::Help(Some(command.to_string())));
        }
        if flag == "--model" && ["ask", "login", "worker"].contains(&command) {
            match rest.first() {
                Some(v) if !v.starts_with('-') => {
                    let v = rest.remove(0);
                    model = select_model(Some(&v))?.to_string();
                }
                _ => return Err(format!("Informe o ID após --model.\n{help_hint}")),
            }
        } else if flag == "--account" && ["login", "logout", "ask", "serve"].contains(&command) {
            match rest.first() {
                Some(v) if !v.starts_with('-') => {
                    let name = rest.remove(0);
                    if command == "serve" || command == "logout" {
                        selected_accounts.push(name);
                    } else {
                        account = name;
                    }
                }
                _ => return Err(format!("Informe o nome após --account.\n{help_hint}")),
            }
        } else if flag == "--all-accounts" && command == "serve" {
            all_accounts = true;
        } else if flag == "--nvidia-api" && command == "serve" {
            nvidia_api = true;
        } else if flag == "--core" && command == "serve" {
            core_mode = true;
        } else if flag == "--dashboard-only" && command == "restart" {
            dashboard_only = true;
        } else if flag == "--glm-min-output-tokens" && command == "serve" {
            let value = if rest.is_empty() { None } else { Some(rest.remove(0)) };
            let valid = value.as_ref().map(|v| {
                !v.is_empty()
                    && v.bytes().all(|b| b.is_ascii_digit())
                    && v.parse::<i64>().map(|n| n > 0).unwrap_or(false)
            });
            match (value, valid) {
                (Some(v), Some(true)) => glm_min_output_tokens = v.parse::<i64>().ok(),
                _ => {
                    return Err(format!(
                        "Informe um inteiro positivo após --glm-min-output-tokens.\n{help_hint}"
                    ))
                }
            }
        } else if flag == "--headed" && (command == "ask" || command == "worker") {
            headed = true;
        } else if flag == "--record" && command == "login" {
            record_login = true;
        } else if flag == "--tools" && command == "ask" {
            tools = true;
        } else {
            return Err(format!("Opção inválida para {command}: {flag}\n{help_hint}"));
        }
    }

    let prompt = rest.join(" ").trim().to_string();
    let ok = if command == "rename" {
        rest.len() == 2
    } else if command == "ask" {
        !prompt.is_empty()
    } else if ["login", "logout", "worker", "serve", "restart"].contains(&command) {
        prompt.is_empty()
    } else {
        false
    };
    if !ok {
        let msg = if command == "ask" {
            "Informe a pergunta após ask.".to_string()
        } else {
            format!("Argumentos extras para {command}.")
        };
        return Err(format!("{msg}\n{help_hint}"));
    }

    Ok(ParseOutcome::Parsed(ParsedArgs {
        command: command.to_string(),
        model,
        account,
        selected_accounts,
        all_accounts,
        nvidia_api,
        core_mode,
        dashboard_only,
        glm_min_output_tokens,
        headed,
        tools,
        record_login,
        rest,
        prompt,
    }))
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct UpdateArgs {
    pub check_only: bool,
    pub force: bool,
    pub requested_tag: Option<String>,
}

pub fn parse_update_args(args: &[String]) -> Result<UpdateArgs, String> {
    let help_hint = "Consulte novidia-backend update --help.";
    let mut out = UpdateArgs::default();
    let mut i = 0;
    while i < args.len() {
        let flag = &args[i];
        if flag == "--check" {
            out.check_only = true;
        } else if flag == "--force" {
            out.force = true;
        } else if flag == "--tag" {
            i += 1;
            let Some(next) = args.get(i) else {
                return Err(format!("Informe a tag após --tag.\n{help_hint}"));
            };
            out.requested_tag = Some(next.clone());
        } else if let Some(tag) = flag.strip_prefix("--tag=") {
            out.requested_tag = Some(tag.to_string());
        } else {
            return Err(format!("Opção desconhecida para update: {flag}\n{help_hint}"));
        }
        i += 1;
    }
    Ok(out)
}

pub fn valid_account_name(name: &str) -> bool {
    // /^[a-z0-9][a-z0-9_-]{0,63}$/
    let mut chars = name.chars();
    match chars.next() {
        Some(c) if c.is_ascii_lowercase() || c.is_ascii_digit() => {}
        _ => return false,
    }
    name.len() <= 64
        && name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-')
}

/// Ponto de entrada do binário. Devolve o código de saída.
pub fn run(args: &[String]) -> i32 {
    match run_inner(args) {
        Ok(code) => code,
        Err(e) => {
            eprintln!("{e}");
            1
        }
    }
}

fn run_inner(args: &[String]) -> Result<i32, String> {
    // `update` tem parsing próprio no TS, antes do loop genérico.
    if args.first().map(|a| a.as_str()) == Some("update") {
        // args[0] == --help/-h do update é tratado pelo fluxo genérico abaixo
        if !matches!(args.get(1).map(|a| a.as_str()), Some("--help") | Some("-h")) {
            let update_args = parse_update_args(&args[1..])?;
            let runtime = tokio::runtime::Builder::new_multi_thread().enable_all().build().map_err(|e| e.to_string())?;
            return runtime.block_on(execute::run_update(&update_args));
        }
    }
    match parse_args(args)? {
        ParseOutcome::Help(cmd) => {
            show_help(cmd.as_deref());
            Ok(0)
        }
        ParseOutcome::Models => {
            print_configuration("models", &[("Modelo padrão", default_model().to_string())]);
            println!("{}", crate::models::all_models().join("\n"));
            Ok(0)
        }
        ParseOutcome::Parsed(parsed) => {
            let runtime = tokio::runtime::Builder::new_multi_thread().enable_all().build().map_err(|e| e.to_string())?;
            runtime.block_on(execute::run_parsed(&parsed))
        }
    }
}

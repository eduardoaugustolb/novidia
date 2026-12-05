//! Binário `novidia`: launcher do harness, equivalente ao `dsh` do original.
//!
//! O launcher só interpreta o que é seu: qual profile inicializar, quais
//! overlays de patch aplicar e qual dump de configuração pedir. O resto é
//! delegado aos crates `novidia-boot` (composição de camadas) e
//! `novidia-runtime` (harness completo: sessões, LLM, tools e skills).

use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, Result};
use futures::StreamExt;
use novidia_boot::cmdline::USAGE;
use novidia_boot::{
    BootBuilder, BootPlan, Cmdline, Invocation, MarketAction, PluginAction, PluginManager,
    PluginMarket,
};
use serde_json::Value;

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let cmdline = Cmdline::parse(&args).map_err(|error| anyhow::anyhow!("{error}"))?;
    let invocation = cmdline.invocation.clone();

    if cmdline.verbose() {
        tracing_subscriber::fmt()
            .with_env_filter(
                tracing_subscriber::EnvFilter::try_from_default_env()
                    .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
            )
            .init();
    }

    let home = home_dir();
    match invocation {
        Invocation::Help { topic } => {
            println!("{}", help_text(topic.as_deref()));
            Ok(())
        }
        Invocation::Version => {
            println!("novidia {}", env!("CARGO_PKG_VERSION"));
            Ok(())
        }
        Invocation::Serve {
            profile,
            model,
            base_url,
            port,
            patches,
            json,
            ..
        } => serve(
            &home,
            profile.as_deref().unwrap_or("default"),
            model.as_deref(),
            base_url.as_deref(),
            port,
            &patches,
            json,
        ),
        Invocation::Ask {
            prompt,
            profile,
            model,
            base_url,
            patches,
            json,
            ..
        } => {
            let prompt = prompt.unwrap_or_else(|| "Descreva a tarefa".to_string());
            ask(
                &home,
                profile.as_deref().unwrap_or("default"),
                model.as_deref(),
                base_url.as_deref(),
                &patches,
                json,
                &prompt,
            )
        }
        Invocation::Profiles { json } => profiles(&home, json),
        Invocation::Plugins {
            action,
            profile,
            json,
        } => plugins(&home, profile.as_deref().unwrap_or("default"), action, json),
        Invocation::Market {
            action,
            profile,
            json,
        } => market(&home, profile.as_deref().unwrap_or("default"), action, json),
        Invocation::Doctor {
            profile,
            patches,
            json,
        } => doctor(
            &home,
            profile.as_deref().unwrap_or("default"),
            &patches,
            json,
        ),
    }
}

/// Diretório de estado do harness (perfis, sessões, bundles).
fn home_dir() -> PathBuf {
    std::env::var_os("NOVIDIA_HOME")
        .or_else(|| std::env::var_os("DSH_HOME"))
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            let base = std::env::var_os("XDG_STATE_HOME")
                .map(PathBuf::from)
                .unwrap_or_else(|| {
                    PathBuf::from(std::env::var("HOME").unwrap_or_else(|_| ".".into()))
                });
            base.join("novidia")
        })
}

/// Texto de ajuda; o tópico indica o comando HELPped.
fn help_text(topic: Option<&str>) -> String {
    match topic {
        None => USAGE.to_string(),
        Some(topic) => {
            let section = match topic {
                "serve" => {
                    "  novidia serve [--profile <name>] [--patch <path>]... [--port <port>] [--verbose] [--json] [-- <app-args>...]"
                }
                "ask" => {
                    "  novidia ask [<prompt>] [--profile <name>] [--patch <path>]... [--verbose] [--json]"
                }
                "profiles" => "  novidia profiles [--json]",
                "plugins" => {
                    "  novidia plugins <install|enable|disable|remove|list> [<plugin>...] [--profile <name>] [--json]"
                }
                "market" => {
                    "  novidia market <list|search|install> [<query>|<name>] [--tag <tag>]... [--version <version>] [--profile <name>] [--json]"
                }
                "doctor" => "  novidia doctor [--profile <name>] [--patch <path>]... [--json]",
                other => return format!("Unknown topic {other:?}.\n\n{USAGE}"),
            };
            format!("{section}\n\n{USAGE}")
        }
    }
}

/// Sobe o host local com o harness completo (sessões, LLM, tools e skills).
fn serve(
    home: &Path,
    profile: &str,
    model: Option<&str>,
    base_url: Option<&str>,
    port: u16,
    patches: &[PathBuf],
    json: bool,
) -> Result<()> {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .context("falha ao iniciar o runtime assíncrono")?;
    runtime.block_on(async move {
        tracing::info!(home = %home.display(), profile, patches = patches.len(), "subindo o host");
        let workspace = std::env::current_dir().unwrap_or_else(|_| home.to_path_buf());
        let (preset_model, preset_base) = profile_settings(home, profile);
        let mut builder = novidia_runtime::HarnessBuilder::new()
            .home(home.to_path_buf())
            .profile(profile.to_string())
            .workspace(workspace)
            .port(port);
        if let Some(model) = model.or(preset_model.as_deref()) {
            builder = builder.model(model.to_string());
        }
        if let Some(base) = base_url.or(preset_base.as_deref()) {
            builder = builder.nvidia_base(base.to_string());
        }
        let mut harness = builder.build().await.context("falha ao montar o harness")?;
        harness
            .start()
            .await
            .context("falha ao subir o host local")?;

        let base = harness.base_url().unwrap_or_default().to_string();
        let token = harness.credential().unwrap_or_default().to_string();
        let endpoint_path = home.join("host.json");
        let _endpoint = harness.write_endpoint(&endpoint_path).ok();

        if json {
            let payload = serde_json::json!({
                "url": base,
                "token": token,
                "profile": profile,
                "port": harness.port(),
                "endpoint": endpoint_path.display().to_string(),
            });
            println!("{}", serde_json::to_string_pretty(&payload)?);
        } else {
            println!("Host local: {base}");
            println!("Credencial (apenas nesta sessão): {token}");
            println!("Profile: {profile}");
            println!("Endpoint: {}", endpoint_path.display());
        }

        harness
            .serve()
            .await
            .context("falha ao servir o host local")
    })
}

/// Modo headless: envia um prompt e imprime a resposta.
fn ask(
    home: &Path,
    profile: &str,
    model: Option<&str>,
    base_url: Option<&str>,
    _patches: &[PathBuf],
    json: bool,
    prompt: &str,
) -> Result<()> {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .context("falha ao iniciar o runtime assíncrono")?;
    runtime.block_on(async move {
        tracing::info!(home = %home.display(), profile, "modo headless");
        let workspace = std::env::current_dir().unwrap_or_else(|_| home.to_path_buf());
        let (preset_model, preset_base) = profile_settings(home, profile);
        let mut builder = novidia_runtime::HarnessBuilder::new()
            .home(home.to_path_buf())
            .profile(profile.to_string())
            .workspace(workspace);
        if let Some(model) = model.or(preset_model.as_deref()) {
            builder = builder.model(model.to_string());
        }
        if let Some(base) = base_url.or(preset_base.as_deref()) {
            builder = builder.nvidia_base(base.to_string());
        }
        let mut harness = builder.build().await.context("falha ao montar o harness")?;
        harness
            .start()
            .await
            .context("falha ao subir o host local")?;
        let base = harness.base_url().unwrap_or_default().to_string();
        let token = harness.credential().unwrap_or_default().to_string();

        run_prompt(&base, &token, json, prompt).await
    })
}

/// Cria a sessão, envia o prompt e consome o stream de eventos.
async fn run_prompt(base: &str, token: &str, json: bool, prompt: &str) -> Result<()> {
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(300))
        .build()
        .context("falha ao criar o cliente HTTP")?;

    let body = serde_json::json!({ "title": prompt.chars().take(60).collect::<String>() });
    let session: Value = client
        .post(format!("{base}/sessions"))
        .header("x-novidia-host-token", token)
        .json(&body)
        .send()
        .await
        .context("falha ao criar a sessão")?
        .error_for_status()
        .context("o host recusou a criação da sessão")?
        .json()
        .await
        .context("resposta inválida ao criar a sessão")?;
    let session_id = session
        .get("id")
        .and_then(|value| value.as_str())
        .context("sessão sem id")?
        .to_string();

    let send = serde_json::json!({ "text": prompt });
    client
        .post(format!("{base}/sessions/{session_id}/messages"))
        .header("x-novidia-host-token", token)
        .json(&send)
        .send()
        .await
        .context("falha ao enviar o prompt")?
        .error_for_status()
        .context("o host recusou o prompt")?;

    let response = client
        .get(format!("{base}/sessions/{session_id}/events"))
        .header("x-novidia-host-token", token)
        .send()
        .await
        .context("falha ao abrir o stream de eventos")?
        .error_for_status()?;

    let mut stream = response.bytes_stream();
    let mut buffer = String::new();
    let mut done = false;
    let mut answer = String::new();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.context("falha ao ler o stream")?;
        buffer.push_str(&String::from_utf8_lossy(&chunk));
        while let Some(position) = buffer.find('\n') {
            let line = buffer[..position].to_string();
            buffer = buffer[position + 1..].to_string();
            let line = line.trim_end_matches('\r');
            let Some(payload) = line.strip_prefix("data:") else {
                continue;
            };
            let Ok(event) = serde_json::from_str::<Value>(payload.trim()) else {
                continue;
            };
            let kind = event
                .get("type")
                .and_then(|value| value.as_str())
                .unwrap_or("");
            let data = event.get("data").cloned().unwrap_or(Value::Null);
            match kind {
                "assistant.delta" => {
                    if let Some(text) = data.get("text").and_then(|value| value.as_str()) {
                        answer.push_str(text);
                        if !json {
                            print!("{text}");
                            use std::io::Write;
                            let _ = std::io::stdout().flush();
                        }
                    }
                }
                "agent.done" => done = true,
                "agent.error" => {
                    let message = data
                        .get("message")
                        .and_then(|value| value.as_str())
                        .unwrap_or("erro desconhecido");
                    anyhow::bail!("o agente falhou: {message}");
                }
                _ => {}
            }
        }
        if done {
            break;
        }
    }

    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({ "answer": answer }))?
        );
    } else {
        println!();
    }
    Ok(())
}

/// Lista os profiles disponíveis em `$NOVIDIA_HOME/profiles`.
fn profiles(home: &Path, json: bool) -> Result<()> {
    let layout = novidia_boot::paths::Layout::new(home);
    let directory = layout.profiles_dir();
    let mut names = Vec::new();
    match std::fs::read_dir(&directory) {
        Ok(entries) => {
            for entry in entries.filter_map(|entry| entry.ok()) {
                if entry.path().is_dir()
                    && let Some(name) = entry.file_name().to_str()
                {
                    names.push(name.to_string());
                }
            }
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            if json {
                println!("{}", serde_json::json!({ "profiles": [] }));
            } else {
                println!("Nenhum profile encontrado em {}", directory.display());
            }
            return Ok(());
        }
        Err(error) => return Err(error).context("falha ao ler os profiles"),
    }
    names.sort();
    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({ "profiles": names }))?
        );
    } else {
        for name in names {
            println!("{name}");
        }
    }
    Ok(())
}

/// Gerencia os plugins instalados de um profile.
fn plugins(home: &Path, profile: &str, action: PluginAction, json: bool) -> Result<()> {
    let layout = novidia_boot::paths::Layout::new(home);
    let profile_dir = layout.profile_dir(profile);
    std::fs::create_dir_all(&profile_dir).ok();
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .context("falha ao iniciar o runtime assíncrono")?;
    runtime.block_on(async move {
        let mut manager = PluginManager::open(&profile_dir)
            .await
            .context("falha ao abrir o gerenciador de plugins")?;

        let mut result = serde_json::json!({ "profile": profile });
        let listing = matches!(action, PluginAction::List);
        match action {
            PluginAction::List => {
                let plugins = manager
                    .installed()
                    .iter()
                    .map(|plugin| {
                        serde_json::json!({
                            "name": plugin.name,
                            "version": plugin.version.to_string(),
                            "bundle": plugin.bundle,
                            "enabled": plugin.enabled,
                            "provides": plugin.provides,
                        })
                    })
                    .collect::<Vec<_>>();
                result["plugins"] = Value::Array(plugins);
            }
            PluginAction::Install(names) => {
                let mut installed = Vec::new();
                for name in names {
                    let bundle = resolve_bundle(home, &profile_dir, &name)
                        .with_context(|| format!("bundle não encontrado: {name}"))?;
                    let plugin = manager
                        .install_from_bundle(&bundle, &name)
                        .await
                        .context("falha ao instalar o plugin")?;
                    installed.push(plugin.name);
                }
                result["installed"] = serde_json::json!(installed);
            }
            PluginAction::Enable(names) => {
                let mut sink = novidia_boot::RecordingSink::new();
                for name in &names {
                    manager
                        .enable(name.as_str(), &mut sink)
                        .await
                        .with_context(|| format!("falha ao habilitar o plugin {name}"))?;
                }
                result["enabled"] = serde_json::json!(names.clone());
            }
            PluginAction::Disable(names) => {
                for name in &names {
                    manager
                        .disable(name.as_str())
                        .await
                        .with_context(|| format!("falha ao desabilitar o plugin {name}"))?;
                }
                result["disabled"] = serde_json::json!(names.clone());
            }
            PluginAction::Remove(names) => {
                for name in &names {
                    manager
                        .remove(name.as_str())
                        .await
                        .with_context(|| format!("falha ao remover o plugin {name}"))?;
                }
                result["removed"] = serde_json::json!(names.clone());
            }
        }

        if json {
            println!("{}", serde_json::to_string_pretty(&result)?);
        } else if listing {
            for plugin in manager.installed() {
                println!(
                    "{} {} [{}]{}",
                    plugin.name,
                    plugin.version,
                    plugin.bundle,
                    if plugin.enabled { " (ativo)" } else { "" }
                );
            }
        } else {
            println!("{}", serde_json::to_string_pretty(&result)?);
        }
        Ok(())
    })
}

/// Lê o modelo e a URL base declarados no preset do profile.
fn profile_settings(home: &Path, profile: &str) -> (Option<String>, Option<String>) {
    let layout = novidia_boot::paths::Layout::new(home);
    let path = layout.preset(profile);
    let Ok(text) = std::fs::read_to_string(path) else {
        return (None, None);
    };
    let Ok(value) = serde_yaml::from_str::<Value>(&text) else {
        return (None, None);
    };
    let settings = value.get("settings");
    let model = settings
        .and_then(|settings| settings.get("model"))
        .and_then(Value::as_str)
        .map(str::to_string);
    let base = settings
        .and_then(|settings| settings.get("baseUrl").or_else(|| settings.get("base_url")))
        .and_then(Value::as_str)
        .map(str::to_string);
    (model, base)
}

/// Procura o bundle de um plugin nos diretórios conhecidos do harness.
fn resolve_bundle(home: &Path, profile_dir: &Path, name: &str) -> Result<novidia_boot::Bundle> {
    let candidates = [
        home.join("bundles").join(name),
        profile_dir.join(name),
        home.join("market").join(name),
    ];
    for candidate in candidates {
        if candidate.join("bundle.yml").exists() {
            return novidia_boot::Bundle::load(&candidate)
                .with_context(|| format!("bundle inválido: {}", candidate.display()));
        }
    }
    anyhow::bail!("bundle não encontrado: {name}")
}

/// Lista, busca e instala plugins do mercado local.
fn market(home: &Path, profile: &str, action: MarketAction, json: bool) -> Result<()> {
    let layout = novidia_boot::paths::Layout::new(home);
    let market = match PluginMarket::open(layout.market_dir()) {
        Ok(market) => market,
        Err(error) => {
            // Sem catálogo local o mercado é apenas vazio; não é um erro fatal.
            tracing::debug!(%error, "mercado sem catálogo");
            if json {
                println!("{}", serde_json::json!({ "entries": [] }));
            } else {
                println!("Nenhuma entrada no mercado local.");
            }
            return Ok(());
        }
    };
    match action {
        MarketAction::List | MarketAction::Search { .. } => {
            let entries = match &action {
                MarketAction::Search { query, tags } => market.search(query.as_deref(), tags),
                _ => market.entries(),
            };
            let payload = entries
                .iter()
                .map(|entry| {
                    serde_json::json!({
                        "name": entry.name,
                        "version": entry.version,
                        "description": entry.description,
                        "tags": entry.tags,
                        "plugins": entry.plugins,
                    })
                })
                .collect::<Vec<_>>();
            if json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&serde_json::json!({ "entries": payload }))?
                );
            } else {
                for entry in payload {
                    println!(
                        "{} {} — {}",
                        entry["name"].as_str().unwrap_or_default(),
                        entry["version"].as_str().unwrap_or_default(),
                        entry["description"].as_str().unwrap_or_default()
                    );
                }
            }
            Ok(())
        }
        MarketAction::Install { name, version } => {
            let runtime = tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .build()
                .context("falha ao iniciar o runtime assíncrono")?;
            runtime.block_on(async move {
                let profile_dir = layout.profile_dir(profile);
                std::fs::create_dir_all(&profile_dir).ok();
                let mut manager = PluginManager::open(&profile_dir)
                    .await
                    .context("falha ao abrir o gerenciador de plugins")?;
                let installed = market
                    .install(&name, &mut manager)
                    .await
                    .with_context(|| format!("falha ao instalar {name}"))?;
                let payload = serde_json::json!({
                    "profile": profile,
                    "entry": name,
                    "version": version,
                    "installed": installed,
                });
                if json {
                    println!("{}", serde_json::to_string_pretty(&payload)?);
                } else {
                    println!("{name}: {}", installed.join(", "));
                }
                Ok(())
            })
        }
    }
}

/// Compõe as camadas do profile e mostra o plano de boot.
fn doctor(home: &Path, profile: &str, patches: &[PathBuf], json: bool) -> Result<()> {
    let plan = build_plan(home, profile, patches)?;
    if json {
        println!("{}", serde_json::to_string_pretty(&plan)?);
    } else {
        println!("profile: {}", plan.profile);
        println!("plugins habilitados: {}", plan.enabled_plugins().join(", "));
        for diagnostic in &plan.diagnostics {
            println!(
                "{:?} {}: {}",
                diagnostic.severity, diagnostic.code, diagnostic.message
            );
        }
    }
    Ok(())
}

/// Compõe o plano de boot do profile com os bundles e patches pedidos.
fn build_plan(home: &Path, profile: &str, patches: &[PathBuf]) -> Result<BootPlan> {
    let layout = novidia_boot::paths::Layout::new(home);
    let mut builder = BootBuilder::new(layout.clone(), profile);
    for bundle in discover_bundles(&layout, profile) {
        builder = builder.bundle(bundle);
    }
    if let Ok(preset) = novidia_boot::Preset::load_named(&layout, profile) {
        builder = builder.preset(preset);
    }
    builder
        .overlays(patches.iter().cloned())
        .plan()
        .context("falha ao compor o plano de boot")
}

/// Carrega os bundles declarados pelo profile, quando existem.
fn discover_bundles(
    layout: &novidia_boot::paths::Layout,
    profile: &str,
) -> Vec<novidia_boot::Bundle> {
    let preset_path = layout.preset(profile);
    let Ok(text) = std::fs::read_to_string(&preset_path) else {
        return Vec::new();
    };
    let Ok(value) = serde_yaml::from_str::<Value>(&text) else {
        return Vec::new();
    };
    value
        .get("bundles")
        .and_then(|value| value.as_array())
        .map(|items| {
            items
                .iter()
                .filter_map(|item| item.as_str())
                .filter_map(|name| {
                    let path = layout
                        .presets_dir()
                        .parent()
                        .map(|root| root.join("bundles").join(name))
                        .unwrap_or_default();
                    novidia_boot::Bundle::load(path).ok()
                })
                .collect()
        })
        .unwrap_or_default()
}

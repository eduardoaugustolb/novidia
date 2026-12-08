//! Command line parsing for the harness launcher.

use std::path::PathBuf;

use crate::error::{BootError, Result};

/// Program name used in usage and error messages.
pub const PROGRAM: &str = "novidia";

/// Top level usage text.
pub const USAGE: &str = "\
novidia — boot the NOVIDIA Harness

Usage:
  novidia serve [--profile <name>] [--patch <path>]... [--port <port>] [--model <name>] [--base-url <url>] [--verbose] [--json] [-- <app-args>...]
  novidia ask [<prompt>] [--profile <name>] [--patch <path>]... [--model <name>] [--base-url <url>] [--verbose] [--json]
  novidia acp [--profile <name>] [--patch <path>]... [--model <name>] [--base-url <url>] [--verbose] [--json]
  novidia profiles [--json]
  novidia plugins <install|enable|disable|remove|list> [<plugin>...] [--profile <name>] [--json]
  novidia market <list|search|install> [<query>|<name>] [--tag <tag>]... [--version <version>] [--profile <name>] [--json]
  novidia doctor [--profile <name>] [--patch <path>]... [--json]

Options:
  --profile <name>   profile under the harness home to boot
  --patch <path>     extra patch overlay, applied after the profile layer (repeatable)
  --port <port>      port of the HTTP server (serve only)
  --model <name>     model used by the agent (overrides the profile)
  --base-url <url>   base URL of the LLM provider (overrides the profile)
  -v, --verbose      emit diagnostic logging
  --json             print machine readable output
  -h, --help         show this help
  -V, --version      show the harness version";

/// A plugin operation requested on the command line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PluginAction {
    /// Install plugins from bundles.
    Install(Vec<String>),
    /// Enable installed plugins.
    Enable(Vec<String>),
    /// Disable installed plugins.
    Disable(Vec<String>),
    /// Remove installed plugins.
    Remove(Vec<String>),
    /// List installed plugins.
    List,
}

/// A market operation requested on the command line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MarketAction {
    /// List every catalog entry.
    List,
    /// Search the catalog by text and tags.
    Search {
        /// Free text query.
        query: Option<String>,
        /// Tags the entry must carry.
        tags: Vec<String>,
    },
    /// Install an entry from the catalog.
    Install {
        /// Entry name.
        name: String,
        /// Requested version, when the command line pinned one.
        version: Option<String>,
    },
}

/// The resolved invocation.
#[derive(Debug, Clone, PartialEq)]
pub enum Invocation {
    /// Boot the harness and serve its interfaces.
    Serve {
        /// Profile to boot.
        profile: Option<String>,
        /// Model the harness uses when the profile does not name one.
        model: Option<String>,
        /// Base URL of the LLM provider.
        base_url: Option<String>,
        /// Port of the HTTP server.
        port: u16,
        /// Patch overlays applied after the profile layer.
        patches: Vec<PathBuf>,
        /// Whether verbose logging was requested.
        verbose: bool,
        /// Whether machine readable output was requested.
        json: bool,
        /// Arguments forwarded to the booted application.
        app_args: Vec<String>,
    },
    /// Run one task and print the answer.
    Ask {
        /// The task text.
        prompt: Option<String>,
        /// Profile to boot.
        profile: Option<String>,
        /// Model the harness uses when the profile does not name one.
        model: Option<String>,
        /// Base URL of the LLM provider.
        base_url: Option<String>,
        /// Patch overlays applied after the profile layer.
        patches: Vec<PathBuf>,
        /// Whether verbose logging was requested.
        verbose: bool,
        /// Whether machine readable output was requested.
        json: bool,
        /// Extra arguments forwarded to the application.
        app_args: Vec<String>,
    },
    /// Start an Agent Client Protocol (ACP) JSON-RPC server over stdio.
    Acp {
        /// Profile to boot.
        profile: Option<String>,
        /// Model the harness uses when the profile does not name one.
        model: Option<String>,
        /// Base URL of the LLM provider.
        base_url: Option<String>,
        /// Patch overlays applied after the profile layer.
        patches: Vec<PathBuf>,
        /// Whether verbose logging was requested.
        verbose: bool,
        /// Whether machine readable output was requested.
        json: bool,
    },
    /// List the known profiles.
    Profiles {
        /// Whether machine readable output was requested.
        json: bool,
    },
    /// Manage plugins of a profile.
    Plugins {
        /// The requested operation.
        action: PluginAction,
        /// Profile whose plugins are managed.
        profile: Option<String>,
        /// Whether machine readable output was requested.
        json: bool,
    },
    /// Browse or install from the plugin market.
    Market {
        /// The requested operation.
        action: MarketAction,
        /// Profile the installation targets.
        profile: Option<String>,
        /// Whether machine readable output was requested.
        json: bool,
    },
    /// Report on the health of the installation.
    Doctor {
        /// Profile to inspect.
        profile: Option<String>,
        /// Patch overlays that would be applied.
        patches: Vec<PathBuf>,
        /// Whether machine readable output was requested.
        json: bool,
    },
    /// Print help; the optional topic names the command.
    Help {
        /// The command the help was requested for.
        topic: Option<String>,
    },
    /// Print the version.
    Version,
}

/// Parsed command line.
#[derive(Debug, Clone, PartialEq)]
pub struct Cmdline {
    /// The resolved invocation.
    pub invocation: Invocation,
}

impl Cmdline {
    /// Parse the arguments of an invocation, without the program name.
    pub fn parse(args: &[String]) -> Result<Self> {
        Ok(Cmdline {
            invocation: parse_invocation(args)?,
        })
    }

    /// Whether the invocation only prints help or the version.
    pub fn is_terminal(&self) -> bool {
        matches!(
            self.invocation,
            Invocation::Help { .. } | Invocation::Version
        )
    }

    /// The patch overlays requested by the invocation.
    pub fn patches(&self) -> &[PathBuf] {
        match &self.invocation {
            Invocation::Serve { patches, .. }
            | Invocation::Ask { patches, .. }
            | Invocation::Acp { patches, .. }
            | Invocation::Doctor { patches, .. } => patches,
            _ => &[],
        }
    }

    /// The profile requested by the invocation.
    pub fn profile(&self) -> Option<&str> {
        match &self.invocation {
            Invocation::Serve { profile, .. }
            | Invocation::Ask { profile, .. }
            | Invocation::Acp { profile, .. }
            | Invocation::Doctor { profile, .. }
            | Invocation::Plugins { profile, .. }
            | Invocation::Market { profile, .. } => profile.as_deref(),
            _ => None,
        }
    }

    /// The model requested by the invocation.
    pub fn model(&self) -> Option<&str> {
        match &self.invocation {
            Invocation::Serve { model, .. }
            | Invocation::Ask { model, .. }
            | Invocation::Acp { model, .. } => model.as_deref(),
            _ => None,
        }
    }

    /// The base URL of the LLM provider requested by the invocation.
    pub fn base_url(&self) -> Option<&str> {
        match &self.invocation {
            Invocation::Serve { base_url, .. }
            | Invocation::Ask { base_url, .. }
            | Invocation::Acp { base_url, .. } => base_url.as_deref(),
            _ => None,
        }
    }

    /// Whether verbose logging was requested.
    pub fn verbose(&self) -> bool {
        match &self.invocation {
            Invocation::Serve { verbose, .. }
            | Invocation::Ask { verbose, .. }
            | Invocation::Acp { verbose, .. } => *verbose,
            _ => false,
        }
    }

    /// Whether machine readable output was requested.
    pub fn json(&self) -> bool {
        match &self.invocation {
            Invocation::Serve { json, .. }
            | Invocation::Ask { json, .. }
            | Invocation::Acp { json, .. }
            | Invocation::Profiles { json }
            | Invocation::Plugins { json, .. }
            | Invocation::Market { json, .. }
            | Invocation::Doctor { json, .. } => *json,
            _ => false,
        }
    }
}

/// Commands accepted by the parser.
const COMMANDS: [&str; 7] = [
    "serve", "ask", "acp", "profiles", "plugins", "market", "doctor",
];

fn parse_invocation(args: &[String]) -> Result<Invocation> {
    let mut profile: Option<String> = None;
    let mut patches: Vec<PathBuf> = Vec::new();
    let mut port: Option<u16> = None;
    let mut model: Option<String> = None;
    let mut base_url: Option<String> = None;
    let mut verbose = false;
    let mut json = false;
    let mut command: Option<String> = None;
    let mut positionals: Vec<String> = Vec::new();
    let mut app_args: Vec<String> = Vec::new();
    let mut tags: Vec<String> = Vec::new();
    let mut version: Option<String> = None;
    let mut help_requested = false;
    let mut help_topic: Option<String> = None;
    let mut passthrough = false;

    let mut index = 0usize;
    while index < args.len() {
        let arg = args[index].as_str();
        index += 1;
        if passthrough {
            app_args.push(arg.to_string());
            continue;
        }
        if arg == "--" {
            passthrough = true;
            continue;
        }
        if let Some(long) = arg.strip_prefix("--") {
            let (name, inline) = match long.split_once('=') {
                Some((name, value)) => (name, Some(value.to_string())),
                None => (long, None),
            };
            match name {
                "profile" => profile = Some(take_value("--profile", inline, args, &mut index)?),
                "patch" => patches.push(PathBuf::from(take_value(
                    "--patch", inline, args, &mut index,
                )?)),
                "port" => {
                    let raw = take_value("--port", inline, args, &mut index)?;
                    port = Some(raw.parse::<u16>().map_err(|_| {
                        BootError::Cmdline(format!(
                            "invalid value for --port: {raw:?} is not a port number between 0 and 65535"
                        ))
                    })?);
                }
                "model" => model = Some(take_value("--model", inline, args, &mut index)?),
                "base-url" => {
                    base_url = Some(take_value("--base-url", inline, args, &mut index)?);
                }
                "version" if command.as_deref() == Some("market") => {
                    version = Some(take_value("--version", inline, args, &mut index)?);
                }
                "version" => return Ok(Invocation::Version),
                "verbose" => verbose = true,
                "json" => json = true,
                "help" => {
                    help_requested = true;
                    help_topic = command.clone();
                }
                "tag" => tags.push(take_value("--tag", inline, args, &mut index)?),
                other => {
                    return Err(BootError::Cmdline(format!(
                        "unknown option --{other}\n\n{USAGE}"
                    )));
                }
            }
            continue;
        }
        if arg.len() > 1 && arg.starts_with('-') {
            match arg {
                "-h" => {
                    help_requested = true;
                    help_topic = command.clone();
                }
                "-v" => verbose = true,
                "-V" => return Ok(Invocation::Version),
                other => {
                    return Err(BootError::Cmdline(format!(
                        "unknown option {other}\n\n{USAGE}"
                    )));
                }
            }
            continue;
        }
        if command.is_none() {
            if COMMANDS.contains(&arg) {
                command = Some(arg.to_string());
            } else {
                return Err(BootError::Cmdline(format!(
                    "unknown command {arg:?}\n\n{USAGE}"
                )));
            }
            continue;
        }
        positionals.push(arg.to_string());
    }

    if help_requested {
        return Ok(Invocation::Help { topic: help_topic });
    }

    match command.as_deref() {
        Some("serve") => Ok(Invocation::Serve {
            profile,
            model,
            base_url,
            port: port.unwrap_or(3080),
            patches,
            verbose,
            json,
            app_args: merge(positionals, app_args),
        }),
        Some("ask") => {
            let mut iter = positionals.into_iter();
            let prompt = iter.next();
            Ok(Invocation::Ask {
                prompt,
                profile,
                model,
                base_url,
                patches,
                verbose,
                json,
                app_args: merge(iter.collect(), app_args),
            })
        }
        Some("acp") => Ok(Invocation::Acp {
            profile,
            model,
            base_url,
            patches,
            verbose,
            json,
        }),
        Some("profiles") => Ok(Invocation::Profiles { json }),
        Some("plugins") => {
            let action = parse_plugin_action(&positionals)?;
            Ok(Invocation::Plugins {
                action,
                profile,
                json,
            })
        }
        Some("market") => {
            let action = parse_market_action(&positionals, tags, version)?;
            Ok(Invocation::Market {
                action,
                profile,
                json,
            })
        }
        Some("doctor") => Ok(Invocation::Doctor {
            profile,
            patches,
            json,
        }),
        None => Err(BootError::Cmdline(format!(
            "a command is required\n\n{USAGE}"
        ))),
        Some(other) => Err(BootError::Cmdline(format!(
            "unknown command {other:?}\n\n{USAGE}"
        ))),
    }
}

fn merge(positionals: Vec<String>, app_args: Vec<String>) -> Vec<String> {
    let mut merged = positionals;
    merged.extend(app_args);
    merged
}

fn parse_plugin_action(positionals: &[String]) -> Result<PluginAction> {
    let Some(action) = positionals.first() else {
        return Err(BootError::Cmdline(
            "plugins needs an operation: install, enable, disable, remove or list".to_string(),
        ));
    };
    let names: Vec<String> = positionals[1..].to_vec();
    match action.as_str() {
        "install" => Ok(PluginAction::Install(names)),
        "enable" => Ok(PluginAction::Enable(names)),
        "disable" => Ok(PluginAction::Disable(names)),
        "remove" => Ok(PluginAction::Remove(names)),
        "list" => Ok(PluginAction::List),
        other => Err(BootError::Cmdline(format!(
            "unknown plugins operation {other:?}: expected install, enable, disable, remove or list"
        ))),
    }
}

fn parse_market_action(
    positionals: &[String],
    tags: Vec<String>,
    version: Option<String>,
) -> Result<MarketAction> {
    let Some(action) = positionals.first() else {
        return Err(BootError::Cmdline(
            "market needs an operation: list, search or install".to_string(),
        ));
    };
    match action.as_str() {
        "list" => Ok(MarketAction::List),
        "search" => {
            let query = positionals.get(1).cloned();
            Ok(MarketAction::Search { query, tags })
        }
        "install" => {
            let Some(name) = positionals.get(1) else {
                return Err(BootError::Cmdline(
                    "market install needs the name of the entry".to_string(),
                ));
            };
            Ok(MarketAction::Install {
                name: name.clone(),
                version,
            })
        }
        other => Err(BootError::Cmdline(format!(
            "unknown market operation {other:?}: expected list, search or install"
        ))),
    }
}

fn take_value(
    flag: &str,
    inline: Option<String>,
    args: &[String],
    index: &mut usize,
) -> Result<String> {
    if let Some(value) = inline {
        if value.is_empty() {
            return Err(BootError::Cmdline(format!("{flag} needs a value")));
        }
        return Ok(value);
    }
    let Some(value) = args.get(*index) else {
        return Err(BootError::Cmdline(format!("{flag} needs a value")));
    };
    *index += 1;
    if value.is_empty() {
        return Err(BootError::Cmdline(format!("{flag} needs a value")));
    }
    Ok(value.clone())
}

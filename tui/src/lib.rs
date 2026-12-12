//! Reconstrucao em Rust da TUI do Novidia (original em tui/, baseada na pi-tui).

pub mod app;
pub mod backend_client;
pub mod cli;
pub mod clipboard;
pub mod commands;
pub mod format;
pub mod home;
pub mod legacy;
pub mod palette;
pub mod pi_tui;
mod subagents;
pub mod update;
pub mod workspace_preferences;

/// Agente ureq com status HTTP não-erro (para ler corpos de erro), usado por
/// módulos fora do cliente principal.
pub fn backend_client_test_agent(timeout: std::time::Duration) -> ureq::Agent {
    ureq::Agent::new_with_config(
        ureq::Agent::config_builder()
            .http_status_as_error(false)
            .timeout_global(Some(timeout))
            .build(),
    )
}

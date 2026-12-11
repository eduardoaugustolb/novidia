//! Novidia backend em Rust — port de `backend/` (TypeScript).
//!
//! Estrutura hexagonal espelhando os módulos TS, um arquivo por
//! responsabilidade. Esta pasta NÃO é o padrão de produção até ser
//! comprovada estável (ver `README.md`).

pub mod backend_hub;
pub mod cli;
pub mod dashboard_state;
pub mod http;
pub mod identity;
mod identity_options;
mod identity_script;
pub mod model_metadata;
pub mod models;
pub mod playground;
pub mod proxy;
pub mod supervisor;
pub mod resources;
pub mod telemetry;
pub mod updater;

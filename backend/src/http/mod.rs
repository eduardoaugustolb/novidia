//! Servidor HTTP/SSE/WebSocket — port de `backend/http.ts`.
//! Os tipos agnósticos vivem em `types`; o núcleo do proxy e o servidor
//! axum são ligados na sequência do port.

pub mod actions;
pub mod orchestrated;
pub mod proxy;
pub mod routes;
pub mod serve;
pub mod settings;
pub mod server;
pub mod types;

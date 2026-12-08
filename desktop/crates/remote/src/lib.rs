//! `novidia-remote`: subsistema de protocolo remoto tipado do NOVIDIA Harness.
//!
//! O crate porta a semântica do subsistema remoto do `deepseek-harness`
//! (o grupo `packages/typert` mais `packages/api/remotes` e
//! `packages/api/remote-access`) para Rust, sem depender de nenhum outro
//! crate do workspace.
//!
//! # Módulos
//!
//! - [`protocol`]: envelopes [`RemoteRequest`](protocol::RemoteRequest) /
//!   [`RemoteResponse`](protocol::RemoteResponse),
//!   [`RemoteError`](protocol::RemoteError) e o schema JSON dos parâmetros;
//! - [`registry`]: registro de namespaces -> serviços e o despacho de
//!   chamadas;
//! - [`projections`]: projeções observáveis de estado (sessões e jobs);
//! - [`client`]: cliente HTTP/SSE de um host remoto, com reconexão;
//! - [`remotes`]: catálogo de harnesses remotos, persistido em JSON;
//! - [`access`]: acesso a um harness remoto (abrir sessão, listar sessões,
//!   encaminhar chamadas).
//!
//! # Semântica portada
//!
//! | Original | Rust |
//! |---|---|
//! | `Remote` / `RemoteScope` + descritores de invocação | [`RemoteMethod`](protocol::RemoteMethod) + [`RemoteSchema`](protocol::RemoteSchema) |
//! | Envelopes de request/response do gateway | [`RemoteRequest`](protocol::RemoteRequest) / [`RemoteResponse`](protocol::RemoteResponse) |
//! | `RemoteError` com código e detalhes | [`RemoteError`](protocol::RemoteError) |
//! | `ctx.typert.local.remotes` (namespaces registrados) | [`RemoteRegistry`](registry::RemoteRegistry) |
//! | Namespace `ns/method` com validação de entrada | [`RemoteRegistry::dispatch`](registry::RemoteRegistry::dispatch) |
//! | Projeções de roster de jobs, catálogo de subagentes e estado de sessão | [`ProjectionRegistry`](projections::ProjectionRegistry) |
//! | Gateway com carriers e reconexão do cliente | [`RemoteClient`](client::RemoteClient) |
//! | Catálogo de harnesses remotos | [`RemotesRegistry`](remotes::RemotesRegistry) |
//! | `api/remote-access` (abrir/listar/encaminhar) | [`RemoteAccess`](access::RemoteAccess) |
//!
//! # O que ficou de fora
//!
//! - **Generator**: o gerador de grafo de tipos em build time do original
//!   (`packages/typert/generator`) não é portado. Em Rust os tipos do
//!   protocolo são os próprios tipos do compilador; o schema JSON por método
//!   continua disponível para descrever e validar os parâmetros na fronteira
//!   da rede.
//! - **Loader**: o carregador automático de artefatos gerados do original
//!   (`packages/typert/loader`) não faz sentido em Rust: não há artefato
//!   gerado para carregar.
//! - **Controle de acesso por papel**: o `RemoteAccessService` do original
//!   decide, no host, quais chamadas um par não dono pode fazer. Ele depende
//!   do registro de `Principal` e das políticas por pacote de negócio, que
//!   vivem no host e não no cliente; ver [`access`].
//! - **Codecs de bytes e streams bidirecionais**: o protocolo remoto
//!   original trafega `Uint8Array` e streams com canal de retorno. Aqui o
//!   transporte é JSON puro e os streams são de mão única (SSE).
//!
//! # Lacunas de integração
//!
//! O `novidia-host` ainda não expõe as rotas `/remote/call` e
//! `/remote/events`; expor o gateway remoto no host exige editar o crate
//! `novidia-host`, fora do escopo deste crate. O contrato de rede está
//! definido em [`client`].

#![warn(missing_docs)]

pub mod access;
pub mod client;
pub mod projections;
pub mod protocol;
pub mod registry;
pub mod remotes;

pub use access::RemoteAccess;
pub use client::{ReconnectPolicy, RemoteClient, RemoteClientError};
pub use projections::{JobProjection, ProjectionError, ProjectionRegistry, SessionProjection};
pub use protocol::{
    CREDENTIAL_HEADER, LEGACY_CREDENTIAL_HEADER, RemoteError, RemoteEvent, RemoteMethod,
    RemoteRequest, RemoteResponse, RemoteSchema, SchemaError,
};
pub use registry::{RegistryError, RemoteRegistry, RemoteService};
pub use remotes::{RemoteEntry, RemotesError, RemotesRegistry};

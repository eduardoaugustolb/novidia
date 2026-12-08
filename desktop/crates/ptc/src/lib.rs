//! `novidia-ptc`: program execution capability (PTC) of the NOVIDIA harness.
//!
//! The crate ports the execution seam of the original TypeScript harness: one
//! program runs against host-provided asynchronous functions and the service
//! reports what the program printed, what it returned and how it failed.
//!
//! Instead of executing TypeScript in a Node process, the runtime evaluates a
//! small deterministic expression language implemented in this crate. The
//! language supports literals, lists, maps, variables, arithmetic, comparison
//! and logical operators, calls to the host bindings, simple function
//! definitions and captured output.
//!
//! # Modes
//!
//! - [`PtcMode::FunctionBody`]: the program is the body of one async function.
//!   It runs once, may use `return` and its memory dies with the call.
//! - [`PtcMode::Repl`]: every statement is evaluated in sequence and the
//!   environment is retained for the same state owner.
//! - [`PtcMode::Script`]: like the REPL, but the environment is retained only
//!   when script persistence is enabled in the runtime configuration.
//!
//! # Example
//!
//! ```no_run
//! use std::sync::Arc;
//!
//! use novidia_ptc::{FilePolicy, PtcRequest, PtcRuntime};
//!
//! # async fn example() -> Result<(), Box<dyn std::error::Error>> {
//! let runtime = novidia_ptc::InterpreterRuntime::new(
//!     novidia_ptc::RuntimeConfig::new("/workspace"),
//! )
//! .await?;
//! let request = PtcRequest {
//!     program: "let answer = 6 * 7; answer".to_owned(),
//!     file_policy: FilePolicy::ReadOnly,
//!     ..PtcRequest::default()
//! };
//! let result = runtime.run(request).await?;
//! assert_eq!(result.value, Some(serde_json::json!(42)));
//! # Ok(())
//! # }
//! ```

#![warn(missing_docs)]

mod bindings;
mod evaluator;
mod lexer;
mod parser;
mod runtime;
mod tool;
mod types;
mod value;

pub use bindings::standard_bindings;
pub use runtime::{InterpreterRuntime, PtcRuntime, RuntimeConfig};
pub use tool::{RunCodeTool, register_ptc_tool, register_ptc_tool_with};
pub use types::{
    BindingKind, FilePolicy, PtcBinding, PtcError, PtcFailure, PtcFailureKind, PtcMode, PtcRequest,
    PtcResult,
};

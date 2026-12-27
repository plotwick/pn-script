//! Compiles and runs TradingView Pine Script indicators of version 5 and version 6.
//!
//! The behavior comes from the public user manual and the public reference manual. This crate has
//! no source code of TradingView and no community script.
//!
//! The layers are the lexer, the parser, the check pass, and the evaluator. `PineEngine` connects
//! them.

pub mod ast;
mod builtins;
mod check;
mod engine;
mod eval;
mod highlight;
mod lexer;
mod objects;
mod output;
mod parser;
mod program;
#[doc(hidden)]
pub mod security;
pub mod token;
mod value;

pub use builtins::vars::source_names;
pub use engine::PineEngine;
pub use highlight::highlight;
pub use lexer::{lex, version};
pub use parser::parse;

/// The shared types, so that a host needs only this dependency.
pub use study_core;

#[cfg(doctest)]
#[doc = include_str!("../README.md")]
struct ReadmeExample;

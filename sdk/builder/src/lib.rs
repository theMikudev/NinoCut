//! Self-contained SDK builder for NinoCut effect plugins.
//!
//! The crate validates `marketplace.json` (schema `ninocut.plugin/v2` or
//! `ninocut.plugin/v3`), checks README and declared skill files, parses and
//! type-checks `effect.ncut`, generates a standalone `ninocut.effect/v1` or
//! `ninocut.effect/v2` WebAssembly module with `wat`, and writes
//! `plugin.wasm` atomically.

pub mod builder;
pub mod cli;
pub mod compiler;
pub mod dsl;
pub mod error;
pub mod metadata;
pub mod package;
pub mod v3;

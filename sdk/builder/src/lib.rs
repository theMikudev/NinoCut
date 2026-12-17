//! Self-contained SDK builder for NinoCut effect plugins.
//!
//! The crate validates `marketplace.json` (schema `ninocut.plugin/v2`),
//! checks README presence, parses and type-checks `effect.ncut`, generates a
//! standalone `ninocut.effect/v1` WebAssembly module with `wat`, and writes
//! `plugin.wasm` atomically.

pub mod builder;
pub mod cli;
pub mod compiler;
pub mod dsl;
pub mod error;
pub mod metadata;
pub mod v3;

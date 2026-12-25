//! Shared fixtures and a loopback mock HTTP server for plugin tests.

#![allow(dead_code)]

use std::fs;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use ninocut_plugins::manifest::{
    EffectMetadata, EffectParam, PluginManifest, PLUGIN_SCHEMA,
};
use ninocut_plugins::{InstalledPlugin, PluginRegistry};

static NEXT_ROOT: AtomicU64 = AtomicU64::new(0);

/// Creates a unique temporary directory for one test.
pub fn temp_root(label: &str) -> PathBuf {
    let unique = NEXT_ROOT.fetch_add(1, Ordering::Relaxed);
    let root = std::env::temp_dir().join(format!(
        "ninocut-plugins-test-{}-{unique}-{label}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).expect("create temporary plugin root");
    root
}

/// Compiles a WAT fixture into a WebAssembly binary.
pub fn compile_wat(wat: &str) -> Vec<u8> {
    wat::parse_str(wat).expect("compile WAT fixture")
}

/// A 2x2 effect that XORs every RGB channel with `params[0]` and copies alpha.
/// The output descriptor is written at guest offset 64.
pub const EFFECT_WAT: &str = r#"
(module
  (memory (export "memory") 2 8)
  (global $heap (mut i32) (i32.const 1024))
  (func $alloc_impl (param $len i32) (result i32)
    (local $pointer i32)
    (local.set $pointer (global.get $heap))
    (global.set $heap
      (i32.and
        (i32.add
          (i32.add (local.get $pointer) (local.get $len))
          (i32.const 7))
        (i32.const -8)))
    (local.get $pointer))
  (func (export "alloc") (param $len i32) (result i32)
    (call $alloc_impl (local.get $len)))
  (func (export "dealloc") (param $pointer i32) (param $len i32))
  (func (export "process")
    (param $input i32) (param $len i32) (param $width i32) (param $height i32)
    (param $params i32) (param $params_len i32)
    (result i32)
    (local $out i32) (local $index i32) (local $mask i32)
    (local.set $mask (i32.const 0))
    (if (i32.gt_u (local.get $params_len) (i32.const 0))
      (then (local.set $mask (i32.load8_u (local.get $params)))))
    (local.set $out (call $alloc_impl (local.get $len)))
    (local.set $index (i32.const 0))
    (block $done
      (loop $loop
        (br_if $done (i32.ge_u (local.get $index) (local.get $len)))
        (i32.store8
          (i32.add (local.get $out) (local.get $index))
          (i32.xor
            (i32.load8_u (i32.add (local.get $input) (local.get $index)))
            (local.get $mask)))
        (i32.store8
          (i32.add (local.get $out) (i32.add (local.get $index) (i32.const 1)))
          (i32.xor
            (i32.load8_u (i32.add (local.get $input) (i32.add (local.get $index) (i32.const 1))))
            (local.get $mask)))
        (i32.store8
          (i32.add (local.get $out) (i32.add (local.get $index) (i32.const 2)))
          (i32.xor
            (i32.load8_u (i32.add (local.get $input) (i32.add (local.get $index) (i32.const 2))))
            (local.get $mask)))
        (i32.store8
          (i32.add (local.get $out) (i32.add (local.get $index) (i32.const 3)))
          (i32.load8_u (i32.add (local.get $input) (i32.add (local.get $index) (i32.const 3)))))
        (local.set $index (i32.add (local.get $index) (i32.const 4)))
        (br $loop)))
    (i32.store (i32.const 64) (i32.const 0))
    (i32.store (i32.const 68) (local.get $out))
    (i32.store (i32.const 72) (local.get $len))
    (i32.store (i32.const 76) (local.get $width))
    (i32.store (i32.const 80) (local.get $height))
    (i32.const 64)))
"#;

/// Copies input to a bump-allocated output and records every `dealloc` pointer
/// through `env.ninocut_trace`, zeroing the first byte of the freed buffer.
/// Used to assert output/params/input reverse deallocation order and that the
/// host copies output before calling `dealloc`.
pub const DEALLOC_ORDER_WAT: &str = r#"
(module
  (import "env" "ninocut_trace" (func $trace (param i32 i32)))
  (memory (export "memory") 1)
  (global $heap (mut i32) (i32.const 1024))
  (func $alloc_impl (param $len i32) (result i32)
    (local $pointer i32)
    (local.set $pointer (global.get $heap))
    (global.set $heap
      (i32.and
        (i32.add
          (i32.add (local.get $pointer) (local.get $len))
          (i32.const 7))
        (i32.const -8)))
    (local.get $pointer))
  (func (export "alloc") (param $len i32) (result i32)
    (call $alloc_impl (local.get $len)))
  (func (export "dealloc") (param $pointer i32) (param $len i32)
    (call $trace (i32.const 2) (local.get $pointer))
    (i32.store8 (local.get $pointer) (i32.const 0)))
  (func (export "process")
    (param $input i32) (param $len i32) (param $width i32) (param $height i32)
    (param $params i32) (param $params_len i32)
    (result i32)
    (local $out i32) (local $index i32)
    (local.set $out (call $alloc_impl (local.get $len)))
    (local.set $index (i32.const 0))
    (block $done
      (loop $loop
        (br_if $done (i32.ge_u (local.get $index) (local.get $len)))
        (i32.store8
          (i32.add (local.get $out) (local.get $index))
          (i32.load8_u (i32.add (local.get $input) (local.get $index))))
        (local.set $index (i32.add (local.get $index) (i32.const 1)))
        (br $loop)))
    (i32.store (i32.const 64) (i32.const 0))
    (i32.store (i32.const 68) (local.get $out))
    (i32.store (i32.const 72) (local.get $len))
    (i32.store (i32.const 76) (local.get $width))
    (i32.store (i32.const 80) (local.get $height))
    (i32.const 64)))
"#;

/// A module whose `process` export traps immediately.
pub const TRAPPING_WAT: &str = r#"
(module
  (memory (export "memory") 1)
  (func (export "alloc") (param $len i32) (result i32) (i32.const 1024))
  (func (export "dealloc") (param $pointer i32) (param $len i32))
  (func (export "process") (param i32 i32 i32 i32 i32 i32) (result i32)
    (unreachable)))
"#;

/// A module that imports the allowlisted trace function and returns its input.
pub const TRACING_WAT: &str = r#"
(module
  (import "env" "ninocut_trace" (func $trace (param i32 i32)))
  (memory (export "memory") 1)
  (func (export "alloc") (param $len i32) (result i32) (i32.const 1024))
  (func (export "dealloc") (param $pointer i32) (param $len i32))
  (func (export "process")
    (param $input i32) (param $len i32) (param $width i32) (param $height i32)
    (param $params i32) (param $params_len i32)
    (result i32)
    (call $trace (i32.const 1) (local.get $len))
    (i32.store (i32.const 64) (i32.const 0))
    (i32.store (i32.const 68) (local.get $input))
    (i32.store (i32.const 72) (local.get $len))
    (i32.store (i32.const 76) (local.get $width))
    (i32.store (i32.const 80) (local.get $height))
    (i32.const 64)))
"#;

/// A module that spins forever and only ends when its fuel runs out.
pub const LOOPING_WAT: &str = r#"
(module
  (memory (export "memory") 1)
  (func (export "alloc") (param $len i32) (result i32) (i32.const 1024))
  (func (export "dealloc") (param $pointer i32) (param $len i32))
  (func (export "process") (param i32 i32 i32 i32 i32 i32) (result i32)
    (loop $forever (br $forever))
    (i32.const 64)))
"#;

/// A v1 module that burns a fixed deterministic amount of fuel in a
/// 10,000-iteration loop before copying the input to a bump-allocated output.
pub const FINITE_LOOP_WAT: &str = r#"
(module
  (memory (export "memory") 2 8)
  (global $heap (mut i32) (i32.const 1024))
  (func $alloc_impl (param $len i32) (result i32)
    (local $pointer i32)
    (local.set $pointer (global.get $heap))
    (global.set $heap
      (i32.and
        (i32.add
          (i32.add (local.get $pointer) (local.get $len))
          (i32.const 7))
        (i32.const -8)))
    (local.get $pointer))
  (func (export "alloc") (param $len i32) (result i32)
    (call $alloc_impl (local.get $len)))
  (func (export "dealloc") (param $pointer i32) (param $len i32))
  (func (export "process")
    (param $input i32) (param $len i32) (param $width i32) (param $height i32)
    (param $params i32) (param $params_len i32)
    (result i32)
    (local $out i32) (local $index i32) (local $count i32)
    (local.set $count (i32.const 0))
    (block $burn_done
      (loop $burn
        (br_if $burn_done (i32.ge_u (local.get $count) (i32.const 10000)))
        (local.set $count (i32.add (local.get $count) (i32.const 1)))
        (br $burn)))
    (local.set $out (call $alloc_impl (local.get $len)))
    (local.set $index (i32.const 0))
    (block $done
      (loop $loop
        (br_if $done (i32.ge_u (local.get $index) (local.get $len)))
        (i32.store8
          (i32.add (local.get $out) (local.get $index))
          (i32.load8_u (i32.add (local.get $input) (local.get $index))))
        (local.set $index (i32.add (local.get $index) (i32.const 1)))
        (br $loop)))
    (i32.store (i32.const 64) (i32.const 0))
    (i32.store (i32.const 68) (local.get $out))
    (i32.store (i32.const 72) (local.get $len))
    (i32.store (i32.const 76) (local.get $width))
    (i32.store (i32.const 80) (local.get $height))
    (i32.const 64)))
"#;

/// A module that declares 32 MiB of minimum memory.
pub const MEMORY_HUNGRY_WAT: &str = r#"
(module
  (memory (export "memory") 512)
  (func (export "alloc") (param $len i32) (result i32) (i32.const 1024))
  (func (export "dealloc") (param $pointer i32) (param $len i32))
  (func (export "process") (param i32 i32 i32 i32 i32 i32) (result i32)
    (i32.const 64)))
"#;

/// A module that imports a WASI function the sandbox must never provide.
pub const WASI_IMPORT_WAT: &str = r#"
(module
  (import "wasi_snapshot_preview1" "fd_write" (func $fd_write (param i32 i32 i32 i32) (result i32)))
  (memory (export "memory") 1)
  (func (export "alloc") (param $len i32) (result i32) (i32.const 1024))
  (func (export "dealloc") (param $pointer i32) (param $len i32))
  (func (export "process") (param i32 i32 i32 i32 i32 i32) (result i32)
    (drop (call $fd_write (i32.const 0) (i32.const 0) (i32.const 0) (i32.const 0)))
    (i32.const 64)))
"#;

/// A module that reports a non-zero guest status.
pub const FAILING_WAT: &str = r#"
(module
  (memory (export "memory") 1)
  (func (export "alloc") (param $len i32) (result i32) (i32.const 1024))
  (func (export "dealloc") (param $pointer i32) (param $len i32))
  (func (export "process") (param i32 i32 i32 i32 i32 i32) (result i32)
    (i32.store (i32.const 64) (i32.const 7))
    (i32.const 64)))
"#;

/// A module that forgets to export `alloc`.
pub const INCOMPLETE_WAT: &str = r#"
(module
  (memory (export "memory") 1)
  (func (export "dealloc") (param $pointer i32) (param $len i32))
  (func (export "process") (param i32 i32 i32 i32 i32 i32) (result i32)
    (i32.const 64)))
"#;

/// ABI v2 module that traces context, input descriptors, and params, then
/// copies the source RGBA8 pixels to an RGBA8 output.
pub const V2_CONTEXT_WAT: &str = r#"
(module
  (import "env" "ninocut_trace" (func $trace (param i32 i32)))
  (memory (export "memory") 2 8)
  (global $heap (mut i32) (i32.const 4096))
  (func $alloc_impl (param $len i32) (result i32)
    (local $pointer i32)
    (local.set $pointer (global.get $heap))
    (global.set $heap
      (i32.and
        (i32.add
          (i32.add (local.get $pointer) (local.get $len))
          (i32.const 3))
        (i32.const -4)))
    (local.get $pointer))
  (func (export "alloc") (param $len i32) (result i32)
    (call $alloc_impl (local.get $len)))
  (func (export "dealloc") (param $pointer i32) (param $len i32))
  (func (export "process_v2") (param $ctx i32) (result i32)
    (local $out i32)
    (local $inputs i32)
    (local $source_ptr i32)
    (local $extra1_ptr i32)
    (local $extra2_ptr i32)
    (local $params_ptr i32)
    (local $width i32)
    (local $height i32)
    (local $len i32)
    (local $index i32)
    (call $trace (i32.const 1) (i32.load (local.get $ctx)))
    (local.set $width (i32.load offset=8 (local.get $ctx)))
    (local.set $height (i32.load offset=12 (local.get $ctx)))
    (call $trace (i32.const 2) (i32.wrap_i64 (i64.load offset=16 (local.get $ctx))))
    (call $trace (i32.const 3) (i32.trunc_f64_u (f64.mul (f64.load offset=24 (local.get $ctx)) (f64.const 1000))))
    (call $trace (i32.const 4) (i32.trunc_f64_u (f64.mul (f64.load offset=32 (local.get $ctx)) (f64.const 1000))))
    (call $trace (i32.const 5) (i32.load offset=40 (local.get $ctx)))
    (call $trace (i32.const 6) (i32.load offset=44 (local.get $ctx)))
    (local.set $params_ptr (i32.load offset=48 (local.get $ctx)))
    (call $trace (i32.const 7) (i32.load offset=52 (local.get $ctx)))
    (call $trace (i32.const 8) (i32.load offset=56 (local.get $ctx)))
    (local.set $inputs (i32.load offset=60 (local.get $ctx)))
    (call $trace (i32.const 9) (i32.load offset=4 (local.get $inputs)))
    (call $trace (i32.const 10) (i32.load offset=16 (local.get $inputs)))
    (call $trace (i32.const 11) (i32.load offset=20 (local.get $inputs)))
    (call $trace (i32.const 12) (i32.load offset=24 (local.get $inputs)))
    (call $trace (i32.const 13) (i32.load offset=40 (local.get $inputs)))
    (call $trace (i32.const 14) (i32.load offset=44 (local.get $inputs)))
    (call $trace (i32.const 15) (i32.load offset=48 (local.get $inputs)))
    (call $trace (i32.const 16) (i32.load offset=52 (local.get $inputs)))
    (call $trace (i32.const 17) (i32.load offset=56 (local.get $inputs)))
    (call $trace (i32.const 18) (i32.load offset=68 (local.get $inputs)))
    (call $trace (i32.const 19) (i32.load offset=80 (local.get $inputs)))
    (call $trace (i32.const 20) (i32.load offset=84 (local.get $inputs)))
    (call $trace (i32.const 21) (i32.load offset=88 (local.get $inputs)))
    (local.set $source_ptr (i32.load (local.get $inputs)))
    (call $trace (i32.const 22) (i32.load8_u (local.get $source_ptr)))
    (local.set $extra1_ptr (i32.load offset=32 (local.get $inputs)))
    (call $trace (i32.const 23) (i32.load8_u (local.get $extra1_ptr)))
    (local.set $extra2_ptr (i32.load offset=64 (local.get $inputs)))
    (call $trace (i32.const 24) (i32.load8_u (local.get $extra2_ptr)))
    (call $trace (i32.const 25) (i32.load8_u (local.get $params_ptr)))
    (call $trace (i32.const 26) (i32.load offset=64 (local.get $ctx)))
    (call $trace (i32.const 27) (i32.load offset=68 (local.get $ctx)))
    (call $trace (i32.const 28) (i32.load offset=72 (local.get $ctx)))
    (local.set $len (i32.mul (i32.mul (local.get $width) (local.get $height)) (i32.const 4)))
    (local.set $out (call $alloc_impl (local.get $len)))
    (local.set $index (i32.const 0))
    (block $done
      (loop $loop
        (br_if $done (i32.ge_u (local.get $index) (local.get $len)))
        (i32.store8
          (i32.add (local.get $out) (local.get $index))
          (i32.load8_u (i32.add (local.get $source_ptr) (local.get $index))))
        (local.set $index (i32.add (local.get $index) (i32.const 1)))
        (br $loop)))
    (i32.store (i32.const 0) (i32.const 0))
    (i32.store (i32.const 4) (local.get $out))
    (i32.store (i32.const 8) (local.get $len))
    (i32.store (i32.const 12) (local.get $width))
    (i32.store (i32.const 16) (local.get $height))
    (i32.store (i32.const 20) (i32.const 0))
    (i32.store (i32.const 24) (i32.const 0))
    (i32.store (i32.const 28) (i32.const 0))
    (i32.store (i32.const 32) (i32.const 0))
    (i32.store (i32.const 36) (i32.const 0))
    (i32.const 0)))
"#;

/// ABI v2 module that traces availability, width, height, and format for up
/// to four input descriptors (source plus three named inputs), then copies the
/// source pixels to output.
pub const V2_QUERY_WAT: &str = r#"
(module
  (import "env" "ninocut_trace" (func $trace (param i32 i32)))
  (memory (export "memory") 2 8)
  (global $heap (mut i32) (i32.const 4096))
  (func $alloc_impl (param $len i32) (result i32)
    (local $pointer i32)
    (local.set $pointer (global.get $heap))
    (global.set $heap
      (i32.and
        (i32.add
          (i32.add (local.get $pointer) (local.get $len))
          (i32.const 3))
        (i32.const -4)))
    (local.get $pointer))
  (func (export "alloc") (param $len i32) (result i32)
    (call $alloc_impl (local.get $len)))
  (func (export "dealloc") (param $pointer i32) (param $len i32))
  (func (export "process_v2") (param $ctx i32) (result i32)
    (local $inputs i32) (local $addr i32) (local $i i32)
    (local $width i32) (local $height i32)
    (local $out i32) (local $len i32) (local $index i32) (local $source i32)
    (local.set $inputs (i32.load offset=60 (local.get $ctx)))
    (local.set $i (i32.const 0))
    (block $done
      (loop $loop
        (br_if $done (i32.ge_u (local.get $i) (i32.const 4)))
        (local.set $addr (i32.add (local.get $inputs) (i32.shl (local.get $i) (i32.const 5))))
        (call $trace (i32.add (i32.const 10) (local.get $i))
          (i32.and (i32.load offset=24 (local.get $addr)) (i32.const 1)))
        (call $trace (i32.add (i32.const 20) (local.get $i)) (i32.load offset=8 (local.get $addr)))
        (call $trace (i32.add (i32.const 30) (local.get $i)) (i32.load offset=12 (local.get $addr)))
        (call $trace (i32.add (i32.const 40) (local.get $i)) (i32.load offset=16 (local.get $addr)))
        (local.set $i (i32.add (local.get $i) (i32.const 1)))
        (br $loop)))
    (local.set $width (i32.load offset=8 (local.get $ctx)))
    (local.set $height (i32.load offset=12 (local.get $ctx)))
    (local.set $source (i32.load (local.get $inputs)))
    (local.set $len (i32.mul (i32.mul (local.get $width) (local.get $height)) (i32.const 4)))
    (local.set $out (call $alloc_impl (local.get $len)))
    (local.set $index (i32.const 0))
    (block $copy_done
      (loop $copy
        (br_if $copy_done (i32.ge_u (local.get $index) (local.get $len)))
        (i32.store8
          (i32.add (local.get $out) (local.get $index))
          (i32.load8_u (i32.add (local.get $source) (local.get $index))))
        (local.set $index (i32.add (local.get $index) (i32.const 1)))
        (br $copy)))
    (i32.store (i32.const 0) (i32.const 0))
    (i32.store (i32.const 4) (local.get $out))
    (i32.store (i32.const 8) (local.get $len))
    (i32.store (i32.const 12) (local.get $width))
    (i32.store (i32.const 16) (local.get $height))
    (i32.store (i32.const 20) (i32.const 0))
    (i32.store (i32.const 24) (i32.const 0))
    (i32.store (i32.const 28) (i32.const 0))
    (i32.store (i32.const 32) (i32.const 0))
    (i32.store (i32.const 36) (i32.const 0))
    (i32.const 0)))
"#;

/// ABI v2 module that traces every dealloc pointer, zeroes the freed byte,
/// and copies source pixels to output.
pub const V2_DEALLOC_WAT: &str = r#"
(module
  (import "env" "ninocut_trace" (func $trace (param i32 i32)))
  (memory (export "memory") 2 8)
  (global $heap (mut i32) (i32.const 4096))
  (func $alloc_impl (param $len i32) (result i32)
    (local $pointer i32)
    (local.set $pointer (global.get $heap))
    (global.set $heap
      (i32.and
        (i32.add
          (i32.add (local.get $pointer) (local.get $len))
          (i32.const 3))
        (i32.const -4)))
    (local.get $pointer))
  (func (export "alloc") (param $len i32) (result i32)
    (call $alloc_impl (local.get $len)))
  (func (export "dealloc") (param $pointer i32) (param $len i32)
    (call $trace (i32.const 2) (local.get $pointer))
    (i32.store8 (local.get $pointer) (i32.const 0)))
  (func (export "process_v2") (param $ctx i32) (result i32)
    (local $out i32)
    (local $inputs i32)
    (local $source_ptr i32)
    (local $width i32)
    (local $height i32)
    (local $len i32)
    (local $index i32)
    (local.set $width (i32.load offset=8 (local.get $ctx)))
    (local.set $height (i32.load offset=12 (local.get $ctx)))
    (local.set $inputs (i32.load offset=60 (local.get $ctx)))
    (local.set $source_ptr (i32.load (local.get $inputs)))
    (local.set $len (i32.mul (i32.mul (local.get $width) (local.get $height)) (i32.const 4)))
    (local.set $out (call $alloc_impl (local.get $len)))
    (local.set $index (i32.const 0))
    (block $done
      (loop $loop
        (br_if $done (i32.ge_u (local.get $index) (local.get $len)))
        (i32.store8
          (i32.add (local.get $out) (local.get $index))
          (i32.load8_u (i32.add (local.get $source_ptr) (local.get $index))))
        (local.set $index (i32.add (local.get $index) (i32.const 1)))
        (br $loop)))
    (i32.store (i32.const 0) (i32.const 0))
    (i32.store (i32.const 4) (local.get $out))
    (i32.store (i32.const 8) (local.get $len))
    (i32.store (i32.const 12) (local.get $width))
    (i32.store (i32.const 16) (local.get $height))
    (i32.store (i32.const 20) (i32.const 0))
    (i32.store (i32.const 24) (i32.const 0))
    (i32.store (i32.const 28) (i32.const 0))
    (i32.store (i32.const 32) (i32.const 0))
    (i32.store (i32.const 36) (i32.const 0))
    (i32.const 0)))
"#;

/// ABI v2 module that increments a persistent 32-bit counter at state_ptr,
/// copies source pixels, and writes the new counter into output byte 0.
/// Traces state flags (1), dealloc pointers (2), state length (3), state
/// pointer (4), and old counter (5). params[0] mode: 0 success, 1 non-zero
/// status after mutating state, 2 trap after mutating state.
pub const V2_STATE_WAT: &str = r#"
(module
  (import "env" "ninocut_trace" (func $trace (param i32 i32)))
  (memory (export "memory") 2 8)
  (global $heap (mut i32) (i32.const 4096))
  (func $alloc_impl (param $len i32) (result i32)
    (local $pointer i32)
    (local.set $pointer (global.get $heap))
    (global.set $heap
      (i32.and
        (i32.add
          (i32.add (local.get $pointer) (local.get $len))
          (i32.const 3))
        (i32.const -4)))
    (local.get $pointer))
  (func (export "alloc") (param $len i32) (result i32)
    (call $alloc_impl (local.get $len)))
  (func (export "dealloc") (param $pointer i32) (param $len i32)
    (call $trace (i32.const 2) (local.get $pointer))
    (i32.store8 (local.get $pointer) (i32.const 0)))
  (func (export "process_v2") (param $ctx i32) (result i32)
    (local $out i32) (local $inputs i32) (local $source_ptr i32)
    (local $width i32) (local $height i32) (local $len i32) (local $index i32)
    (local $state_ptr i32) (local $state_len i32) (local $state_flags i32)
    (local $old i32) (local $new i32) (local $mode i32)
    (local $params i32) (local $params_len i32)
    (local.set $state_flags (i32.load offset=72 (local.get $ctx)))
    (local.set $state_len (i32.load offset=68 (local.get $ctx)))
    (local.set $state_ptr (i32.load offset=64 (local.get $ctx)))
    (call $trace (i32.const 1) (local.get $state_flags))
    (call $trace (i32.const 3) (local.get $state_len))
    (call $trace (i32.const 4) (local.get $state_ptr))
    (local.set $old (i32.const 0))
    (if
      (i32.and
        (i32.ge_u (local.get $state_len) (i32.const 4))
        (i32.ne (local.get $state_ptr) (i32.const 0)))
      (then (local.set $old (i32.load (local.get $state_ptr)))))
    (call $trace (i32.const 5) (local.get $old))
    (local.set $new (i32.add (local.get $old) (i32.const 1)))
    (if
      (i32.and
        (i32.ge_u (local.get $state_len) (i32.const 4))
        (i32.ne (local.get $state_ptr) (i32.const 0)))
      (then (i32.store (local.get $state_ptr) (local.get $new))))
    (local.set $params (i32.load offset=48 (local.get $ctx)))
    (local.set $params_len (i32.load offset=52 (local.get $ctx)))
    (local.set $mode (i32.const 0))
    (if
      (i32.and
        (i32.ge_u (local.get $params_len) (i32.const 1))
        (i32.ne (local.get $params) (i32.const 0)))
      (then (local.set $mode (i32.load8_u (local.get $params)))))
    (if (i32.eq (local.get $mode) (i32.const 1))
      (then
        (i32.store offset=0 (i32.const 0) (i32.const 7))
        (return (i32.const 0))))
    (if (i32.eq (local.get $mode) (i32.const 2))
      (then (unreachable)))
    (local.set $width (i32.load offset=8 (local.get $ctx)))
    (local.set $height (i32.load offset=12 (local.get $ctx)))
    (local.set $inputs (i32.load offset=60 (local.get $ctx)))
    (local.set $source_ptr (i32.load (local.get $inputs)))
    (local.set $len (i32.mul (i32.mul (local.get $width) (local.get $height)) (i32.const 4)))
    (local.set $out (call $alloc_impl (local.get $len)))
    (local.set $index (i32.const 0))
    (block $done
      (loop $loop
        (br_if $done (i32.ge_u (local.get $index) (local.get $len)))
        (i32.store8
          (i32.add (local.get $out) (local.get $index))
          (i32.load8_u (i32.add (local.get $source_ptr) (local.get $index))))
        (local.set $index (i32.add (local.get $index) (i32.const 1)))
        (br $loop)))
    (i32.store8 (local.get $out) (local.get $new))
    (i32.store (i32.const 0) (i32.const 0))
    (i32.store (i32.const 4) (local.get $out))
    (i32.store (i32.const 8) (local.get $len))
    (i32.store (i32.const 12) (local.get $width))
    (i32.store (i32.const 16) (local.get $height))
    (i32.store (i32.const 20) (i32.const 0))
    (i32.store (i32.const 24) (i32.const 0))
    (i32.store (i32.const 28) (i32.const 0))
    (i32.store (i32.const 32) (i32.const 0))
    (i32.store (i32.const 36) (i32.const 0))
    (i32.const 0)))
"#;

/// ABI v2 module that writes a fixed 2x2 RGBA32F linear premultiplied output.
pub const V2_RGBA32F_WAT: &str = r#"
(module
  (memory (export "memory") 2 8)
  (global $heap (mut i32) (i32.const 4096))
  (func $alloc_impl (param $len i32) (result i32)
    (local $pointer i32)
    (local.set $pointer (global.get $heap))
    (global.set $heap
      (i32.and
        (i32.add
          (i32.add (local.get $pointer) (local.get $len))
          (i32.const 3))
        (i32.const -4)))
    (local.get $pointer))
  (func (export "alloc") (param $len i32) (result i32)
    (call $alloc_impl (local.get $len)))
  (func (export "dealloc") (param $pointer i32) (param $len i32))
  (func (export "process_v2") (param $ctx i32) (result i32)
    (local $out i32)
    (local.set $out (call $alloc_impl (i32.const 64)))
    (f32.store offset=0 (local.get $out) (f32.const 0.5))
    (f32.store offset=4 (local.get $out) (f32.const 0.5))
    (f32.store offset=8 (local.get $out) (f32.const 0.5))
    (f32.store offset=12 (local.get $out) (f32.const 1.0))
    (f32.store offset=16 (local.get $out) (f32.const 0.0))
    (f32.store offset=20 (local.get $out) (f32.const 0.0))
    (f32.store offset=24 (local.get $out) (f32.const 0.0))
    (f32.store offset=28 (local.get $out) (f32.const 0.0))
    (f32.store offset=32 (local.get $out) (f32.const 0.25))
    (f32.store offset=36 (local.get $out) (f32.const 0.25))
    (f32.store offset=40 (local.get $out) (f32.const 0.25))
    (f32.store offset=44 (local.get $out) (f32.const 0.5))
    (f32.store offset=48 (local.get $out) (f32.const 1.0))
    (f32.store offset=52 (local.get $out) (f32.const 0.25))
    (f32.store offset=56 (local.get $out) (f32.const 0.0))
    (f32.store offset=60 (local.get $out) (f32.const 1.0))
    (i32.store (i32.const 0) (i32.const 0))
    (i32.store (i32.const 4) (local.get $out))
    (i32.store (i32.const 8) (i32.const 64))
    (i32.store (i32.const 12) (i32.const 2))
    (i32.store (i32.const 16) (i32.const 2))
    (i32.store (i32.const 20) (i32.const 1))
    (i32.store (i32.const 24) (i32.const 1))
    (i32.store (i32.const 28) (i32.const -2))
    (i32.store (i32.const 32) (i32.const 1))
    (i32.store (i32.const 36) (i32.const 0))
    (i32.const 0)))
"#;

/// ABI v2 module with custom 4x2 RGBA8 output dimensions.
pub const V2_CUSTOM_DIMS_WAT: &str = r#"
(module
  (memory (export "memory") 2 8)
  (global $heap (mut i32) (i32.const 4096))
  (func $alloc_impl (param $len i32) (result i32)
    (local $pointer i32)
    (local.set $pointer (global.get $heap))
    (global.set $heap
      (i32.and
        (i32.add
          (i32.add (local.get $pointer) (local.get $len))
          (i32.const 3))
        (i32.const -4)))
    (local.get $pointer))
  (func (export "alloc") (param $len i32) (result i32)
    (call $alloc_impl (local.get $len)))
  (func (export "dealloc") (param $pointer i32) (param $len i32))
  (func (export "process_v2") (param $ctx i32) (result i32)
    (local $out i32)
    (local $index i32)
    (local.set $out (call $alloc_impl (i32.const 32)))
    (local.set $index (i32.const 0))
    (block $done
      (loop $loop
        (br_if $done (i32.ge_u (local.get $index) (i32.const 32)))
        (i32.store8
          (i32.add (local.get $out) (local.get $index))
          (i32.const 17))
        (local.set $index (i32.add (local.get $index) (i32.const 1)))
        (br $loop)))
    (i32.store (i32.const 0) (i32.const 0))
    (i32.store (i32.const 4) (local.get $out))
    (i32.store (i32.const 8) (i32.const 32))
    (i32.store (i32.const 12) (i32.const 4))
    (i32.store (i32.const 16) (i32.const 2))
    (i32.store (i32.const 20) (i32.const 0))
    (i32.store (i32.const 24) (i32.const 0))
    (i32.store (i32.const 28) (i32.const 0))
    (i32.store (i32.const 32) (i32.const 0))
    (i32.store (i32.const 36) (i32.const 0))
    (i32.const 0)))
"#;

/// ABI v2 module with custom 4x2 RGBA8 output dimensions and non-zero bounds.
pub const V2_CUSTOM_BOUNDS_WAT: &str = r#"
(module
  (memory (export "memory") 2 8)
  (global $heap (mut i32) (i32.const 4096))
  (func $alloc_impl (param $len i32) (result i32)
    (local $pointer i32)
    (local.set $pointer (global.get $heap))
    (global.set $heap
      (i32.and
        (i32.add
          (i32.add (local.get $pointer) (local.get $len))
          (i32.const 3))
        (i32.const -4)))
    (local.get $pointer))
  (func (export "alloc") (param $len i32) (result i32)
    (call $alloc_impl (local.get $len)))
  (func (export "dealloc") (param $pointer i32) (param $len i32))
  (func (export "process_v2") (param $ctx i32) (result i32)
    (local $out i32)
    (local $index i32)
    (local.set $out (call $alloc_impl (i32.const 32)))
    (local.set $index (i32.const 0))
    (block $done
      (loop $loop
        (br_if $done (i32.ge_u (local.get $index) (i32.const 32)))
        (i32.store8
          (i32.add (local.get $out) (local.get $index))
          (i32.const 17))
        (local.set $index (i32.add (local.get $index) (i32.const 1)))
        (br $loop)))
    (i32.store (i32.const 0) (i32.const 0))
    (i32.store (i32.const 4) (local.get $out))
    (i32.store (i32.const 8) (i32.const 32))
    (i32.store (i32.const 12) (i32.const 4))
    (i32.store (i32.const 16) (i32.const 2))
    (i32.store (i32.const 20) (i32.const 0))
    (i32.store (i32.const 24) (i32.const -3))
    (i32.store (i32.const 28) (i32.const 5))
    (i32.store (i32.const 32) (i32.const 0))
    (i32.store (i32.const 36) (i32.const 0))
    (i32.const 0)))
"#;

/// ABI v2 module that reports overflowing u32 output dimensions.
pub const V2_OVERFLOW_DIMS_WAT: &str = r#"
(module
  (memory (export "memory") 1)
  (func (export "alloc") (param $len i32) (result i32) (i32.const 1024))
  (func (export "dealloc") (param $pointer i32) (param $len i32))
  (func (export "process_v2") (param $ctx i32) (result i32)
    (i32.store (i32.const 0) (i32.const 0))
    (i32.store (i32.const 4) (i32.const 1024))
    (i32.store (i32.const 8) (i32.const 0))
    (i32.store (i32.const 12) (i32.const -1))
    (i32.store (i32.const 16) (i32.const -1))
    (i32.store (i32.const 20) (i32.const 0))
    (i32.store (i32.const 24) (i32.const 0))
    (i32.store (i32.const 28) (i32.const 0))
    (i32.store (i32.const 32) (i32.const 0))
    (i32.store (i32.const 36) (i32.const 0))
    (i32.const 0)))
"#;

/// ABI v2 module that emits a non-finite RGBA32F output float.
pub const V2_BAD_FLOAT_WAT: &str = r#"
(module
  (memory (export "memory") 2 8)
  (global $heap (mut i32) (i32.const 4096))
  (func $alloc_impl (param $len i32) (result i32)
    (local $pointer i32)
    (local.set $pointer (global.get $heap))
    (global.set $heap
      (i32.and
        (i32.add
          (i32.add (local.get $pointer) (local.get $len))
          (i32.const 3))
        (i32.const -4)))
    (local.get $pointer))
  (func (export "alloc") (param $len i32) (result i32)
    (call $alloc_impl (local.get $len)))
  (func (export "dealloc") (param $pointer i32) (param $len i32))
  (func (export "process_v2") (param $ctx i32) (result i32)
    (local $out i32)
    (local.set $out (call $alloc_impl (i32.const 64)))
    (i32.store offset=0 (local.get $out) (i32.const 0x7fc00000))
    (i32.store (i32.const 0) (i32.const 0))
    (i32.store (i32.const 4) (local.get $out))
    (i32.store (i32.const 8) (i32.const 64))
    (i32.store (i32.const 12) (i32.const 2))
    (i32.store (i32.const 16) (i32.const 2))
    (i32.store (i32.const 20) (i32.const 1))
    (i32.store (i32.const 24) (i32.const 0))
    (i32.store (i32.const 28) (i32.const 0))
    (i32.store (i32.const 32) (i32.const 1))
    (i32.store (i32.const 36) (i32.const 0))
    (i32.const 0)))
"#;

/// Audio ABI module that scales every interleaved f32 sample by the first
/// little-endian f32 in the parameter blob (gain defaults to 1.0).
pub const AUDIO_GAIN_WAT: &str = r#"
(module
  (memory (export "memory") 2)
  (global $heap (mut i32) (i32.const 1024))
  (func $alloc_impl (param $len i32) (result i32)
    (local $pointer i32)
    (local.set $pointer (global.get $heap))
    (global.set $heap
      (i32.and
        (i32.add (i32.add (local.get $pointer) (local.get $len)) (i32.const 3))
        (i32.const -4)))
    (local.get $pointer))
  (func (export "alloc") (param $len i32) (result i32)
    (call $alloc_impl (local.get $len)))
  (func (export "dealloc") (param i32) (param i32))
  (func (export "process_audio") (param $ctx i32) (result i32)
    (local $in i32) (local $in_len i32) (local $out i32)
    (local $params i32) (local $params_len i32) (local $gain f32)
    (local $channels i32) (local $frames i32) (local $index i32)
    (local.set $in (i32.load offset=28 (local.get $ctx)))
    (local.set $in_len (i32.load offset=32 (local.get $ctx)))
    (local.set $channels (i32.load offset=12 (local.get $ctx)))
    (local.set $frames (i32.load offset=16 (local.get $ctx)))
    (local.set $params (i32.load offset=20 (local.get $ctx)))
    (local.set $params_len (i32.load offset=24 (local.get $ctx)))
    (local.set $gain (f32.const 1))
    (if (i32.ge_u (local.get $params_len) (i32.const 4))
      (then (local.set $gain (f32.load (local.get $params)))))
    (local.set $out (call $alloc_impl (local.get $in_len)))
    (local.set $index (i32.const 0))
    (block $done
      (loop $loop
        (br_if $done (i32.ge_u (i32.shl (local.get $index) (i32.const 2)) (local.get $in_len)))
        (f32.store
          (i32.add (local.get $out) (i32.shl (local.get $index) (i32.const 2)))
          (f32.mul
            (f32.load (i32.add (local.get $in) (i32.shl (local.get $index) (i32.const 2))))
            (local.get $gain)))
        (local.set $index (i32.add (local.get $index) (i32.const 1)))
        (br $loop)))
    (i32.store offset=0 (i32.const 0) (i32.const 0))
    (i32.store offset=4 (i32.const 0) (local.get $out))
    (i32.store offset=8 (i32.const 0) (local.get $in_len))
    (i32.store offset=12 (i32.const 0) (local.get $channels))
    (i32.store offset=16 (i32.const 0) (local.get $frames))
    (i32.store offset=20 (i32.const 0) (i32.const 0))
    (i32.store offset=24 (i32.const 0) (i32.const 0))
    (i32.store offset=28 (i32.const 0) (i32.const 0))
    (i32.const 0)))
"#;

/// Audio ABI module that increments a persistent 32-bit counter at state_ptr
/// once per call and adds the new counter value to every input sample. Traces
/// state flags (1), dealloc pointers (2), state length (3), state pointer (4),
/// and old counter (5). params[0] mode: 0 success, 1 non-zero status after
/// mutating state, 2 trap after mutating state.
pub const AUDIO_STATE_WAT: &str = r#"
(module
  (import "env" "ninocut_trace" (func $trace (param i32 i32)))
  (memory (export "memory") 2)
  (global $heap (mut i32) (i32.const 4096))
  (func $alloc_impl (param $len i32) (result i32)
    (local $pointer i32)
    (local.set $pointer (global.get $heap))
    (global.set $heap
      (i32.and
        (i32.add (i32.add (local.get $pointer) (local.get $len)) (i32.const 3))
        (i32.const -4)))
    (local.get $pointer))
  (func (export "alloc") (param $len i32) (result i32)
    (call $alloc_impl (local.get $len)))
  (func (export "dealloc") (param $pointer i32) (param $len i32)
    (call $trace (i32.const 2) (local.get $pointer))
    (i32.store8 (local.get $pointer) (i32.const 0)))
  (func (export "process_audio") (param $ctx i32) (result i32)
    (local $in i32) (local $in_len i32) (local $out i32) (local $index i32)
    (local $channels i32) (local $frames i32)
    (local $params i32) (local $params_len i32) (local $mode i32)
    (local $state_ptr i32) (local $state_len i32) (local $state_flags i32)
    (local $old i32) (local $new i32)
    (local.set $state_flags (i32.load offset=72 (local.get $ctx)))
    (local.set $state_len (i32.load offset=68 (local.get $ctx)))
    (local.set $state_ptr (i32.load offset=64 (local.get $ctx)))
    (call $trace (i32.const 1) (local.get $state_flags))
    (call $trace (i32.const 3) (local.get $state_len))
    (call $trace (i32.const 4) (local.get $state_ptr))
    (local.set $old (i32.const 0))
    (if
      (i32.and
        (i32.ge_u (local.get $state_len) (i32.const 4))
        (i32.ne (local.get $state_ptr) (i32.const 0)))
      (then (local.set $old (i32.load (local.get $state_ptr)))))
    (call $trace (i32.const 5) (local.get $old))
    (local.set $new (i32.add (local.get $old) (i32.const 1)))
    (if
      (i32.and
        (i32.ge_u (local.get $state_len) (i32.const 4))
        (i32.ne (local.get $state_ptr) (i32.const 0)))
      (then (i32.store (local.get $state_ptr) (local.get $new))))
    (local.set $params (i32.load offset=20 (local.get $ctx)))
    (local.set $params_len (i32.load offset=24 (local.get $ctx)))
    (local.set $mode (i32.const 0))
    (if
      (i32.and
        (i32.ge_u (local.get $params_len) (i32.const 1))
        (i32.ne (local.get $params) (i32.const 0)))
      (then (local.set $mode (i32.load8_u (local.get $params)))))
    (if (i32.eq (local.get $mode) (i32.const 1))
      (then
        (i32.store offset=0 (i32.const 0) (i32.const 9))
        (return (i32.const 0))))
    (if (i32.eq (local.get $mode) (i32.const 2))
      (then (unreachable)))
    (local.set $in (i32.load offset=28 (local.get $ctx)))
    (local.set $in_len (i32.load offset=32 (local.get $ctx)))
    (local.set $channels (i32.load offset=12 (local.get $ctx)))
    (local.set $frames (i32.load offset=16 (local.get $ctx)))
    (local.set $out (call $alloc_impl (local.get $in_len)))
    (local.set $index (i32.const 0))
    (block $done
      (loop $loop
        (br_if $done (i32.ge_u (i32.shl (local.get $index) (i32.const 2)) (local.get $in_len)))
        (f32.store
          (i32.add (local.get $out) (i32.shl (local.get $index) (i32.const 2)))
          (f32.add
            (f32.load (i32.add (local.get $in) (i32.shl (local.get $index) (i32.const 2))))
            (f32.convert_i32_u (local.get $new))))
        (local.set $index (i32.add (local.get $index) (i32.const 1)))
        (br $loop)))
    (i32.store offset=0 (i32.const 0) (i32.const 0))
    (i32.store offset=4 (i32.const 0) (local.get $out))
    (i32.store offset=8 (i32.const 0) (local.get $in_len))
    (i32.store offset=12 (i32.const 0) (local.get $channels))
    (i32.store offset=16 (i32.const 0) (local.get $frames))
    (i32.store offset=20 (i32.const 0) (i32.const 0))
    (i32.store offset=24 (i32.const 0) (i32.const 0))
    (i32.store offset=28 (i32.const 0) (i32.const 0))
    (i32.const 0)))
"#;

/// Audio ABI module that swaps the two channels of every stereo frame.
pub const AUDIO_SWAP_WAT: &str = r#"
(module
  (memory (export "memory") 2)
  (global $heap (mut i32) (i32.const 1024))
  (func $alloc_impl (param $len i32) (result i32)
    (local $pointer i32)
    (local.set $pointer (global.get $heap))
    (global.set $heap
      (i32.and
        (i32.add (i32.add (local.get $pointer) (local.get $len)) (i32.const 3))
        (i32.const -4)))
    (local.get $pointer))
  (func (export "alloc") (param $len i32) (result i32)
    (call $alloc_impl (local.get $len)))
  (func (export "dealloc") (param i32) (param i32))
  (func (export "process_audio") (param $ctx i32) (result i32)
    (local $in i32) (local $in_len i32) (local $out i32) (local $index i32)
    (local $channels i32) (local $frames i32)
    (local.set $in (i32.load offset=28 (local.get $ctx)))
    (local.set $in_len (i32.load offset=32 (local.get $ctx)))
    (local.set $channels (i32.load offset=12 (local.get $ctx)))
    (local.set $frames (i32.load offset=16 (local.get $ctx)))
    (local.set $out (call $alloc_impl (local.get $in_len)))
    (local.set $index (i32.const 0))
    (block $done
      (loop $loop
        (br_if $done (i32.ge_u (local.get $index) (local.get $frames)))
        (f32.store
          (i32.add (local.get $out) (i32.shl (i32.mul (local.get $index) (i32.const 2)) (i32.const 2)))
          (f32.load (i32.add (local.get $in) (i32.add (i32.shl (i32.mul (local.get $index) (i32.const 2)) (i32.const 2)) (i32.const 4)))))
        (f32.store
          (i32.add (local.get $out) (i32.add (i32.shl (i32.mul (local.get $index) (i32.const 2)) (i32.const 2)) (i32.const 4)))
          (f32.load (i32.add (local.get $in) (i32.shl (i32.mul (local.get $index) (i32.const 2)) (i32.const 2)))))
        (local.set $index (i32.add (local.get $index) (i32.const 1)))
        (br $loop)))
    (i32.store offset=0 (i32.const 0) (i32.const 0))
    (i32.store offset=4 (i32.const 0) (local.get $out))
    (i32.store offset=8 (i32.const 0) (local.get $in_len))
    (i32.store offset=12 (i32.const 0) (local.get $channels))
    (i32.store offset=16 (i32.const 0) (local.get $frames))
    (i32.store offset=20 (i32.const 0) (i32.const 0))
    (i32.store offset=24 (i32.const 0) (i32.const 0))
    (i32.store offset=28 (i32.const 0) (i32.const 0))
    (i32.const 0)))
"#;

/// Audio ABI module that traces every dealloc pointer and zeroes the freed
/// byte, copying input bytes to output before deallocation.
pub const AUDIO_TRACE_WAT: &str = r#"
(module
  (import "env" "ninocut_trace" (func $trace (param i32 i32)))
  (memory (export "memory") 2)
  (global $heap (mut i32) (i32.const 1024))
  (func $alloc_impl (param $len i32) (result i32)
    (local $pointer i32)
    (local.set $pointer (global.get $heap))
    (global.set $heap
      (i32.and
        (i32.add (i32.add (local.get $pointer) (local.get $len)) (i32.const 3))
        (i32.const -4)))
    (local.get $pointer))
  (func (export "alloc") (param $len i32) (result i32)
    (call $alloc_impl (local.get $len)))
  (func (export "dealloc") (param $pointer i32) (param $len i32)
    (call $trace (i32.const 2) (local.get $pointer))
    (i32.store8 (local.get $pointer) (i32.const 0)))
  (func (export "process_audio") (param $ctx i32) (result i32)
    (local $in i32) (local $in_len i32) (local $out i32) (local $index i32)
    (local $channels i32) (local $frames i32)
    (local.set $in (i32.load offset=28 (local.get $ctx)))
    (local.set $in_len (i32.load offset=32 (local.get $ctx)))
    (local.set $channels (i32.load offset=12 (local.get $ctx)))
    (local.set $frames (i32.load offset=16 (local.get $ctx)))
    (local.set $out (call $alloc_impl (local.get $in_len)))
    (local.set $index (i32.const 0))
    (block $done
      (loop $loop
        (br_if $done (i32.ge_u (local.get $index) (local.get $in_len)))
        (i32.store8
          (i32.add (local.get $out) (local.get $index))
          (i32.load8_u (i32.add (local.get $in) (local.get $index))))
        (local.set $index (i32.add (local.get $index) (i32.const 1)))
        (br $loop)))
    (i32.store offset=0 (i32.const 0) (i32.const 0))
    (i32.store offset=4 (i32.const 0) (local.get $out))
    (i32.store offset=8 (i32.const 0) (local.get $in_len))
    (i32.store offset=12 (i32.const 0) (local.get $channels))
    (i32.store offset=16 (i32.const 0) (local.get $frames))
    (i32.store offset=20 (i32.const 0) (i32.const 0))
    (i32.store offset=24 (i32.const 0) (i32.const 0))
    (i32.store offset=28 (i32.const 0) (i32.const 0))
    (i32.const 0)))
"#;

/// Audio ABI module controlled by params[0]: 0 copies input, 1 wrong channels,
/// 2 wrong frames, 3 wrong length, 4 wrong format, 5 non-finite output,
/// 6 non-zero guest status.
pub const AUDIO_DESCRIPTOR_WAT: &str = r#"
(module
  (memory (export "memory") 2)
  (global $heap (mut i32) (i32.const 1024))
  (func $alloc_impl (param $len i32) (result i32)
    (local $pointer i32)
    (local.set $pointer (global.get $heap))
    (global.set $heap
      (i32.and
        (i32.add (i32.add (local.get $pointer) (local.get $len)) (i32.const 3))
        (i32.const -4)))
    (local.get $pointer))
  (func (export "alloc") (param $len i32) (result i32)
    (call $alloc_impl (local.get $len)))
  (func (export "dealloc") (param i32) (param i32))
  (func (export "process_audio") (param $ctx i32) (result i32)
    (local $in i32) (local $in_len i32) (local $out i32) (local $index i32)
    (local $channels i32) (local $frames i32) (local $params i32)
    (local $params_len i32) (local $mode i32)
    (local.set $in (i32.load offset=28 (local.get $ctx)))
    (local.set $in_len (i32.load offset=32 (local.get $ctx)))
    (local.set $channels (i32.load offset=12 (local.get $ctx)))
    (local.set $frames (i32.load offset=16 (local.get $ctx)))
    (local.set $params (i32.load offset=20 (local.get $ctx)))
    (local.set $params_len (i32.load offset=24 (local.get $ctx)))
    (local.set $mode (i32.const 0))
    (if (i32.ge_u (local.get $params_len) (i32.const 1))
      (then (local.set $mode (i32.load8_u (local.get $params)))))
    (local.set $out (call $alloc_impl (local.get $in_len)))
    (local.set $index (i32.const 0))
    (block $done
      (loop $loop
        (br_if $done (i32.ge_u (local.get $index) (local.get $in_len)))
        (i32.store8
          (i32.add (local.get $out) (local.get $index))
          (i32.load8_u (i32.add (local.get $in) (local.get $index))))
        (local.set $index (i32.add (local.get $index) (i32.const 1)))
        (br $loop)))
    (if (i32.eq (local.get $mode) (i32.const 5))
      (then (i32.store (local.get $out) (i32.const 0x7fc00000))))
    (i32.store offset=0 (i32.const 0)
      (if (result i32) (i32.eq (local.get $mode) (i32.const 6))
        (then (i32.const 9)) (else (i32.const 0))))
    (i32.store offset=4 (i32.const 0) (local.get $out))
    (i32.store offset=8 (i32.const 0)
      (if (result i32) (i32.eq (local.get $mode) (i32.const 3))
        (then (i32.sub (local.get $in_len) (i32.const 4))) (else (local.get $in_len))))
    (i32.store offset=12 (i32.const 0)
      (if (result i32) (i32.eq (local.get $mode) (i32.const 1))
        (then (i32.const 1)) (else (local.get $channels))))
    (i32.store offset=16 (i32.const 0)
      (if (result i32) (i32.eq (local.get $mode) (i32.const 2))
        (then (i32.sub (local.get $frames) (i32.const 1))) (else (local.get $frames))))
    (i32.store offset=20 (i32.const 0)
      (if (result i32) (i32.eq (local.get $mode) (i32.const 4))
        (then (i32.const 1)) (else (i32.const 0))))
    (i32.store offset=24 (i32.const 0) (i32.const 0))
    (i32.store offset=28 (i32.const 0) (i32.const 0))
    (i32.const 0)))
"#;

/// Audio ABI module whose process_audio traps immediately.
pub const AUDIO_TRAPPING_WAT: &str = r#"
(module
  (memory (export "memory") 2)
  (global $heap (mut i32) (i32.const 1024))
  (func (export "alloc") (param $len i32) (result i32)
    (local $pointer i32)
    (local.set $pointer (global.get $heap))
    (global.set $heap (i32.add (i32.add (local.get $pointer) (local.get $len)) (i32.const 3)))
    (local.get $pointer))
  (func (export "dealloc") (param i32) (param i32))
  (func (export "process_audio") (param $ctx i32) (result i32)
    (unreachable)))
"#;

/// Audio ABI module whose process_audio loops forever.
pub const AUDIO_LOOPING_WAT: &str = r#"
(module
  (memory (export "memory") 2)
  (global $heap (mut i32) (i32.const 1024))
  (func (export "alloc") (param $len i32) (result i32)
    (local $pointer i32)
    (local.set $pointer (global.get $heap))
    (global.set $heap (i32.add (i32.add (local.get $pointer) (local.get $len)) (i32.const 3)))
    (local.get $pointer))
  (func (export "dealloc") (param i32) (param i32))
  (func (export "process_audio") (param $ctx i32) (result i32)
    (loop $forever (br $forever))
    (i32.const 0)))
"#;

/// Audio ABI module that burns a fixed deterministic amount of fuel in a
/// 5,000-iteration loop and then copies interleaved f32 input to output.
pub const AUDIO_FINITE_LOOP_WAT: &str = r#"
(module
  (memory (export "memory") 2)
  (global $heap (mut i32) (i32.const 1024))
  (func $alloc_impl (param $len i32) (result i32)
    (local $pointer i32)
    (local.set $pointer (global.get $heap))
    (global.set $heap
      (i32.and
        (i32.add (i32.add (local.get $pointer) (local.get $len)) (i32.const 3))
        (i32.const -4)))
    (local.get $pointer))
  (func (export "alloc") (param $len i32) (result i32)
    (call $alloc_impl (local.get $len)))
  (func (export "dealloc") (param $pointer i32) (param $len i32))
  (func (export "process_audio") (param $ctx i32) (result i32)
    (local $in i32) (local $in_len i32) (local $out i32) (local $index i32)
    (local $channels i32) (local $frames i32) (local $count i32)
    (local.set $in (i32.load offset=28 (local.get $ctx)))
    (local.set $in_len (i32.load offset=32 (local.get $ctx)))
    (local.set $channels (i32.load offset=12 (local.get $ctx)))
    (local.set $frames (i32.load offset=16 (local.get $ctx)))
    (local.set $count (i32.const 0))
    (block $burn_done
      (loop $burn
        (br_if $burn_done (i32.ge_u (local.get $count) (i32.const 5000)))
        (local.set $count (i32.add (local.get $count) (i32.const 1)))
        (br $burn)))
    (local.set $out (call $alloc_impl (local.get $in_len)))
    (local.set $index (i32.const 0))
    (block $done
      (loop $loop
        (br_if $done (i32.ge_u (i32.shl (local.get $index) (i32.const 2)) (local.get $in_len)))
        (f32.store
          (i32.add (local.get $out) (i32.shl (local.get $index) (i32.const 2)))
          (f32.load (i32.add (local.get $in) (i32.shl (local.get $index) (i32.const 2)))))
        (local.set $index (i32.add (local.get $index) (i32.const 1)))
        (br $loop)))
    (i32.store offset=0 (i32.const 0) (i32.const 0))
    (i32.store offset=4 (i32.const 0) (local.get $out))
    (i32.store offset=8 (i32.const 0) (local.get $in_len))
    (i32.store offset=12 (i32.const 0) (local.get $channels))
    (i32.store offset=16 (i32.const 0) (local.get $frames))
    (i32.store offset=20 (i32.const 0) (i32.const 0))
    (i32.store offset=24 (i32.const 0) (i32.const 0))
    (i32.store offset=28 (i32.const 0) (i32.const 0))
    (i32.const 0)))
"#;

/// Builds v3 audio metadata with optional params and no inputs/output/presets.
pub fn v3_audio_manifest(id: &str, params: Vec<EffectParam>) -> PluginManifest {
    let mut manifest = v3_manifest(id, params);
    manifest.effect.media = ninocut_plugins::manifest::EffectMedia::Audio;
    manifest
}

/// Builds v3 metadata with optional params and no skills/inputs/output.
pub fn v3_manifest(id: &str, params: Vec<EffectParam>) -> PluginManifest {
    let mut manifest = effect_manifest(id, params);
    manifest.schema = ninocut_plugins::manifest::PLUGIN_SCHEMA_V3.to_string();
    manifest
}

/// Builds effect-only metadata with optional params.
pub fn effect_manifest(id: &str, params: Vec<EffectParam>) -> PluginManifest {
    PluginManifest {
        schema: PLUGIN_SCHEMA.to_string(),
        id: id.to_string(),
        name: format!("Test plugin {id}"),
        plugin_type: "effect".to_string(),
        description: "Integration fixture".to_string(),
        author: "NinoCut tests".to_string(),
        license: "MIT".to_string(),
        skills: Vec::new(),
        effect: EffectMetadata {
            name: "Test Effect".to_string(),
            description: "Integration fixture effect".to_string(),
            media: ninocut_plugins::manifest::EffectMedia::Image,
            state_bytes: 0,
            fuel_limit: None,
            params,
            inputs: Vec::new(),
            output: None,
            presets: Vec::new(),
        },
    }
}

/// Builds one float parameter.
pub fn float_param(name: &str, default: f32, min: Option<f32>, max: Option<f32>) -> EffectParam {
    EffectParam {
        name: name.to_string(),
        param_type: "float".to_string(),
        default: serde_json::json!(default),
        min,
        max,
        description: String::new(),
        label: None,
        group: None,
        unit: None,
        ui: None,
        options: Vec::new(),
        animatable: true,
    }
}

/// Writes a local plugin source directory with `marketplace.json` and
/// `plugin.wasm`.
pub fn plugin_source(
    root: &std::path::Path,
    manifest: &PluginManifest,
    wasm: &[u8],
    readme: Option<&str>,
) -> PathBuf {
    let source = root.join("source");
    fs::create_dir_all(&source).expect("create plugin source");
    fs::write(source.join("plugin.wasm"), wasm).expect("write plugin.wasm");
    if let Some(readme) = readme {
        fs::write(source.join("README.md"), readme).expect("write README.md");
    }
    fs::write(
        source.join("marketplace.json"),
        serde_json::to_string_pretty(manifest).expect("serialize metadata"),
    )
    .expect("write marketplace.json");
    source
}

/// Creates a directory symbolic link (Unix) or junction (Windows) for
/// containment tests. Returns false when the platform refuses link creation.
#[cfg(unix)]
pub fn try_link_dir(target: &std::path::Path, link: &std::path::Path) -> bool {
    std::os::unix::fs::symlink(target, link).is_ok()
}

#[cfg(windows)]
pub fn try_link_dir(target: &std::path::Path, link: &std::path::Path) -> bool {
    std::process::Command::new("cmd")
        .arg("/C")
        .arg("mklink")
        .arg("/J")
        .arg(link)
        .arg(target)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .map(|status| status.success())
        .unwrap_or(false)
}

#[cfg(not(any(unix, windows)))]
pub fn try_link_dir(_target: &std::path::Path, _link: &std::path::Path) -> bool {
    false
}

/// Removes a directory link created by [`try_link_dir`] without following it.
#[cfg(unix)]
pub fn remove_dir_link(link: &std::path::Path) {
    let _ = std::fs::remove_file(link);
}

#[cfg(windows)]
pub fn remove_dir_link(link: &std::path::Path) {
    let _ = std::fs::remove_dir(link);
}

#[cfg(not(any(unix, windows)))]
pub fn remove_dir_link(_link: &std::path::Path) {}

/// An installed plugin plus its temporary root; dropping it removes the files.
pub struct Fixture {
    pub root: PathBuf,
    pub registry: PluginRegistry,
    pub plugin: InstalledPlugin,
}

impl Fixture {
    /// Disables or enables the plugin and refreshes the cached installation.
    pub fn set_enabled(&mut self, enabled: bool) {
        self.plugin = self
            .registry
            .set_enabled(&self.plugin.manifest.id, enabled)
            .expect("update plugin enable state");
    }

    /// Appends a byte to the installed payload, invalidating its checksum.
    pub fn tamper_payload(&mut self) {
        let path = self.plugin.wasm_path();
        let mut bytes = fs::read(&path).expect("read installed payload");
        bytes.push(b'\n');
        fs::write(&path, bytes).expect("write tampered payload");
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

/// Creates, installs, and enables a plugin fixture from WAT.
pub fn fixture(label: &str, id: &str, wat: &str) -> Fixture {
    fixture_with_manifest(label, effect_manifest(id, Vec::new()), wat)
}

/// Creates, installs, and enables a plugin fixture with explicit metadata.
pub fn fixture_with_manifest(label: &str, manifest: PluginManifest, wat: &str) -> Fixture {
    let root = temp_root(label);
    let wasm = compile_wat(wat);
    let source = plugin_source(&root, &manifest, &wasm, None);
    let registry = PluginRegistry::new(root.join("registry")).expect("create registry");
    let plugin = registry
        .install_local(&source, Some("1.0.0"))
        .expect("install plugin");
    Fixture {
        root,
        registry,
        plugin,
    }
}

/// Minimal HTTP response used by [`MockServer`].
#[derive(Debug, Clone)]
pub struct MockResponse {
    pub status: u16,
    pub body: Vec<u8>,
    pub content_type: String,
    pub declared_content_length: Option<u64>,
}

impl MockResponse {
    pub fn ok_json(body: impl Into<Vec<u8>>) -> Self {
        Self {
            status: 200,
            body: body.into(),
            content_type: "application/json".to_string(),
            declared_content_length: None,
        }
    }

    pub fn ok_bytes(body: impl Into<Vec<u8>>) -> Self {
        Self {
            status: 200,
            body: body.into(),
            content_type: "application/octet-stream".to_string(),
            declared_content_length: None,
        }
    }

    pub fn not_found() -> Self {
        Self {
            status: 404,
            body: b"not found".to_vec(),
            content_type: "text/plain".to_string(),
            declared_content_length: None,
        }
    }
}

/// Loopback HTTP server for deterministic marketplace client tests.
pub struct MockServer {
    addr: SocketAddr,
    shutdown: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
    requests: Arc<Mutex<Vec<String>>>,
}

impl MockServer {
    pub fn start<F>(handler: F) -> Self
    where
        F: Fn(&str) -> MockResponse + Send + Sync + 'static,
    {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind mock HTTP server");
        listener
            .set_nonblocking(true)
            .expect("set nonblocking mock server");
        let addr = listener.local_addr().expect("mock server address");
        let shutdown = Arc::new(AtomicBool::new(false));
        let requests = Arc::new(Mutex::new(Vec::new()));
        let thread_shutdown = Arc::clone(&shutdown);
        let thread_requests = Arc::clone(&requests);
        let handler = Arc::new(handler);
        let handle = thread::spawn(move || {
            while !thread_shutdown.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        // Accepted sockets can inherit nonblocking mode on Windows;
                        // always switch the connection to blocking reads with a timeout.
                        let _ = stream.set_nonblocking(false);
                        let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
                        let mut buffer = Vec::new();
                        let mut chunk = [0u8; 1024];
                        loop {
                            match stream.read(&mut chunk) {
                                Ok(0) => break,
                                Ok(count) => {
                                    buffer.extend_from_slice(&chunk[..count]);
                                    if buffer.windows(4).any(|window| window == b"\r\n\r\n") {
                                        break;
                                    }
                                    if buffer.len() > 64 * 1024 {
                                        break;
                                    }
                                }
                                Err(error)
                                    if error.kind() == std::io::ErrorKind::Interrupted
                                        || error.kind() == std::io::ErrorKind::WouldBlock =>
                                {
                                    continue;
                                }
                                Err(_) => break,
                            }
                        }
                        let text = String::from_utf8_lossy(&buffer);
                        let request_line = text.lines().next().unwrap_or("");
                        let mut parts = request_line.split_whitespace();
                        let method = parts.next().unwrap_or("GET").to_string();
                        let target = parts.next().unwrap_or("/").to_string();
                        thread_requests
                            .lock()
                            .expect("request log")
                            .push(format!("{method} {target}"));
                        let response = handler(&target);
                        let reason = match response.status {
                            200 => "OK",
                            404 => "Not Found",
                            500 => "Internal Server Error",
                            _ => "Status",
                        };
                        let length = response
                            .declared_content_length
                            .unwrap_or(response.body.len() as u64);
                        let head = format!(
                            "HTTP/1.1 {} {}\r\nContent-Type: {}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            response.status, reason, response.content_type, length
                        );
                        let _ = stream.set_nodelay(true);
                        let _ = stream.write_all(head.as_bytes());
                        let _ = stream.write_all(&response.body);
                        let _ = stream.flush();
                        let _ = stream.shutdown(std::net::Shutdown::Write);
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(5));
                    }
                    Err(_) => break,
                }
            }
        });
        Self {
            addr,
            shutdown,
            handle: Some(handle),
            requests,
        }
    }

    pub fn base_url(&self) -> String {
        format!("http://{}", self.addr)
    }

    pub fn url(&self, path: &str) -> String {
        format!("http://{}{}", self.addr, path)
    }

    pub fn requests(&self) -> Vec<String> {
        self.requests.lock().expect("request log").clone()
    }
}

impl Drop for MockServer {
    fn drop(&mut self) {
        self.shutdown.store(true, Ordering::Relaxed);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

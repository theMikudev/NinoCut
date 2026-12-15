//! Embedded deterministic JavaScript runtime for NinoCut (milestone M5).
//!
//! The runtime embeds [Boa](https://github.com/boa-dev/boa), a pure-Rust
//! ECMAScript engine, and exposes a deliberately small host surface. Scripts
//! never receive ambient authority: there is no network, filesystem, process,
//! module loader, or native addon access. Everything visible to a script is
//! created by this crate.
//!
//! # Determinism
//!
//! - Virtual time is an integer millisecond clock owned by the runtime. It only
//!   moves through [`JsRuntime::advance_by`], [`JsRuntime::advance_to`], and
//!   [`JsRuntime::run_next_frame`].
//! - `setTimeout`, `setInterval`, and `requestAnimationFrame` are backed by
//!   explicit queues ordered by `(due_ms, registration_sequence)`.
//! - `Math.random` and `ninocut.random` use a seeded generator, not a system
//!   random source. `Date.now`, `new Date()`, and `performance.now` read the
//!   virtual clock.
//! - Console output is captured, never written to stdout. No wall clock,
//!   locale, environment variable, or network is read by script-visible code.
//! - Promise jobs run through a bounded FIFO queue; an endless microtask chain
//!   returns [`BudgetResource::Jobs`] instead of hanging.
//! - Boa is built with an idle module loader, so dynamic `import()` is rejected
//!   without touching the filesystem.
//!
//! # Host model
//!
//! [`JsHost`] supplies a deterministic document snapshot and receives ordered
//! mutations. The runtime keeps a JavaScript mirror of the snapshot so
//! synchronous reads (`textContent`, `getAttribute`, `querySelector`) are
//! consistent before operations are applied. After each script, callback, or
//! event, collected operations are drained in order and applied to the host.
//! [`MemoryHost`] is a ready-made in-memory implementation for tests.
//!
//! # Documented JavaScript and DOM subset
//!
//! - ECMAScript as implemented by Boa 0.20 (no host extensions). `eval` and
//!   `Function` remain available but stay inside the same sandbox.
//! - Globals: `globalThis`, `window`, `document`, `console`, `ninocut`,
//!   `Event`, `CustomEvent`, `performance`, timers, `setTimeout`/`setInterval`,
//!   `requestAnimationFrame`.
//! - `ninocut.version`, `ninocut.now()`, `ninocut.random()`, and
//!   `ninocut.requestRedraw()` are the documented host API.
//! - Elements: `id`, `className`, `classList`, `style`, `tagName`, `localName`,
//!   `nodeName`, `textContent`, `innerText`, `parentElement`, `children`,
//!   `childNodes`, `firstElementChild`, `getAttribute`, `setAttribute`,
//!   `removeAttribute`, `hasAttribute`, `toggleAttribute`, `matches`,
//!   `addEventListener`, `removeEventListener`, `dispatchEvent`, and `on<type>`
//!   inline handlers for common event types.
//! - `style` supports property access, `setProperty`, `removeProperty`,
//!   `getPropertyValue`, and `cssText`.
//! - `document` supports `getElementById`, `querySelector`, `querySelectorAll`,
//!   `getElementsByClassName`, `getElementsByTagName`, `documentElement`,
//!   `body`, `head`, `addEventListener`, `removeEventListener`, and
//!   `dispatchEvent`. `querySelectorAll` returns a static array, not a live
//!   `NodeList`.
//! - Selectors: `*`, `tag`, `#id`, `.class`, `[attr]`, `[attr=value]`,
//!   compound selectors, comma groups, and descendant combinators. Other
//!   combinators and pseudo-classes are rejected, not silently ignored.
//!
//! # Deliberate limitations
//!
//! - No modules, dynamic `import()`, `fetch`, `XMLHttpRequest`, WebSocket,
//!   storage, cookies, workers, canvas, or DOM creation. The host owns the
//!   document; scripts mutate existing elements only. `Atomics`,
//!   `SharedArrayBuffer`, `WeakRef`, `FinalizationRegistry`, `WebAssembly`,
//!   and `Intl` are removed.
//! - No CSS cascade, computed styles, layout, or `getBoundingClientRect`.
//!   `innerHTML` and HTML parsing are not implemented.
//! - Events do not bubble; listeners attach to one target. Script-dispatched
//!   events stay JavaScript-local; events dispatched from Rust reach the host.
//! - `new Date()` is deterministic for the timestamp and recovers to the
//!   virtual-clock constructor through `Date.prototype.constructor`, but
//!   locale and system time zone formatting still come from the platform. Do
//!   not use formatted dates for render determinism.
//! - [`JsConfig::wall_time_budget_ms`] is an optional post-evaluation guard.
//!   Boa exposes loop, recursion, and stack limits rather than preemptive
//!   interruption, so a script cannot be killed mid-instruction. Infinite
//!   loops, recursion, and endless promise chains are stopped by deterministic
//!   budgets and reported as [`JsError::BudgetExceeded`]. Pathological regular
//!   expressions or a single enormous allocation can still consume host
//!   resources before a post-hoc wall-time check runs.
//! - `JsRuntime` is single-threaded and not `Send`; create one runtime per
//!   thread. Multiple instances never share globals, seeds, timers, or hosts.

#![forbid(unsafe_code)]

pub mod config;
pub mod error;
pub mod host;
pub mod runtime;
mod jobs;
mod timers;

pub use config::{DEFAULT_FRAME_INTERVAL_MS, JsConfig, ResourceLimits};
pub use error::{BudgetResource, HostError, HostErrorCode, JsError, JsErrorCode};
pub use host::{
    HostEvent, HostNode, HostSnapshot, JsHost, MemoryHost, MemoryNode, NodeId,
};
pub use runtime::{
    ChangeSet, ConsoleEntry, ConsoleLevel, EventReport, JsRuntime, PumpReport, ScriptResult,
};
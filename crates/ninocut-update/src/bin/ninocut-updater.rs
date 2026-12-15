//! Separate updater helper. It waits for the engine to exit, swaps the staged
//! version, updates `current.json`, relaunches the engine, and rolls back when
//! the new engine cannot start.
//!
//! The engine never replaces itself in place: this process does the swap.

fn main() {
    std::process::exit(ninocut_update::helper::main_entry(
        std::env::args_os().skip(1),
    ));
}

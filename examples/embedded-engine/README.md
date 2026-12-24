# Embed Grimoire v2 in a Rust host

This standalone Cargo project uses only the public engine API. It checks the
result of each session operation.
It does not write project files or generated CSS. It prints a CSS sample and
`PASS` lines after checking each workflow.

From the repository checkout, with its pinned Rust 1.100.1:

```bash
cargo run --manifest-path examples/embedded-engine/Cargo.toml --release --locked
# The same caller with analyzer enabled:
cargo run --manifest-path examples/embedded-engine/Cargo.toml --release --locked --features analyzer
# A separate public API regression check for invalid settings and recovery:
cargo test --manifest-path examples/embedded-engine/Cargo.toml --release --locked --test settings_recovery
```

The default caller disables the engine's default features. Its own workspace and
lock keep this an external Cargo consumer. It adds no registry dependency beyond
the engine dependency closure. The manifest aliases package `grimoire_css` as
crate `grimoire_css_lib`. `publish = false` prevents publishing this example.

The program demonstrates:

- `BuildSession::open_in_memory`, `build`, `apply` and `close`.
- A parameterized Scroll: body `width:$`, invoked as `card:$wide`. Here `:$` in
  the Scroll body is an argument placeholder; the argument `$wide` refers to
  the project's theme variable. A bare `card` would lack the required argument.
- Full `MemorySettings` replacement, while retaining the Scroll definitions.
- Edit/delete/recreate with monotonically increasing document versions.
  The initial source address is `memory:0/0`; close retains its version tombstone.
  An application with arbitrary file names needs its own mapping to these slots.
- Structured source errors, a token quota error, explicit recovery and queued
  cancellation from another thread. It does not promise interruption inside the
  synchronous optimizer or a cancellation deadline.
- The integration test rejects invalid Browserslist settings, verifies that a
  later no-op still reports the invalid pending state, and explicitly repairs it.
- An immutable old output after its session closes.
- Two worker-owned sessions with identical core names and different themes.
  A barrier keeps both owners live before processing. They perform 24 transitions
  with independent literal CSS and fresh one-shot equivalence checks.
- Four-root admission, a typed refusal for a fifth root and slot release on close.

`browserslist_content: None` supplies no browser targets. Use
`Some("defaults".into())` to request Browserslist defaults explicitly. The first
CSS assertion is prefix-sensitive and detects the old session fallback.

Errors can leave inputs dirty while the last successful result remains valid.
The example explicitly repairs the document with a newer version. It does not
promise rollback of every input in a multi-change batch. Keep accepted host state
separate from pending edits in a real integration.

The example uses a local path dependency and keeps its own Cargo lockfile.
Its sessions share the process limit of four roots. Closing a session frees
a slot for the next caller. The example uses no disk cache.

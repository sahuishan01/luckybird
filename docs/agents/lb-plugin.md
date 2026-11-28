# lb-plugin agent

## Mission
The plugin interface. Plugins are separate repositories that build a shared library; the editor installs them on request and loads them at runtime.

## Pieces
- `runtime.rs`: the `Plugin` trait, `PluginApi` (keys, commands, events) and `PluginRuntime`.
- `panel.rs`: `Key`, `Context`, `HostAction`, `Panel`, `Tab`, `Layout`. Plugins never touch editor state; they return `HostAction`s.
- `abi.rs`: the C interface (JSON in, JSON out). **Bump `ABI_VERSION` on any incompatible change to the symbols or message types**, then release new plugin builds and update `catalog.rs`.
- `export.rs`: `export_plugin!` for plugin crates. Panics are caught at the boundary.
- `host.rs` (feature `host`): `LoadedPlugin`, used only by the editor.

## Rules
- `lb-plugin` must not depend on `lb-tui` or `lb-app`.
- Only catalog entries with a pinned version and SHA-256 are installed or loaded. There is no sandbox.
- `layout` runs every frame and crosses the boundary as JSON: plugins cache anything that needs IO.
- Event handlers (`on_event`) work only in-process; they do not cross the C interface.
- Library-crate lint rules from CORE.md apply.

## Releasing a plugin
Tag the plugin repo (`vX.Y.Z`); its workflow publishes libraries and `.sha256` files. Add the version and checksums to `crates/lb-app/src/catalog.rs`.

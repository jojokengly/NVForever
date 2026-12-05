# Bundled code-mod script host

This standalone Rust guest embeds Piccolo 0.3.3 and uses the API 0.1 Rust SDK.
The host embeds the checked-in component. NVForever builders and Lua
mod authors can use it without building this guest.

From the NVForever source root, rebuild the component with stable Rust
and the `wasm32-wasip2` target installed.

```sh
cargo build --manifest-path guests/codemod-script-host/Cargo.toml --locked --target wasm32-wasip2 --release
cp guests/codemod-script-host/target/wasm32-wasip2/release/nvforever_script_host.wasm crates/fnv-codemod/assets/script_host.wasm
```

If `CARGO_TARGET_DIR` is set, copy the component from
`$CARGO_TARGET_DIR/wasm32-wasip2/release/`. The host supplies each mod's
scripts through the private `prepare-scripts` export. That export compiles
scripts in the Wasmtime store before `init` runs them. The runtime keeps
all Lua execution inside the component's instance memory and fuel limits.

See [Piccolo](https://github.com/kyren/piccolo) for the interpreter source.

The [bundled component notices](../../crates/fnv-codemod/assets/SCRIPT-HOST-NOTICES.md)
accompany that artifact.

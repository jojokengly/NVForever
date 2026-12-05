# Bundled code-mod script host (API 0.2)

This standalone Rust guest embeds Piccolo 0.3.3 and uses `nvforever-codemod::v02`
(`nvforever:api/rust-sdk-v02@0.2.0`). The host embeds the checked-in component for
`runtime = "script-host"` manifests declaring `api = "0.2"`, while `api = "0.1"`
manifests continue to use the frozen `assets/script_host.wasm` built from
`guests/codemod-script-host/`.

The 0.1 Lua bindings (`api.rs`) and payload adapters (`payload.rs`) are compiled
directly from the frozen `guests/codemod-script-host/src/` sources; `src/api_v02.rs`
adds the 0.2 `mod_scope` bindings with opaque handle userdata and structured
`nil, { code, message }` error returns.

From the NVForever source root, rebuild the component with stable Rust and the
`wasm32-wasip2` target installed:

```sh
cargo build --manifest-path crates/fnv-codemod/script-host-v02/Cargo.toml --locked --target wasm32-wasip2 --release
cp crates/fnv-codemod/script-host-v02/target/wasm32-wasip2/release/nvforever_script_host_v02.wasm crates/fnv-codemod/assets/script_host_v02.wasm
```

If `CARGO_TARGET_DIR` is set, copy the component from
`$CARGO_TARGET_DIR/wasm32-wasip2/release/nvforever_script_host_v02.wasm`.

See [bundled component notices](../assets/SCRIPT-HOST-NOTICES.md) for the linked
dependency notices shared with the 0.1 script host.

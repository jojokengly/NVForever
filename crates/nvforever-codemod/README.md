# NVForever Code Mod SDK

Rust guest API for NVForever code mods targeting `wasm32-wasip2`.

- **API `0.1` (`api = "0.1"`):** Define a `CodeMod`, implement the callbacks you
  use, and call `export_codemod!(YourType)` once from a library with
  `crate-type = ["cdylib"]`.
- **API `0.2` (unstable, `api = "0.2"`):** Use `nvforever_codemod::v02`: implement
  `v02::CodeModV02`, call `export_codemod_v02!(YourType)`, and use the
  `v02::mod_scope` / `v02::modifier_types` helpers (`BlendMode`, `LayerSpec`,
  `HandleKind`, `OwnedHandle`, `clear_layer`, `release_handle`) alongside the
  shared `0.1` modules (`events`, `hooks`, `script`, `storage`, etc.).
- **API `0.3.1` (`api = "0.3.1"`):** Enable `features = ["v031"]` on the SDK dependency,
  implement `v031::CodeModV031` and call `export_codemod_v031!(YourType)`. Leave
  this feature off in older guests so they do not import the 0.3.1 interfaces.
- **API `0.4` (`api = "0.4"`):** Enable `features = ["v04"]`, implement
  `v04::CodeModV04` and call `export_codemod_v04!(YourType)`.
- **API `0.5` (`api = "0.5"`):** Enable `features = ["v05"]` (which enables
  `v04`), implement `v05::CodeModV04` (alias of the `0.4` lifecycle trait), call
  `export_codemod_v04!(YourType)`, and use `v05::scene` alongside
  `nvforever_codemod::jobs` (automatically ticked on `Event::Tick` and cleared on
  `on_shutdown` by `export_codemod_v04!`). Leave `v05` off in older guests so
  they do not import `nvforever:api@0.5.0`.
- **API `0.6`**. Enable `features = ["v06"]` to use `v06::equipment` alongside the scene and job APIs. See the [equipment guide](../../docs/codemods/api-0.6.md).
- **API stability:** APIs `0.2`, `0.3`, `0.3.1`, `0.4`, `0.5` and `0.6` are unstable
  until a named release freezes them; expect breaking changes between releases.
  API `0.1` is the frozen compatibility surface.

Compile with stable Rust for `wasm32-wasip2`. The data types, layer validators,
cooperative job scheduler, and hook codecs also work in native tests.

See the [Rust authoring guide](https://github.com/LootJunkieAzza/NVForever/blob/main/docs/codemods/rust-sdk.md),
[API 0.5 guide](https://github.com/LootJunkieAzza/NVForever/blob/main/docs/codemods/api-0.5.md),
and [Code Mods 0.2 design](https://github.com/LootJunkieAzza/NVForever/blob/main/docs/design/code-mods-0.2.md).

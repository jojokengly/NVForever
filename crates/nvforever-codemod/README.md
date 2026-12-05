# NVForever Code Mod SDK

Rust guest API for NVForever code mods using `api = "0.1"`. Define a
`CodeMod`, implement the callbacks you use, and call
`export_codemod!(YourType)` once from a library with
`crate-type = ["cdylib"]`. Compile it with stable Rust for
`wasm32-wasip2`. The data types and hook codecs also work in native tests.

See the [Rust authoring guide](https://github.com/jojokengly/NVForever/blob/main/docs/codemods/rust-sdk.md).

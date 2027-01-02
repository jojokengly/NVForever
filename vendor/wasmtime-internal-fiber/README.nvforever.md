# wasmtime-internal-fiber 51.0.2

Both workspaces use this copy of the crates.io package (Apache-2.0 WITH LLVM-exception,
archive SHA-256 `98e4b3044447d281eee7c7525622b8ab0c8ca5e26dcd412238c3c3c5811ba782`).
It includes the published manifests, licence, build script and sources.

The only code change is marked `NVForever patch` in `src/windows.rs`. Move the closure
out of the temporary box immediately so the allocation is freed before the fiber switches
back to its parent for the last time. Remove both overrides and this copy when upgrading
to a Wasmtime with the fix. Keep the Windows regression in
`crates/fnv-codemod/tests/calls_keep_no_memory.rs`.

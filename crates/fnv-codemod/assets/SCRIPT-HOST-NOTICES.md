# Bundled Script Host Notices

NVForever ships one unified `wasm32-wasip2` script-host component serving both
`api = "0.1"` and `api = "0.2"` code mods:

- `luau_host.wasm`: corresponding source: [the Luau Script Host guest](../luau-host/) (`mlua 0.12.3`, `luau0-src 0.24.1+luau748`, `wit-bindgen 0.64.0`)

Each guest package's `Cargo.lock` pins its exact dependency tree. This file
records third-party notices for components in the locked host dependency
graphs and candidate toolchain runtime inputs. It separates three scopes
that must not be conflated:

- **Build-host preparation:** packages compiled for the build machine
  (for example `unicode-ident`, `wit-bindgen-rust-macro`, `cc`,
  `autocfg` and `find-msvc-tools`; `luau0-src` and `mlua-sys` are also
  host crates, while the vendored Luau C++ sources are compiled separately
  for Wasm). Their licences are enumerated under "Locked Luau host graph"
  below and covered by the texts linked or printed here.
- **Target inputs:** packages whose target compilation the verified guest
  build logs show for `wasm32-wasip2` (see "Target-input packages").
- **Runtime/linked contents:** what survives in the stripped shipped
  binary. Cargo lockfiles and target metadata do not establish this;
  see the linked-coverage limitation below.

The Luau C++ sources were compiled for the target by the target compiler
and archive commands in the verified build logs, against the SDK sysroot.

The CI `codemod-wasm` job rebuilds `luau_host.wasm` from the locked sources
and byte-matches the checked-in file, which proves which source build is
shipped. It does not map which object sections survived the stripped link.

The [Apache-2.0 text](../../nvforever-codemod/LICENSE-APACHE) and the
[MIT text](../../nvforever-codemod/LICENSE-MIT) accompany the SDK and are
the standard texts referenced for the MIT OR Apache-2.0 alternatives below
where a package is not given its own exact linked text. Both are carried
into release archives by the release notice generator (see
`tools/release/third_party_licenses.py`), which appends this index and
every text it links — resolved and labelled by repository path — to
`THIRD-PARTY-LICENSES.txt`, alongside the root and engine workspace notices.

## Luau (`luau0-src 0.24.1+luau748`)

[Exact licence text](script-host-licenses/luau0-src-0.24.1+luau748-LICENSE).
That text names Roblox Corporation and Lua.org, PUC-Rio for Luau itself,
and Aleksandr Orlenko for the `luau0-src` wrapper.

## mlua 0.12.3, mlua-sys 0.14.0

[Exact licence text](script-host-licenses/mlua-0.12.3-LICENSE) (MIT).

## foldhash 0.2.0

The locked Luau host dependency graph includes `foldhash 0.2.0` (Zlib). Its
source notice is printed in full here, as the existing Wasm verifier
requires; the same exact text is also carried in the release bundle as
[foldhash-0.2.0-LICENSE](script-host-licenses/foldhash-0.2.0-LICENSE).

```text
Copyright (c) 2024 Orson Peters

This software is provided 'as-is', without any express or implied warranty. In
no event will the authors be held liable for any damages arising from the use of
this software.

Permission is granted to anyone to use this software for any purpose, including
commercial applications, and to alter it and redistribute it freely, subject to
the following restrictions:

1. The origin of this software must not be misrepresented; you must not claim
    that you wrote the original software. If you use this software in a product,
    an acknowledgment in the product documentation would be appreciated but is
    not required.

2. Altered source versions must be plainly marked as such, and must not be
    misrepresented as being the original software.

3. This notice may not be removed or altered from any source distribution.
```

## Target-input packages

The verified guest build logs show target compilation and `--extern`
chains for the following locked packages. Their exact package licence
texts are linked; where a package offers alternatives, all alternatives
are kept. Every linked file below is also printed in full in the release
`THIRD-PARTY-LICENSES.txt` bundle.

- `equivalent 1.0.3` (Apache-2.0 OR MIT):
  [Apache-2.0](script-host-licenses/equivalent-1.0.3-LICENSE-APACHE) and
  [MIT](script-host-licenses/equivalent-1.0.3-LICENSE-MIT).
- `libc 0.2.191` (MIT OR Apache-2.0):
  [MIT](script-host-licenses/libc-0.2.191-LICENSE-MIT) and
  [Apache-2.0](script-host-licenses/libc-0.2.191-LICENSE-APACHE).
- `maybe-dangling 0.1.2` (Zlib OR MIT OR Apache-2.0, all three kept):
  [Zlib](script-host-licenses/maybe-dangling-0.1.2-LICENSE-ZLIB),
  [MIT](script-host-licenses/maybe-dangling-0.1.2-LICENSE-MIT) and
  [Apache-2.0](script-host-licenses/maybe-dangling-0.1.2-LICENSE-APACHE).
- `lock_api 0.4.14` (MIT OR Apache-2.0):
  [MIT](script-host-licenses/lock_api-0.4.14-LICENSE-MIT) and
  [Apache-2.0](script-host-licenses/lock_api-0.4.14-LICENSE-APACHE).
  `parking_lot 0.12.5` and `parking_lot_core 0.9.12` (MIT OR Apache-2.0)
  carry the same exact MIT and Apache-2.0 texts (identical file hashes in
  the locked packages), so the same two links serve all three packages.
- `scopeguard 1.2.0` (MIT OR Apache-2.0):
  [MIT](script-host-licenses/scopeguard-1.2.0-LICENSE-MIT) and
  [Apache-2.0](script-host-licenses/scopeguard-1.2.0-LICENSE-APACHE).
- `log 0.4.35` (MIT OR Apache-2.0):
  [MIT](script-host-licenses/log-0.4.35-LICENSE-MIT) and
  [Apache-2.0](script-host-licenses/log-0.4.35-LICENSE-APACHE).
- `memchr 2.8.3` is Unlicense OR MIT (not MIT OR Apache-2.0):
  [Unlicense](script-host-licenses/memchr-2.8.3-COPYING) and
  [MIT](script-host-licenses/memchr-2.8.3-LICENSE-MIT).
- `unicode-ident 1.0.27` is (MIT OR Apache-2.0) AND Unicode-3.0:
  [MIT](script-host-licenses/unicode-ident-1.0.27-LICENSE-MIT) and
  [Unicode-3.0](script-host-licenses/unicode-ident-1.0.27-LICENSE-UNICODE);
  its Apache-2.0 alternative is the standard text linked at the top of
  this file. This is a build-host/proc-macro input (see scopes above).
- `wit-bindgen 0.64.0` is Apache-2.0 WITH LLVM-exception OR Apache-2.0
  OR MIT. The exact package text of the LLVM-exception alternative is
  [wit-bindgen-0.64.0-LICENSE-APACHE-LLVM](script-host-licenses/wit-bindgen-0.64.0-LICENSE-APACHE-LLVM);
  the Apache-2.0 and MIT alternatives are the SDK texts linked at the top
  of this file. The same three alternatives apply to the locked
  `wit-bindgen-core`, `wit-bindgen-rust`, `wit-bindgen-rust-macro`,
  `wasm-encoder`, `wasm-metadata`, `wasmparser`, `wit-component` and
  `wit-parser` packages. The verified build logs show the target
  wit-bindgen CABI archive requested.

The remaining locked packages are MIT OR Apache-2.0 (or MIT only, for
`which 8.0.7` and `zmij 1.0.23`), covered by the standard MIT and
Apache-2.0 texts linked at the top of this file and carried, labelled by
their `crates/nvforever-codemod/` paths, in the release bundle. They are
enumerated, with roles, below; none adds a licence expression beyond
MIT, Apache-2.0, Zlib, Unlicense, Unicode-3.0 and the LLVM exception
already printed or linked above, except the four platform-only lockfile
entries named at the end of the enumeration.

## Locked Luau host graph

All 63 packages in `crates/fnv-codemod/luau-host/Cargo.lock`, sorted.
Roles follow the hosted build's resolved graph: build-host preparation
packages (compiled for the build machine, including proc-macro inputs
such as `unicode-ident`, `proc-macro2`, `quote`, `syn`, `serde_derive`
and `wit-bindgen-rust-macro`, and build scripts such as `cc`, `autocfg`,
`find-msvc-tools`, `shlex` and `jobserver`) are distinguished in the
scope note at the top; `luau0-src` and `mlua-sys` are host crates whose
vendored sources are compiled for the target separately. The optional
Lua/LuaJIT backends (`lua-src`, `luajit-src`) are in the lock graph as
build inputs but are not the compiled Luau backend. Four lockfile
entries (`getrandom 0.4.3`, `r-efi 6.0.0`, `redox_syscall 0.5.18`,
`windows-link 0.2.1`) are platform-specific dependencies absent from the
hosted `wasm32-wasip2` resolve graph; their locked licence expressions
are MIT OR Apache-2.0 (MIT for `redox_syscall`), except
`r-efi 6.0.0`, which also offers LGPL-2.1-or-later. No LGPL text is
printed here because that package is not a target input of the shipped
host; if it ever becomes one, its full LGPL-2.1 text must be added to
this bundle before shipping. `allocator-api2` does not appear in this
graph (it was a dependency of the removed JavaScript host).

```text
anyhow 1.0.105
autocfg 1.5.1
bitflags 2.13.2
bstr 1.14.0
cc 1.13.0
cfg-if 1.0.5
either 1.19.0
equivalent 1.0.3
find-msvc-tools 0.1.17
foldhash 0.2.0
getrandom 0.4.3
hashbrown 0.17.2
heck 0.5.0
id-arena 2.3.0
indexmap 2.14.2
itoa 1.0.19
jobserver 0.1.35
leb128fmt 0.1.0
libc 0.2.191
lock_api 0.4.14
log 0.4.35
lua-src 551.1.1
luajit-src 210.7.5+63c8f1a
luau0-src 0.24.1+luau748
macro-string 0.3.0
maybe-dangling 0.1.2
memchr 2.8.3
mlua 0.12.3
mlua-sys 0.14.0
num-traits 0.2.19
nvforever-codemod 0.1.0
nvforever-luau-host 0.2.0
parking_lot 0.12.5
parking_lot_core 0.9.12
pkg-config 0.3.34
prettyplease 0.3.0
proc-macro2 1.0.107
quote 1.0.47
r-efi 6.0.0
redox_syscall 0.5.18
rustc-hash 2.1.4
scopeguard 1.2.0
semver 1.0.28
serde 1.0.229
serde_core 1.0.229
serde_derive 1.0.229
serde_json 1.0.154
shlex 2.0.1
smallvec 1.16.6
syn 3.0.10
unicode-ident 1.0.27
wasm-encoder 0.264.0
wasm-metadata 0.264.0
wasmparser 0.264.0
which 8.0.7
windows-link 0.2.1
wit-bindgen 0.64.0
wit-bindgen-core 0.64.0
wit-bindgen-rust 0.64.0
wit-bindgen-rust-macro 0.64.0
wit-component 0.264.0
wit-parser 0.264.0
zmij 1.0.23
```

## Rust standard library and toolchain runtime (guest builds)

The verified guest builds used Rust 1.100.1. Its standard-library and
toolchain runtime attribution is the official
[COPYRIGHT](script-host-licenses/rust-COPYRIGHT),
[LICENSE-MIT](script-host-licenses/rust-LICENSE-MIT) and
[LICENSE-APACHE](script-host-licenses/rust-LICENSE-APACHE) of the Rust
1.100.1 release. Additional library-specific notices of retained standard
library components remain part of the linked-coverage reconciliation
below and are not claimed complete here.

Scope boundary: the retained core function names of the test fixture
(`tests/fixtures/rust-sdk-v02/scope_fixture.wasm`, consumed only by tests)
include Rust standard-library functions, `__wasilibc_write`,
`__wasilibc_init_stdio`, `dlmalloc`, `malloc` and `free`. The pinned
wasi-libc `libc.a` contains `dlmalloc.c.obj`, whose source header
attributes dlmalloc to Doug Lea, released to the public domain under
CC0; see [wasi-dlmalloc-NOTICE](script-host-licenses/wasi-dlmalloc-NOTICE).
That attribution is recorded for the fixture. The stripped Luau host
artifact needs separate linker evidence before attributing its exact
allocator members; Rust 1.100.1 selects C-backed allocation for WASI,
and neither fact is asserted here for the shipped host. This file does
not claim that the shipped host is fully linked-attributed.

## WASI SDK runtime source notices (candidate inputs)

The documented SDK 34 rebuild environment identifies wasi-libc revision
`2e6fb9d8ee0cdf9e431fbcabe8af3115de000a13` and LLVM revision
`895aa2c896ada719451be2e3673c83da8ddf1141`. It is not established that the
checked-in Wasm was made with that environment. The pinned source texts are
included here to preserve the applicable copyright, license and exception
language; inclusion does not assert that any particular component was linked.

- wasi-libc: [license overview](script-host-licenses/wasi-LICENSE),
  [Apache-2.0 with LLVM exceptions](script-host-licenses/wasi-LICENSE-APACHE-LLVM),
  [Apache-2.0](script-host-licenses/wasi-LICENSE-APACHE), and
  [MIT](script-host-licenses/wasi-LICENSE-MIT).
- wasi-libc third-party components: [cloudlibc BSD-2-Clause](script-host-licenses/wasi-cloudlibc-LICENSE),
  [musl MIT copyright and notice](script-host-licenses/wasi-musl-COPYRIGHT),
  [musl-fts BSD-3-Clause](script-host-licenses/wasi-musl-fts-COPYING),
  [its wasi-libc notice](script-host-licenses/wasi-musl-fts-NOTICE), and
  [dlmalloc CC0 source attribution](script-host-licenses/wasi-dlmalloc-NOTICE)
  (fixture scope, above).
  The upstream overview also identifies emmalloc as MIT; its source-file
  notice requires attribution assessment if included.
- LLVM: [project license, including LLVM exception](script-host-licenses/llvm-LICENSE),
  [libc++](script-host-licenses/llvm-libcxx-LICENSE),
  [libc++abi](script-host-licenses/llvm-libcxxabi-LICENSE),
  [libunwind](script-host-licenses/llvm-libunwind-LICENSE), and
  [compiler-rt](script-host-licenses/llvm-compiler-rt-LICENSE).

## Linked-coverage limitation

Cargo lockfiles and target metadata identify resolved packages, including build
and proc-macro dependencies; they do not establish the contents of the checked-in
Wasm. The shipped host is stripped, and the logs distinguish target
compilation from host preparation but do not show final section retention.
Reconcile package-specific copyright and license notices with attributable
build inputs and link maps — per-output linker arguments and maps through
the existing `wasm-component-ld` boundary, resolved toolchain and archive
hashes, and generated code carrying input-derived terms if identified —
including Rust target support, before asserting that these notices are
complete. The CI byte-match proves the checked-in hosts are the locked-source
rebuilds; it does not by itself prove which notices the stripped link retained.
Do not claim complete linked coverage until build inputs and notices are reconciled. See the project's release
evidence for the versioned inventory and verification status.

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
  `autocfg` and `find-msvc-tools`; `luau0-src` is also a host crate,
  while its vendored Luau C++ sources are compiled separately for
  Wasm, and `mlua-sys` contributes a build-host build script and a
  target Rust binding library). Their licences are enumerated under
  "Locked Luau host graph" below and covered by the texts linked or
  printed here.
- **Target inputs:** packages whose target compilation the verified guest
  build logs show for `wasm32-wasip2` (see "Target-input packages").
- **Runtime/linked contents:** what survives in the stripped shipped
  binary. Cargo lockfiles and target metadata do not establish this;
  see the linked-coverage limitation below.

The Luau C++ sources were compiled for the target by the target compiler
and archive commands in the verified build logs, against the SDK sysroot.

Historical byte evidence (not a prospective exact-head guarantee): the
earlier public head `5c8d3446fef8600dbf22829d7a7f0bbb8594a5f0` hosted jobs
reproduced byte-identical outputs — `luau_host.wasm` (1,513,117 bytes,
SHA-256 `5867b86a83dc09fc179f37acd74b4bd4ccdbcb89c26d2d8e6854c2da65ec893a`)
and the scope fixture (70,475 bytes, SHA-256
`a64b38fd15d2f825ebc62d4b6168bee2b212535ec841f032ca9eaae635f3940a`) —
with pinned Rust 1.100.1 and SDK 34.0. That proves the checked-in bytes
for those surviving hashes. No run of the revised Luau-only recipe on
this candidate or the eventual integrated head has been observed; a
fresh passing exact-head run must be linked when the integrated head
exists. The optional Wasm result is independent of the required
aggregate. A byte match does not map which object sections survived
the stripped link.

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

[Exact licence text](script-host-licenses/mlua-0.12.3-LICENSE) (MIT) is
the `mlua` package text. It is also the pinned workspace attribution
for `mlua-sys 0.14.0` (lock checksum
`8db86de232224cf3909104dd1a2b46eaf94f0f31e137dd15f1ff185a1e54a31f`):
`mlua-sys` declares MIT in its locked manifest, but its locked archive
contains no licence file and the `mlua-sys/` subcrate carries no
separate licence file. Provenance is the registry archive's
`.cargo_vcs_info.json`, which pins git `cbd45a79ffdcf424314eaf43b51dcb6807ef5297`
with `path_in_vcs` `mlua-sys`; at that revision `mlua-sys/Cargo.toml`
declares `license = "MIT"` for version 0.14.0, and the workspace-root
MIT `LICENSE` at that revision is byte-identical to the text linked
here (SHA-256
`63b61a30d3e3abcfcb1bda4b99f4eea9fdb7d6ab05fbc513461fef6cf89baf29`).
The shared text is therefore explicitly associated with `mlua-sys` as
a generic/shared pinned workspace text, not as a licence file from
its locked archive. `mlua-sys` contributes a build script compiled
for the build host and a target Rust binding library compiled for
`wasm32-wasip2`; the vendored Luau C++ sources are attributed to
`luau0-src` (see Luau above), not to `mlua-sys`.

## foldhash 0.2.0

The locked Luau host dependency graph includes `foldhash 0.2.0` (Zlib).
The earlier Luau `cargo build -vv` log shows it compiled only on the
build host (proc-macro/build chain), not for the Wasm target. Its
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

## Target-input and build-host packages (observed roles)

The complete observed Luau Rust target compile set from the earlier
`cargo build -vv` log is `bitflags`, `bstr`, `cfg-if`, `either`, `libc`,
`lock_api`, `maybe-dangling`, `memchr`, `mlua`, `mlua-sys`, `num-traits`,
`nvforever-codemod`, `nvforever-luau-host`, `parking_lot`,
`parking_lot_core`, `rustc-hash`, `scopeguard`, `smallvec`, and
`wit-bindgen` (19 including the two local crates). Exact texts are
kept for these plausible target inputs; final retention in the
stripped link is not asserted (see limitation below). Packages
compiled only on the build host are labelled as such and are not
target inputs.

Target-compiled (exact package MIT texts carried where the package
MIT file differs from the SDK substitute; Apache-2.0 alternative is
the standard text linked at the top unless a package-exact Apache
text is linked):

- `bitflags 2.13.2` (MIT OR Apache-2.0):
  [MIT](script-host-licenses/bitflags-2.13.2-LICENSE-MIT).
- `bstr 1.14.0` (MIT OR Apache-2.0; MIT names Andrew Gallant):
  [MIT](script-host-licenses/bstr-1.14.0-LICENSE-MIT).
- `cfg-if 1.0.5` (MIT OR Apache-2.0; MIT names Alex Crichton):
  [MIT](script-host-licenses/cfg-if-1.0.5-LICENSE-MIT).
- `either 1.19.0` (MIT OR Apache-2.0; MIT file names only
  "Copyright (c) 2015"):
  [MIT](script-host-licenses/either-1.19.0-LICENSE-MIT).
- `libc 0.2.191` (MIT OR Apache-2.0; both sides — target and build host):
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
- `memchr 2.8.3` is Unlicense OR MIT (not MIT OR Apache-2.0; both sides):
  [Unlicense](script-host-licenses/memchr-2.8.3-COPYING) and
  [MIT](script-host-licenses/memchr-2.8.3-LICENSE-MIT).
- `num-traits 0.2.19` (MIT OR Apache-2.0):
  [MIT](script-host-licenses/num-traits-0.2.19-LICENSE-MIT).
- `rustc-hash 2.1.4` (Apache-2.0 OR MIT; its own exact texts, MIT file
  carries no copyright line):
  [MIT](script-host-licenses/rustc-hash-2.1.4-LICENSE-MIT) and
  [Apache-2.0](script-host-licenses/rustc-hash-2.1.4-LICENSE-APACHE).
- `scopeguard 1.2.0` (MIT OR Apache-2.0):
  [MIT](script-host-licenses/scopeguard-1.2.0-LICENSE-MIT) and
  [Apache-2.0](script-host-licenses/scopeguard-1.2.0-LICENSE-APACHE).
- `smallvec 1.16.6` (MIT OR Apache-2.0; MIT names The Servo Project
  Developers): [MIT](script-host-licenses/smallvec-1.16.6-LICENSE-MIT).
- `wit-bindgen 0.64.0` (target) is Apache-2.0 WITH LLVM-exception OR Apache-2.0
  OR MIT. The LLVM-exception text is the shared byte-identical file
  [wasi-LICENSE-APACHE-LLVM](script-host-licenses/wasi-LICENSE-APACHE-LLVM),
  serving both the wit-bindgen and pinned WASI labels; the Apache-2.0
  and MIT alternatives are the SDK texts linked at the top of this file.
  The same three alternatives apply to the locked `wit-bindgen-core`,
  `wit-bindgen-rust`, `wit-bindgen-rust-macro`, `wasm-encoder`,
  `wasm-metadata`, `wasmparser`, `wit-component` and `wit-parser`
  packages (build-host/proc-macro roles except where the target CABI
  archive was requested). The verified build logs show the target
  wit-bindgen CABI archive requested; its retained membership is a
  linking question, not asserted here.
- `mlua 0.12.3` (target Rust library; MIT text above) and
  `mlua-sys 0.14.0` (build-host build script, target Rust binding
  library; MIT declared, no licence file in its locked archive):
  [shared pinned workspace MIT](script-host-licenses/mlua-0.12.3-LICENSE)
  (generic/shared — see mlua section for the `.cargo_vcs_info.json`
  provenance). `luau0-src` is a build-host crate whose vendored Luau
  C++ sources were compiled separately for Wasm and are attributed
  there (see Luau section), not via `mlua-sys`.

Build-host only (exact texts kept, not target inputs):

- `equivalent 1.0.3` (Apache-2.0 OR MIT):
  [Apache-2.0](script-host-licenses/equivalent-1.0.3-LICENSE-APACHE) and
  [MIT](script-host-licenses/equivalent-1.0.3-LICENSE-MIT).
- `log 0.4.35` (MIT OR Apache-2.0):
  [MIT](script-host-licenses/log-0.4.35-LICENSE-MIT) and
  [Apache-2.0](script-host-licenses/log-0.4.35-LICENSE-APACHE).
- `unicode-ident 1.0.27` is (MIT OR Apache-2.0) AND Unicode-3.0:
  [MIT](script-host-licenses/unicode-ident-1.0.27-LICENSE-MIT) and
  [Unicode-3.0](script-host-licenses/unicode-ident-1.0.27-LICENSE-UNICODE);
  its Apache-2.0 alternative is the standard text linked at the top of
  this file. Proc-macro chain inputs (`proc-macro2`, `quote`, `syn`,
  `serde_derive`, `wit-bindgen-rust-macro`) are build-host preparation.
- `foldhash 0.2.0` (Zlib): see its section above (inline + file).
- `lua-src 551.1.1` and `luajit-src 210.7.5+63c8f1a`: Rust build
  helpers compiled for the build host; the recorded native compilation
  selected Luau, so they are not the compiled guest backend.

The remaining locked packages are MIT OR Apache-2.0 (or MIT only, for
`which 8.0.7`, `zmij 1.0.23`, `lua-src`, and `luajit-src`), covered by
the standard MIT and Apache-2.0 texts linked at the top of this file
and carried, labelled by their `crates/nvforever-codemod/` paths, in
the release bundle. They are enumerated, with roles, below; none adds
a licence expression beyond MIT, Apache-2.0, Zlib, Unlicense,
Unicode-3.0 and the LLVM exception already printed or linked above,
except the four platform-only lockfile entries named at the end of
the enumeration. Carrying exact texts for plausible target inputs
above does not assert final retention or completeness.

## Locked Luau host graph

All 63 packages in `crates/fnv-codemod/luau-host/Cargo.lock`, sorted.
Roles follow the hosted build's resolved graph: build-host preparation
packages (compiled for the build machine, including proc-macro inputs
such as `unicode-ident`, `proc-macro2`, `quote`, `syn`, `serde_derive`
and `wit-bindgen-rust-macro`, and build scripts such as `cc`, `autocfg`,
`find-msvc-tools`, `shlex` and `jobserver`) are distinguished in the
scope note at the top; `luau0-src` is a host crate whose vendored
Luau C++ sources are compiled separately for Wasm, while `mlua-sys`
contributes a build-host build script and a target Rust binding
library. The optional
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
1.100.1 release. Those top-level texts are distinct from the installed
distribution's `COPYRIGHT-library.html` (Rust 1.100.1, 1,512,086 bytes,
SHA-256 `626556344c12679d7cab2c1aa2ce80de01937b62c2c88c62f0650a469be18799`),
which was reconciled against the pinned Rust 1.100.1 library lock
(`library/Cargo.lock`). Plausible sysroot inputs for `wasm32-wasip2`
from that lock include `compiler_builtins 0.1.160`,
`rustc-demangle 0.1.28`, `wasip2 2.0.1+wasi-0.2.12`, sysroot
`libc 0.2.189` (and `0.2.184` also listed in the HTML), and sysroot
`wit-bindgen 0.62.0` — distinct from the guest lock's `wit-bindgen
0.64.0` and `libc 0.2.191`. Source-level disposition of those plausible
sysroot inputs (final retention is asserted for none of them):

- `compiler_builtins 0.1.160`: no separate crate entry in that HTML
  inventory; its exact pinned notice is carried here:
  [rust-compiler-builtins-0.1.160-LICENSE.txt](script-host-licenses/rust-compiler-builtins-0.1.160-LICENSE.txt),
  `library/compiler-builtins/LICENSE.txt` of Rust 1.100.1 (15,078
  bytes, SHA-256
  `ab6eec6caf0fa5775e411c7a8bc6a45c4ef2956b0980b157ab74fc5cd62a928b`).
  Its in-tree manifest (`library/compiler-builtins/compiler-builtins/Cargo.toml`)
  declares `MIT AND Apache-2.0 WITH LLVM-exception AND (MIT OR
  Apache-2.0)`; the notice text itself states MIT AND Apache-2.0 WITH
  LLVM-exception, with a libm MIT note. Plausible sysroot input only.
- `rustc-demangle 0.1.28` and the library-lock crate `dlmalloc 0.2.14`:
  their exact MIT/Apache-2.0 texts are entries in the supplied HTML
  inventory named above; this bundle carries the Rust top-level
  MIT/Apache-2.0 texts linked above, not the HTML inventory itself.
  The `dlmalloc` crate is separate from the wasi-libc dlmalloc member
  (see scope note below).
- `wasip2 2.0.1+wasi-0.2.12` and sysroot `wit-bindgen 0.62.0`:
  Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT; the exact
  LLVM-exception text is the shared file linked above, with the
  standard Apache-2.0/MIT texts linked at the top of this file.
- sysroot `libc 0.2.189` (and `0.2.184` also listed in the HTML):
  distinct from the guest lock's `libc 0.2.191`, whose exact texts are
  carried under "Target-input packages"; the sysroot versions fall
  under the standard MIT/Apache-2.0 texts linked at the top, with
  the version distinction retained here.

No final retention of any sysroot component in the stripped guest is
asserted.

Scope boundary: the retained core function names of the test fixture
(`tests/fixtures/rust-sdk-v02/scope_fixture.wasm`, consumed only by tests)
include Rust standard-library functions, `__wasilibc_write`,
`__wasilibc_init_stdio`, `dlmalloc`, `malloc` and `free`. Doug Lea's
dlmalloc attribution (CC0) is therefore a confirmed fixture
attribution: the pinned wasi-libc `libc.a` contains `dlmalloc.c.obj`
whose source header attributes dlmalloc to Doug Lea, released to the
public domain under CC0; see
[wasi-dlmalloc-NOTICE](script-host-licenses/wasi-dlmalloc-NOTICE).
It is also a plausible shipped input: the exact Rust 1.100.1
self-contained WASI `libc.a` available locally hashes to
`1087f58858769919ab507f8e20dd811dad6d9baf34f0bcec287ab3d7853d82a3`
(the hosted SDK 34.0 build-record value), its 878 members include
`dlmalloc.c.obj` and no emmalloc member, and the matching
self-contained `libunwind.a` matches the recorded SDK EH archive
(`43d96d5550f19eaac292fda609a19b07bd7bc6f5a9bbc8cdf8c4e624a2b3ef4e`).
Rust's pinned `wasm32-wasip2` target defaults to its bundled CRT and
`wasm-component-ld`, and the wasi-libc revision defaults to dlmalloc.
The Rust crate named `dlmalloc 0.2.14` in Rust's library lock is a
separate crate; it does not establish use of that crate in either
component. The stripped Luau host still needs linker evidence before
asserting its exact allocator member or absence; Rust 1.100.1 selects
C-backed allocation for WASI. This file does not claim that the
shipped host is fully linked-attributed.

## WASI SDK runtime source notices (candidate inputs)

The documented SDK 34 rebuild environment identifies wasi-libc revision
`2e6fb9d8ee0cdf9e431fbcabe8af3115de000a13` and LLVM revision
`895aa2c896ada719451be2e3673c83da8ddf1141`. The historical `5c8d3446`
hosted run reproduced the checked-in bytes with pinned Rust 1.100.1
and SDK 34.0 (see surviving hashes above); its evidence applies to
those identical bytes. There is no observed run of the revised
Luau-only recipe on this candidate or the eventual integrated head —
prospective exact-head verification is still required and must be
linked when that head exists. The pinned source texts are included
here to preserve the applicable copyright, license and exception
language; inclusion does not assert that any particular component
was linked or retained.

- wasi-libc: [license overview](script-host-licenses/wasi-LICENSE),
  [Apache-2.0 with LLVM exceptions](script-host-licenses/wasi-LICENSE-APACHE-LLVM),
  [Apache-2.0](script-host-licenses/wasi-LICENSE-APACHE), and
  [MIT](script-host-licenses/wasi-LICENSE-MIT).
- wasi-libc third-party components: [cloudlibc BSD-2-Clause](script-host-licenses/wasi-cloudlibc-LICENSE),
  [musl MIT copyright and notice](script-host-licenses/wasi-musl-COPYRIGHT),
  [musl-fts BSD-3-Clause](script-host-licenses/wasi-musl-fts-COPYING),
  [its wasi-libc notice](script-host-licenses/wasi-musl-fts-NOTICE), and
  [dlmalloc CC0 source attribution](script-host-licenses/wasi-dlmalloc-NOTICE)
  (confirmed fixture attribution and plausible shipped input, above).
  Emmalloc is absent from the hash-matched libc input above (no
  emmalloc member); if evidence identifies a different input carrying
  it, preserve the pinned emmalloc source-file attribution (Emscripten
  authors, MIT and NCSA alternatives) from that source.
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
complete. Historical byte evidence for `5c8d3446` (above) proves those
identical checked-in bytes are locked-source rebuilds; it does not by
itself prove which notices the stripped link retained, and no
prospective exact-head run of the revised recipe has been observed.
Do not claim complete linked coverage until build inputs and notices
are reconciled. See the project's release evidence for the versioned
inventory and verification status.

### Future clean hosted evidence recipe (blocker remains open)

For the eventual integrated head, in a clean hosted job: (1) record
per-output `wasm-component-ld` linker arguments and resolved archive
identities/hashes (including the matching `libc.a`/`libunwind.a`
above); (2) capture archive/member inventory with extraction and
GC/map evidence showing which members were retained in the final
Luau output, bound to that output's exact hash; (3) account for
C/C++/EH libraries, WASI CRT and allocator, compiler-rt, wit-bindgen
CABI and generated terms where present, and Rust sysroot components
reconciled above. Until that evidence (or an explicitly accepted
conservative inventory covering all plausible inputs) exists, owner
finding #4 and Clause 6 remain open and completeness is not asserted.

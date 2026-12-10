# Bundled Script Host Notices

NVForever ships two unified `wasm32-wasip2` script-host components serving both
`api = "0.1"` and `api = "0.2"` code mods:

- `luau_host.wasm`: corresponding source: [the Luau Script Host guest](../luau-host/) (`mlua 0.12.3`, `luau0-src 0.24.1+luau748`, `wit-bindgen 0.64.0`)
- `js_host.wasm`: corresponding source: [the QuickJS Script Host guest](../js-host/) (`rquickjs 0.15.0`, `rquickjs-sys 0.15.0`, `wit-bindgen 0.64.0`)

Each guest package's `Cargo.lock` pins its exact dependency tree. This file records third-party notices for components in the locked host dependency
graphs and candidate toolchain runtime inputs. The exact linked contents and
provenance of the checked-in binaries have not yet been fully established; see
the linked-coverage limitation below.

The [Apache-2.0 text](../../nvforever-codemod/LICENSE-APACHE) accompanies the SDK.

## Luau (`luau0-src 0.24.1+luau748`, Roblox Corporation)

```text
MIT License

Copyright (c) 2019-2026 Roblox Corporation
Copyright (c) 1994-2019 Lua.org, PUC-Rio.

Permission is hereby granted, free of charge, to any person obtaining a copy of
this software and associated documentation files (the "Software"), to deal in
the Software without restriction, including without limitation the rights to
use, copy, modify, merge, publish, distribute, sublicense, and/or sell copies
of the Software, and to permit persons to whom the Software is furnished to do
so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
```

## mlua-0.12.3, mlua-sys-0.14.0

```text
MIT License

Copyright (c) 2019-2026 Aleksandr Orlenko
Copyright (c) 2017-2019 Catherine West

Permission is hereby granted, free of charge, to any person obtaining a copy of
this software and associated documentation files (the "Software"), to deal in
the Software without restriction, including without limitation the rights to
use, copy, modify, merge, publish, distribute, sublicense, and/or sell copies
of the Software, and to permit persons to whom the Software is furnished to do
so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
```

## QuickJS / quickjs-ng (`rquickjs-sys 0.15.0`)

```text
MIT License

Copyright (c) 2017-2021 Fabrice Bellard
Copyright (c) 2017-2021 Charlie Gordon
Copyright (c) 2023-2026 Ben Noordhuis and quickjs-ng contributors

Permission is hereby granted, free of charge, to any person obtaining a copy of
this software and associated documentation files (the "Software"), to deal in
the Software without restriction, including without limitation the rights to
use, copy, modify, merge, publish, distribute, sublicense, and/or sell copies
of the Software, and to permit persons to whom the Software is furnished to do
so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
```

## rquickjs-0.15.0, rquickjs-core-0.15.0, rquickjs-macro-0.15.0

```text
MIT License

Copyright (c) 2020-2026 K. <kayo@illumium.org> and Mees Delzenne

Permission is hereby granted, free of charge, to any person obtaining a copy of
this software and associated documentation files (the "Software"), to deal in
the Software without restriction, including without limitation the rights to
use, copy, modify, merge, publish, distribute, sublicense, and/or sell copies
of the Software, and to permit persons to whom the Software is furnished to do
so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
```

## wit-bindgen-0.64.0 and Supporting Rust Crates (`bitflags`, `bstr`, `cfg-if`, `either`, `hashbrown`, `memchr`, `num-traits`, `parking_lot`, `rustc-hash`, `smallvec`)

Licensed under MIT OR Apache-2.0 (see [Apache-2.0](../../nvforever-codemod/LICENSE-APACHE) and [MIT](../../nvforever-codemod/LICENSE-MIT)).


## foldhash 0.2.0

The locked QuickJS host dependency graph includes `foldhash 0.2.0` (Zlib). Its source notice follows.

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
  [musl-fts BSD-3-Clause](script-host-licenses/wasi-musl-fts-COPYING) and
  [its wasi-libc notice](script-host-licenses/wasi-musl-fts-NOTICE).
  The upstream overview also identifies dlmalloc as CC0 and emmalloc as MIT;
  their source-file notices require attribution assessment if included.
- LLVM: [project license, including LLVM exception](script-host-licenses/llvm-LICENSE),
  [libc++](script-host-licenses/llvm-libcxx-LICENSE),
  [libc++abi](script-host-licenses/llvm-libcxxabi-LICENSE),
  [libunwind](script-host-licenses/llvm-libunwind-LICENSE), and
  [compiler-rt](script-host-licenses/llvm-compiler-rt-LICENSE).

## Linked-coverage limitation

Cargo lockfiles and target metadata identify resolved packages, including build
and proc-macro dependencies; they do not establish the contents of the checked-in
Wasm. Reconcile package-specific copyright and license notices with attributable
build inputs and link maps, including Rust target support, before asserting that
these notices are complete. Matching clean CI builds are intended to replace the current hosts and fixture.
Do not claim complete linked coverage until build inputs and notices are reconciled. See the project's release
evidence for the versioned inventory and verification status.

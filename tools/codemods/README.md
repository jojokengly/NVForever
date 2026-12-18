# NVForever Code Mods MCP Server (`tools/codemods/`)

Zero-dependency Python 3.11+ stdio Model Context Protocol (MCP) server for AI
assistants authoring NVForever Code Mods (`0.1`, `0.2`, `0.3`, `0.3.1`, `0.4`,
`0.4.1`, `0.5`, and `0.6`) [design, #6724].

All responses are grounded directly in the live repository files
(`docs/codemods/KNOWLEDGE-BASE.md`, `crates/fnv-codemod/assets/nvforever.d.luau`,
`crates/fnv-codemod/src/capabilities.rs`, `schemas/codemod/wit*/world.wit`,
`docs/codemods/*.md`, `docs/design/code-mods*.md`, and `examples/codemods/*`).
No third-party Python packages are required.

## Tools

### Knowledge, Discovery & Goal Recommendation
- **`list_codemod_features`**: lists all 10 Code Mod subsystems & feature pillars
  from [`KNOWLEDGE-BASE.md`](../../docs/codemods/KNOWLEDGE-BASE.md) with API
  versions, capabilities, Luau modules, WIT interfaces, examples, and gotchas.
- **`get_feature_guide`**: returns the full structured guide and Knowledge Base
  markdown section for a subsystem slug or keyword (`thermal`, `surface-weather`,
  `forge-studio`, `rhubarb`, `vehicles`, `motion`, etc.).
- **`recommend_apis_for_goal`**: given a natural-language mod goal (e.g.,
  `"thermal scope"`, `"custom companion with voice"`, `"zombie wave arena"`,
  `"rainy flooded room"`), returns ranked subsystems, required capabilities,
  matching Luau APIs, closest examples, recommended API/runtime, and warnings.
- **`search_codemod_docs`**: ranked full-text search across `KNOWLEDGE-BASE.md`,
  `docs/codemods/*.md`, `docs/design/code-mods*.md`, `nvforever.d.luau`, and
  example READMEs.

### Live API, Capabilities, WIT & Examples
- **`lookup_luau_api`**: parses `crates/fnv-codemod/assets/nvforever.d.luau` live
  to return typed declarations, signatures, `nvf.*` `0.4` submodules, and doc
  comments by symbol, module, or keyword.
- **`list_capabilities`**: extracts authoritative capability tokens, minimum API
  versions, approval labels, and unlocked WIT interfaces from
  `crates/fnv-codemod/src/capabilities.rs`.
- **`list_wit_interfaces`**: parses `schemas/codemod/wit*/world.wit` (`0.1`,
  `0.2`, `0.3`, `0.3.1`, `0.4`, `0.4.1`, `0.5`, `0.6`) and returns packages, interfaces,
  functions, and worlds (including `render.shader` requirements).
- **`list_examples`** / **`get_example`**: browses all examples under
  `examples/codemods/*` with manifest metadata, capabilities, READMEs, file
  listings, and optional source previews.

### Documentation, Validation & Scaffolding
- **`read_codemod_doc`**: reads allowlisted files under `docs/codemods/`,
  `docs/design/code-mods*.md`, `docs/spec-notes/`, `schemas/codemod/`,
  `examples/codemods/`, or `nvforever.d.luau` with strict path-traversal guards.
- **`validate_mod_manifest`**: parses `codemod.toml` with `tomllib`, validates
  required fields, API-versioned capability tokens (`0.1`–`0.6`), Luau
  `script-permissions` and motion-tier restrictions, `[dependencies]`,
  `[network].allow_hosts`, and `game-data-guard.yml` forbidden file extensions.
- **`scaffold_codemod`**: returns clean-room starter files (`codemod.toml` +
  Luau or Rust sources for `0.1`–`0.6`) as structured JSON without writing to
  disk.

## Resources (`nvf:///...`)

Exposes [`KNOWLEDGE-BASE.md`](../../docs/codemods/KNOWLEDGE-BASE.md),
[`llms.txt`](../../docs/codemods/llms.txt), authoring guides (`README.md`,
`api-0.3.md`, `api-0.4.md`, `api-0.5.md`, `surfaces-05.md`, `optic-detection.md`,
`surface-weather.md`, `script-host.md`, `rust-sdk.md`, `blender-glb-workflow.md`),
design specs (`code-mods*.md`), `nvforever.d.luau`, `capabilities.rs`, and WIT
contracts (`wit-v03`, `wit-v031`, `wit-v04`, `wit-v05`, `wit-v06`).

## Client configuration

Replace `<repo-root>` with your local NVForever checkout path:

### Claude Code / Claude Desktop / Cursor (`.mcp.json` or `mcpServers`)

```json
{
  "mcpServers": {
    "nvforever-codemods": {
      "command": "python",
      "args": ["<repo-root>/tools/codemods/mcp_server.py"]
    }
  }
}
```

### Codex (`~/.codex/config.toml`)

```toml
[mcp_servers.nvforever-codemods]
command = "python"
args = ["<repo-root>/tools/codemods/mcp_server.py"]
```

### Generic stdio MCP client

```sh
python <repo-root>/tools/codemods/mcp_server.py
```

## Self-check & tests

```sh
python tools/codemods/mcp_server.py --self-test
python -m unittest discover -s tools/codemods/tests -v
```

"""Unit tests for the zero-dependency NVForever Code Mods MCP server."""

from __future__ import annotations

import io
import json
import pathlib
import sys
import unittest

TOOLS_DIR = pathlib.Path(__file__).resolve().parents[1]
if str(TOOLS_DIR) not in sys.path:
    sys.path.insert(0, str(TOOLS_DIR))

import mcp_server  # noqa: E402


class McpServerTests(unittest.TestCase):
    def test_initialize_and_tools_list(self) -> None:
        init = mcp_server.handle_request({"jsonrpc": "2.0", "id": 1, "method": "initialize"})
        assert init is not None
        self.assertEqual(init["result"]["serverInfo"]["name"], "nvforever-codemods-mcp")
        self.assertEqual(
            mcp_server.handle_request({"jsonrpc": "2.0", "method": "notifications/initialized"}),
            None,
        )
        listed = mcp_server.handle_request({"jsonrpc": "2.0", "id": 2, "method": "tools/list"})
        assert listed is not None
        names = {t["name"] for t in listed["result"]["tools"]}
        self.assertEqual(
            names,
            {
                "list_wit_interfaces",
                "read_codemod_doc",
                "validate_mod_manifest",
                "scaffold_codemod",
                "list_codemod_features",
                "get_feature_guide",
                "lookup_luau_api",
                "list_capabilities",
                "list_examples",
                "get_example",
                "recommend_apis_for_goal",
                "search_codemod_docs",
            },
        )

    def test_list_wit_interfaces_parses_live_repo(self) -> None:
        res = mcp_server.tool_list_wit_interfaces({})
        versions = {entry["api_version"] for entry in res["wit_files"]}
        self.assertEqual(versions, {"0.1", "0.2", "0.3", "0.3.1", "0.4", "0.4.1", "0.5", "0.6"})
        patch_entries = mcp_server.tool_list_wit_interfaces({"version": "0.3.1"})["wit_files"]
        patch = patch_entries[0]
        render_fx = next(i for i in patch["interfaces"] if i["name"] == "render-fx")
        self.assertEqual(patch["package"], "nvforever:api@0.3.0")
        self.assertEqual(
            render_fx["function_requirements"],
            {
                name: {"min_api": "0.3.1", "permission": "render.shader"}
                for name in (
                    "register-post-shader",
                    "update-post-shader-uniforms",
                    "remove-post-shader",
                )
            },
        )
        self.assertTrue(any(e["package"] == "nvforever:api@0.3.1" for e in patch_entries))
        v03 = next(e for e in res["wit_files"] if e["api_version"] == "0.3")
        iface_names = {i["name"] for i in v03["interfaces"]}
        self.assertTrue(
            {
                "coop-net",
                "world-builder",
                "render-fx",
                "mod-interop",
                "anim-ik",
                "ui-menus",
                "world-sim",
                "events-v03",
            }.issubset(iface_names)
        )
        v04 = mcp_server.tool_list_wit_interfaces({"version": "0.4"})["wit_files"][0]
        self.assertEqual(v04["package"], "nvforever:api@0.4.0")
        v04_ifaces = {i["name"] for i in v04["interfaces"]}
        self.assertTrue(
            {
                "pose-control",
                "movement-control",
                "radio-audio",
                "combat-vats",
                "world-destruct",
                "procedural-gfx",
                "external-bridge",
                "dialogue-v04",
            }.issubset(v04_ifaces)
        )
        bad = mcp_server.tool_list_wit_interfaces({"version": "9.9"})
        self.assertIn("error", bad)
        v05_entries = mcp_server.tool_list_wit_interfaces({"version": "0.5"})["wit_files"]
        self.assertTrue(any(e["package"] == "nvforever:api@0.5.0" for e in v05_entries))
        v05_scene = next(
            i
            for e in v05_entries
            if e["package"] == "nvforever:api@0.5.0"
            for i in e["interfaces"]
            if i["name"] == "scene"
        )
        self.assertTrue(
            {"model", "unwatch", "node", "find", "nodes", "raycast", "define", "undefine", "bind", "unbind", "bound"}.issubset(
                set(v05_scene["functions"])
            )
        )
        v06_entries = mcp_server.tool_list_wit_interfaces({"version": "0.6"})["wit_files"]
        self.assertTrue(any(e["package"] == "nvforever:api@0.6.0" for e in v06_entries))
        v06_equipment = next(
            i
            for e in v06_entries
            if e["package"] == "nvforever:api@0.6.0"
            for i in e["interfaces"]
            if i["name"] == "equipment"
        )
        self.assertEqual(set(v06_equipment["functions"]), {"identity", "set", "clear"})

    def test_read_codemod_doc_allowlist_and_path_traversal_guard(self) -> None:
        doc = mcp_server.tool_read_codemod_doc(
            {"path": "docs/codemods/api-0.3.md", "max_chars": 200}
        )
        self.assertIn("Code Mods API 0.3", doc["content"])
        self.assertTrue(doc["truncated"])

        kb = mcp_server.tool_read_codemod_doc(
            {"path": "docs/codemods/KNOWLEDGE-BASE.md", "max_chars": 300}
        )
        self.assertIn("Central Knowledge Base", kb["content"])

        for bad in (
            "../Cargo.toml",
            "docs/codemods/../../Cargo.toml",
            "/etc/passwd",
            "Cargo.toml",
            "docs/codemods/does-not-exist.md",
        ):
            with self.assertRaises((ValueError, FileNotFoundError)):
                mcp_server.tool_read_codemod_doc({"path": bad})

    def test_validate_mod_manifest_valid_invalid_and_forbidden_assets(self) -> None:
        valid_toml = (
            'id = "clean-hud"\n'
            'name = "Clean HUD"\n'
            'version = "0.1.0"\n'
            'api = "0.3"\n'
            'runtime = "luau"\n'
            'scripts = ["main.luau"]\n'
            'authors = ["Author"]\n'
            'license = "MIT OR Apache-2.0"\n'
            'description = "Example"\n'
            'function-prefix = "CleanHud_"\n'
            'permissions = ["events", "ui.menus", "render.rtt", "render.material"]\n'
        )
        ok = mcp_server.tool_validate_mod_manifest(
            {"manifest_toml": valid_toml, "files": ["codemod.toml", "main.luau", "assets/mesh.glb"]}
        )
        self.assertTrue(ok["valid"], ok)

        # Capability version mismatch (0.3 token in 0.1 mod) + forbidden game-data files.
        bad_toml = valid_toml.replace('api = "0.3"', 'api = "0.1"')
        bad = mcp_server.tool_validate_mod_manifest(
            {
                "manifest_toml": bad_toml,
                "files": ["data/sample.esm", "meshes/prop.nif", "textures/a.dds", "sfx/a.wav"],
            }
        )
        self.assertFalse(bad["valid"])
        joined = "\n".join(bad["errors"])
        self.assertIn("not available in api = '0.1'", joined)
        self.assertIn(".esm", joined)
        self.assertIn(".nif", joined)
        self.assertIn(".dds", joined)
        self.assertIn(".wav", joined)

    def test_validate_mod_manifest_id_length_and_function_prefix_parity(self) -> None:
        base_toml = (
            'id = "{mod_id}"\n'
            'name = "Clean HUD"\n'
            'version = "0.1.0"\n'
            'api = "0.3"\n'
            'runtime = "luau"\n'
            'scripts = ["main.luau"]\n'
            'authors = ["Author"]\n'
            'license = "MIT OR Apache-2.0"\n'
            'description = "Example"\n'
            '{prefix_line}'
            'permissions = ["events"]\n'
        )
        short_id = mcp_server.tool_validate_mod_manifest(
            {"manifest_toml": base_toml.format(mod_id="ab", prefix_line='function-prefix = "Ab"\n')}
        )
        self.assertFalse(short_id["valid"])
        self.assertIn("invalid id", "\n".join(short_id["errors"]))

        long_id = mcp_server.tool_validate_mod_manifest(
            {"manifest_toml": base_toml.format(mod_id="a" * 41, prefix_line='function-prefix = "LongId"\n')}
        )
        self.assertFalse(long_id["valid"])
        self.assertIn("invalid id", "\n".join(long_id["errors"]))

        missing_prefix = mcp_server.tool_validate_mod_manifest(
            {"manifest_toml": base_toml.format(mod_id="abc", prefix_line="")}
        )
        self.assertFalse(missing_prefix["valid"])
        self.assertIn("function-prefix", "\n".join(missing_prefix["errors"]))

        bad_prefix = mcp_server.tool_validate_mod_manifest(
            {"manifest_toml": base_toml.format(mod_id="abc", prefix_line='function-prefix = "1Bad"\n')}
        )
        self.assertFalse(bad_prefix["valid"])
        self.assertIn("function-prefix", "\n".join(bad_prefix["errors"]))

        for mod_id, prefix in (("abc", "_Mod"), ("a" * 40, "ValidPrefix1")):
            ok = mcp_server.tool_validate_mod_manifest(
                {
                    "manifest_toml": base_toml.format(
                        mod_id=mod_id, prefix_line=f'function-prefix = "{prefix}"\n'
                    )
                }
            )
            self.assertTrue(ok["valid"], f"expected valid for {mod_id!r}/{prefix!r}: {ok}")

    def test_versioned_shader_and_split_render_capabilities(self) -> None:
        def manifest(api: str, tokens: list[str]) -> str:
            return (
                'id = "render-mod"\nname = "Render Mod"\nversion = "1.0.0"\n'
                f'api = "{api}"\nruntime = "luau"\nscripts = ["main.luau"]\n'
                'authors = ["Test"]\nlicense = "MIT"\ndescription = "Synthetic"\n'
                'function-prefix = "Render_"\n'
                f'permissions = {json.dumps(tokens)}\n'
                f'script-permissions = {json.dumps(tokens)}\n'
            )

        for api in ("0.1", "0.2", "0.3", "0.3.1", "0.4", "0.4.1", "0.5", "0.6"):
            with self.subTest(api=api):
                rejected = mcp_server.tool_validate_mod_manifest(
                    {"manifest_toml": manifest(api, ["render.shader"])}
                )
                self.assertEqual(rejected["valid"], api in ("0.3.1", "0.4", "0.4.1", "0.5", "0.6"), rejected)
                if api not in ("0.3.1", "0.4", "0.4.1", "0.5", "0.6"):
                    errors = "\n".join(rejected["errors"])
                    self.assertIn("render.shader", errors)
                    self.assertIn("not available", errors)
                for token in ("render.rtt", "render.material"):
                    result = mcp_server.tool_validate_mod_manifest(
                        {"manifest_toml": manifest(api, [token])}
                    )
                    self.assertEqual(
                        result["valid"], api in ("0.3", "0.3.1", "0.4", "0.4.1", "0.5", "0.6"), result
                    )

        self.assertEqual(
            mcp_server.capabilities_for_api("0.3.1"),
            mcp_server.capabilities_for_api("0.3")
            | {"render.shader", "assets.preload", "audio.control"},
        )
        self.assertEqual(
            mcp_server.capabilities_for_api("0.4.1"),
            mcp_server.capabilities_for_api("0.4"),
        )
        unavailable = mcp_server.handle_request(
            {
                "jsonrpc": "2.0",
                "id": 11,
                "method": "tools/call",
                "params": {"name": "validate_post_wgsl", "arguments": {"wgsl_source": "anything"}},
            }
        )
        assert unavailable is not None
        self.assertEqual(unavailable["error"]["code"], -32601)

    def test_v04_motion_luau_rejection_and_network_allow_hosts(self) -> None:
        luau_motion = (
            'id = "luau-motion"\nname = "Luau Motion"\nversion = "0.1.0"\n'
            'api = "0.4"\nruntime = "luau"\nscripts = ["main.luau"]\n'
            'authors = ["Test"]\nlicense = "MIT"\ndescription = "Synthetic"\n'
            'function-prefix = "Lm_"\n'
            'permissions = ["anim.pose"]\n'
            'script-permissions = ["anim.pose"]\n'
        )
        res_motion = mcp_server.tool_validate_mod_manifest({"manifest_toml": luau_motion})
        self.assertFalse(res_motion["valid"])
        self.assertIn("motion-tier permission", "\n".join(res_motion["errors"]))

        bad_net = (
            'id = "net-mod"\nname = "Net Mod"\nversion = "0.1.0"\n'
            'api = "0.4"\nruntime = "luau"\nscripts = ["main.luau"]\n'
            'authors = ["Test"]\nlicense = "MIT"\ndescription = "Synthetic"\n'
            'function-prefix = "Net_"\n'
            'permissions = ["events", "net.http"]\n'
            'script-permissions = ["events", "net.http"]\n'
            '[network]\nallow_hosts = ["*.example.com:80", "http://127.0.0.1:8080"]\n'
        )
        res_bad_net = mcp_server.tool_validate_mod_manifest({"manifest_toml": bad_net})
        self.assertFalse(res_bad_net["valid"])
        self.assertGreaterEqual(len(res_bad_net["errors"]), 2)

        good_net = bad_net.replace(
            'allow_hosts = ["*.example.com:80", "http://127.0.0.1:8080"]',
            'allow_hosts = ["127.0.0.1:8080", "api.example.com:80"]',
        )
        res_good_net = mcp_server.tool_validate_mod_manifest({"manifest_toml": good_net})
        self.assertTrue(res_good_net["valid"], res_good_net)

    def test_shader_requirement_is_refused_without_a_grant(self) -> None:
        package = mcp_server.tool_scaffold_codemod({"id": "reserved-mod", "api": "0.3.1", "lang": "luau"})
        lines = [
            line for line in package["files"]["codemod.toml"].splitlines()
            if not line.startswith("script-permissions")
        ]
        text = "\n".join(lines) + '\nscript-permissions = ["render.shader"]\n'
        rejected = mcp_server.tool_validate_mod_manifest({"manifest_toml": text})
        self.assertFalse(rejected["valid"], rejected)
        self.assertTrue(any("render.shader" in e and "not declared" in e for e in rejected["errors"]))

    def test_scaffold_codemod_all_languages_and_versions_validate(self) -> None:
        expected_rust_imports = {
            "0.1": "use nvforever_codemod::{events, export_codemod, log, CodeMod, Event};",
            "0.2": "use nvforever_codemod::{export_codemod_v02, v02::CodeModV02};",
            "0.3": "use nvforever_codemod::{export_codemod_v03, v03::CodeModV03};",
            "0.3.1": "use nvforever_codemod::{export_codemod_v03, v03::CodeModV03};",
            "0.4": "use nvforever_codemod::{export_codemod_v04, v04::CodeModV04};",
            "0.4.1": "use nvforever_codemod::{export_codemod_v04, v04::CodeModV04};",
            "0.5": "use nvforever_codemod::{export_codemod_v04, v05::CodeModV04};",
            "0.6": "use nvforever_codemod::{export_codemod_v04, v06::CodeModV04};",
        }
        for api in ("0.1", "0.2", "0.3", "0.3.1", "0.4", "0.4.1", "0.5", "0.6"):
            for lang in ("luau", "rust"):
                res = mcp_server.tool_scaffold_codemod(
                    {"id": "starter-mod", "name": "Starter Mod", "api": api, "lang": lang}
                )
                self.assertIn("codemod.toml", res["files"])
                check = mcp_server.tool_validate_mod_manifest(
                    {"manifest_toml": res["files"]["codemod.toml"]}
                )
                self.assertTrue(check["valid"], f"failed for {api}/{lang}: {check}")
                if lang == "rust":
                    self.assertIn(expected_rust_imports[api], res["files"]["src/lib.rs"])
                    if api == "0.5":
                        self.assertIn('features = ["v05"]', res["files"]["Cargo.toml"])
                    elif api == "0.6":
                        self.assertIn('features = ["v06"]', res["files"]["Cargo.toml"])

    def test_validate_mod_manifest_rejects_js_and_undeclared_script_permissions(self) -> None:
        js_runtime = (
            'id = "js-mod"\n'
            'name = "JS Mod"\n'
            'version = "0.1.0"\n'
            'api = "0.3"\n'
            'runtime = "js"\n'
            'scripts = ["main.js"]\n'
            'authors = ["Author"]\n'
            'license = "MIT OR Apache-2.0"\n'
            'description = "Example"\n'
            'function-prefix = "JsMod_"\n'
            'permissions = ["events"]\n'
        )
        res_js = mcp_server.tool_validate_mod_manifest({"manifest_toml": js_runtime})
        self.assertFalse(res_js["valid"])
        self.assertIn("unsupported runtime", "\n".join(res_js["errors"]))

        missing_grant = (
            'id = "luau-mod"\n'
            'name = "Luau Mod"\n'
            'version = "0.1.0"\n'
            'api = "0.3"\n'
            'runtime = "luau"\n'
            'scripts = ["main.luau"]\n'
            'authors = ["Author"]\n'
            'license = "MIT OR Apache-2.0"\n'
            'description = "Example"\n'
            'function-prefix = "LuauMod_"\n'
            'permissions = ["events"]\n'
            'script-permissions = ["events", "ui.menus"]\n'
        )
        res_perm = mcp_server.tool_validate_mod_manifest({"manifest_toml": missing_grant})
        self.assertFalse(res_perm["valid"])
        self.assertIn("ui.menus", "\n".join(res_perm["errors"]))

        with self.assertRaises(ValueError):
            mcp_server.tool_scaffold_codemod({"id": "starter-mod", "api": "0.3", "lang": "js"})

    def test_list_codemod_features_and_get_feature_guide(self) -> None:
        all_feats = mcp_server.tool_list_codemod_features({})
        self.assertEqual(all_feats["count"], 10)
        slugs = {f["slug"] for f in all_feats["features"]}
        self.assertIn("surface-weather-environment", slugs)
        self.assertIn("forge-studio", slugs)
        self.assertIn("presentation-cameras-thermal-nvg", slugs)
        self.assertIn("equipment-weapon-mods", slugs)

        equip_guide = mcp_server.tool_get_feature_guide({"topic": "equipment"})
        self.assertTrue(equip_guide["found"])
        self.assertEqual(equip_guide["slug"], "equipment-weapon-mods")
        self.assertEqual(equip_guide["min_api"], "0.6")

        env_feats = mcp_server.tool_list_codemod_features({"category": "environment"})
        self.assertEqual(env_feats["count"], 1)

        guide = mcp_server.tool_get_feature_guide({"topic": "thermal"})
        self.assertTrue(guide["found"])
        self.assertEqual(guide["slug"], "presentation-cameras-thermal-nvg")
        self.assertIn("mod_heat(uv)", guide["knowledge_base_markdown"])

        missing = mcp_server.tool_get_feature_guide({"topic": "zzq_missing_feature_999"})
        self.assertFalse(missing["found"])
        with self.assertRaises(ValueError):
            mcp_server.tool_get_feature_guide({"topic": ""})

    def test_lookup_luau_api_parses_modules_and_v04_subtables(self) -> None:
        sw = mcp_server.tool_lookup_luau_api({"module": "surface_weather"})
        self.assertGreaterEqual(sw["returned"], 5)
        self.assertIn("surface_weather.set_layer", {m["symbol"] for m in sw["matches"]})

        radio = mcp_server.tool_lookup_luau_api({"module": "nvf.radio_audio"})
        self.assertGreaterEqual(radio["returned"], 5)
        self.assertIn(
            "nvf.radio_audio.register_radio_station",
            {m["symbol"] for m in radio["matches"]},
        )

        vel = mcp_server.tool_lookup_luau_api({"query": "get_velocity", "include_types": False})
        self.assertEqual(vel["matches"][0]["symbol"], "physics.get_velocity")

        vision = mcp_server.tool_lookup_luau_api({"query": "set_camera_vision"})
        self.assertTrue(any(m["symbol"] == "render_fx.set_camera_vision" for m in vision["matches"]))

        scene_api = mcp_server.tool_lookup_luau_api({"module": "scene"})
        self.assertTrue(
            {"scene.model", "scene.node", "scene.find", "scene.raycast", "scene.bind", "scene.bound"}.issubset(
                {m["symbol"] for m in scene_api["matches"]}
            )
        )
        jobs_api = mcp_server.tool_lookup_luau_api({"module": "jobs"})
        self.assertTrue(
            {"jobs.spawn", "jobs.cancel", "jobs.stats", "jobs.step"}.issubset(
                {m["symbol"] for m in jobs_api["matches"]}
            )
        )
        nvf_api = mcp_server.tool_lookup_luau_api({"module": "nvf", "include_types": False, "limit": 50})
        nvf_syms = {m["symbol"] for m in nvf_api["matches"]}
        self.assertTrue({"nvf.scene", "nvf.jobs"}.issubset(nvf_syms))

    def test_list_capabilities_parses_live_capabilities_rs(self) -> None:
        all_caps = mcp_server.tool_list_capabilities({})
        self.assertEqual(all_caps["count"], 48)
        tokens = {c["token"] for c in all_caps["capabilities"]}
        self.assertTrue({"audio.radio", "combat.vats", "net.http", "render.shader"}.issubset(tokens))

        motion = mcp_server.tool_list_capabilities({"motion_tier_only": True})
        self.assertEqual(
            {c["token"] for c in motion["capabilities"]},
            {"anim.pose", "anim.movement", "physics.rig", "debug.draw", "anim.assets"},
        )

        v01 = mcp_server.tool_list_capabilities({"api": "0.1"})
        self.assertEqual(v01["count"], 11)

    def test_list_examples_and_get_example(self) -> None:
        all_ex = mcp_server.tool_list_examples({})
        self.assertGreaterEqual(all_ex["count"], 20)
        ids = {e["id"] for e in all_ex["examples"]}
        self.assertTrue({"bunker-rounds", "forge-studio", "surface-weather-demo", "motion-freerun"}.issubset(ids))

        v04_ex = mcp_server.tool_list_examples({"api": "0.4"})
        self.assertEqual({e["runtime"] for e in v04_ex["examples"]}, {"wasm"})

        v05_ex = mcp_server.tool_list_examples({"api": "0.5"})
        self.assertIn("dual-render-scope", {e["id"] for e in v05_ex["examples"]})

        v06_ex = mcp_server.tool_list_examples({"api": "0.6"})
        self.assertIn("modular-equipment", {e["id"] for e in v06_ex["examples"]})

        bunker = mcp_server.tool_get_example({"id": "bunker-rounds", "include_files": True})
        self.assertEqual(bunker["api"], "0.3.1")
        self.assertIn("Rounds_Start", bunker["readme_markdown"])
        self.assertIn("codemod.toml", bunker["file_contents"])

        for bad_id in ("../secret", "a/b", "does-not-exist"):
            with self.assertRaises((ValueError, FileNotFoundError)):
                mcp_server.tool_get_example({"id": bad_id})

    def test_recommend_apis_for_goal(self) -> None:
        thermal = mcp_server.tool_recommend_apis_for_goal({"goal": "thermal scope"})
        self.assertEqual(thermal["recommended_api_version"], "0.3.1")
        self.assertIn(
            "render.shader",
            {c["token"] for c in thermal["recommended_capabilities"]},
        )
        self.assertTrue(
            any(ex["id"] == "depth-visor" for ex in thermal["matching_examples"])
        )
        self.assertTrue(any("render.shader" in w for w in thermal["warnings"]))

        rain = mcp_server.tool_recommend_apis_for_goal({"goal": "rainy flooded room"})
        self.assertTrue(
            any(ex["id"] == "surface-weather-demo" for ex in rain["matching_examples"])
        )
        self.assertTrue(
            any("surface_weather" in api["symbol"] for api in rain["matching_luau_apis"])
        )

        motion = mcp_server.tool_recommend_apis_for_goal(
            {"goal": "parkour pose overhaul with anim.pose", "runtime": "luau"}
        )
        self.assertEqual(motion["recommended_runtime"], "wasm")
        self.assertTrue(any("runtime = 'wasm'" in w for w in motion["warnings"]))

        optic = mcp_server.tool_recommend_apis_for_goal(
            {"goal": "3d weapon optic scope bound to ScopeLens with scene"}
        )
        self.assertEqual(optic["recommended_api_version"], "0.5")
        self.assertTrue(any(ex["id"] == "dual-render-scope" for ex in optic["matching_examples"]))

        jobs_goal = mcp_server.tool_recommend_apis_for_goal({"goal": "cooperative coroutine jobs scheduler"})
        self.assertEqual(jobs_goal["recommended_api_version"], "0.5")

        equip_goal = mcp_server.tool_recommend_apis_for_goal(
            {"goal": "modular weapon attachment foregrip and custom optic loadout"}
        )
        self.assertEqual(equip_goal["recommended_api_version"], "0.6")
        self.assertTrue(
            any(s["slug"] == "equipment-weapon-mods" for s in equip_goal["subsystems"])
        )
        self.assertTrue(
            {"game.read", "game.write", "anim.play"}.issubset(
                {c["token"] for c in equip_goal["recommended_capabilities"]}
            )
        )
        self.assertTrue(
            any(ex["id"] == "modular-equipment" for ex in equip_goal["matching_examples"])
        )

    def test_search_codemod_docs(self) -> None:
        res = mcp_server.tool_search_codemod_docs({"query": "Rhubarb Lip Sync", "scope": "docs"})
        self.assertGreater(res["total_hits"], 0)
        self.assertTrue(any("KNOWLEDGE-BASE.md" in r["path"] or "README.md" in r["path"] for r in res["results"]))

        api_res = mcp_server.tool_search_codemod_docs({"query": "surface_weather", "scope": "api"})
        self.assertGreater(api_res["total_hits"], 0)

        with self.assertRaises(ValueError):
            mcp_server.tool_search_codemod_docs({"query": "test", "scope": "invalid"})

    def test_resources_list_and_read(self) -> None:
        listed = mcp_server.handle_request({"jsonrpc": "2.0", "id": 10, "method": "resources/list"})
        assert listed is not None
        uris = {r["uri"] for r in listed["result"]["resources"]}
        self.assertIn("nvf:///docs/codemods/KNOWLEDGE-BASE.md", uris)
        self.assertIn("nvf:///docs/codemods/llms.txt", uris)
        self.assertIn("nvf:///docs/codemods/api-0.3.md", uris)
        self.assertIn("nvf:///docs/codemods/api-0.5.md", uris)
        self.assertIn("nvf:///docs/codemods/surfaces-05.md", uris)
        self.assertIn("nvf:///docs/codemods/optic-detection.md", uris)
        self.assertIn("nvf:///schemas/codemod/wit-v05/world.wit", uris)
        self.assertIn("nvf:///schemas/codemod/wit-v06/world.wit", uris)
        self.assertIn("nvf:///crates/fnv-codemod/assets/nvforever.d.luau", uris)

        read = mcp_server.handle_request(
            {
                "jsonrpc": "2.0",
                "id": 11,
                "method": "resources/read",
                "params": {"uri": "nvf:///docs/codemods/KNOWLEDGE-BASE.md"},
            }
        )
        assert read is not None
        self.assertIn("Central Knowledge Base", read["result"]["contents"][0]["text"])

    def test_stdio_content_length_and_newline_framing(self) -> None:
        req1 = json.dumps({"jsonrpc": "2.0", "id": 1, "method": "ping"}).encode("utf-8")
        framed_in = io.BytesIO(f"Content-Length: {len(req1)}\r\n\r\n".encode("ascii") + req1)
        framed_out = io.BytesIO()
        mcp_server.serve_stdio(framed_in, framed_out)
        framed_out.seek(0)
        resp1, was_framed = mcp_server.read_framed_message(framed_out)
        self.assertTrue(was_framed)
        self.assertEqual(resp1, {"jsonrpc": "2.0", "id": 1, "result": {}})

        ndjson_in = io.BytesIO(req1 + b"\n")
        ndjson_out = io.BytesIO()
        mcp_server.serve_stdio(ndjson_in, ndjson_out)
        ndjson_out.seek(0)
        resp2, was_framed2 = mcp_server.read_framed_message(ndjson_out)
        self.assertFalse(was_framed2)
        self.assertEqual(resp2, {"jsonrpc": "2.0", "id": 1, "result": {}})


if __name__ == "__main__":
    unittest.main()

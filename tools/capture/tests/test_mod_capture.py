"""Unit tests for clean-room original-game mod capture helper (`tools/capture/mod_capture.py`)."""
from __future__ import annotations

import json
import os
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from unittest import mock

CAPTURE_DIR = Path(__file__).resolve().parent.parent
REPO_DIR = CAPTURE_DIR.parent.parent
if str(CAPTURE_DIR) not in sys.path:
    sys.path.insert(0, str(CAPTURE_DIR))

import mod_capture


class ModCaptureTests(unittest.TestCase):
    def test_committed_mod_jobs_are_valid_steps_format(self) -> None:
        jobs_dir = CAPTURE_DIR / "mod-jobs"
        files = sorted(jobs_dir.glob("*.steps.json"))
        self.assertGreaterEqual(len(files), 2)
        for jf in files:
            doc = mod_capture.validate_job_file(jf)
            self.assertEqual(doc["format"], mod_capture.STEPS_FORMAT)
            self.assertEqual(f"{doc['name']}.steps.json", jf.name)
            self.assertTrue(doc["steps"])

    def test_validate_job_file_rejects_name_filename_mismatch(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            bad = Path(td) / "actual_stem.steps.json"
            bad.write_text(
                json.dumps({"format": mod_capture.STEPS_FORMAT, "name": "different_name", "steps": [{"frames": 10}]}),
                encoding="utf-8",
            )
            with self.assertRaises(ValueError) as ctx:
                mod_capture.validate_job_file(bad)
            self.assertIn("actual_stem.steps.json", str(ctx.exception))
            self.assertIn("different_name.steps.json", str(ctx.exception))

    def test_build_job_from_synthetic_scenario_toml(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            toml = Path(td) / "synthetic_mod.toml"
            toml.write_text(
                '[[scenario]]\n'
                'id = "synth_extender_probe"\n'
                'name = "Synthetic Extender Probe"\n'
                'cell = "GSDocMitchellHouse"\n'
                'hour = "12"\n'
                'console = ["3.0:GetNVSEVersion", "5.5:GetLNVersion"]\n',
                encoding="utf-8",
            )
            job = mod_capture.build_job_from_scenario(toml, screenshot_prefix="orig_test")
            self.assertEqual(job["format"], mod_capture.STEPS_FORMAT)
            self.assertEqual(job["name"], "modcompat_synth_extender_probe")
            self.assertTrue(any(s.get("screenshot") == "orig_test_synth_extender_probe_live" for s in job["steps"]))
            self.assertTrue(any(s.get("script") == "GetLNVersion" for s in job["steps"]))

    def test_compare_probe_outputs_handles_jsonl_and_probe_lines(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            orig = root / "orig.jsonl"
            cand = root / "cand.log"
            orig.write_text(
                '{"kind":"result","label":"xnvse","field":"version","value":6}\n'
                '{"kind":"result","label":"angles_e","value":"0.00,-90.00"}\n'
                '{"kind":"result","label":"missing_case","value":"42"}\n'
                '{"kind":"result","label":"repeat_key","value":"1"}\n'
                '{"kind":"result","label":"repeat_key","value":"2"}\n'
                '{"kind":"end"}\n',
                encoding="utf-8",
            )
            cand.write_text(
                "INFO PROBE|xnvse.version|6.005\n"
                "INFO PROBE|angles_e|0.00,90.00\n"
                "INFO PROBE|repeat_key|9\n"
                "INFO PROBE|repeat_key|2\n",
                encoding="utf-8",
            )
            diff = mod_capture.compare_probe_outputs(orig, cand, tolerance=0.01)
            self.assertEqual(
                diff["summary"],
                {"total": 4, "observations": 5, "match": 1, "divergence": 2, "missing": 1},
            )
            by_id = {r["id"]: r for r in diff["rows"]}
            self.assertEqual(by_id["xnvse.version"]["status"], "MATCH")
            self.assertEqual(by_id["angles_e"]["status"], "DIVERGENCE")
            self.assertEqual(by_id["missing_case"]["status"], "MISSING")
            # Repeated key diverged on its earlier value even though the last value matched.
            self.assertEqual(by_id["repeat_key"]["status"], "DIVERGENCE")
            self.assertEqual(by_id["repeat_key"]["orig"], ["1", "2"])
            self.assertEqual(by_id["repeat_key"]["candidate"], ["9", "2"])

            # Empty original file must fail (never exit 0).
            empty_orig = root / "empty.jsonl"
            empty_orig.write_text("# no records here\n", encoding="utf-8")
            rc_empty = mod_capture.main(["compare", "--orig", str(empty_orig), "--cand", str(cand)])
            self.assertEqual(rc_empty, 2)

    def test_compare_checks_both_plugin_files(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            orig, cand = Path(td) / "a.jsonl", Path(td) / "b.jsonl"
            args = ["compare", "--orig", str(orig), "--cand", str(cand)]
            result = '{"kind":"result","label":"x","value":1}\n'
            end = '{"kind":"end"}\n'
            for path in (orig, cand):
                path.write_text(result + end)
            self.assertEqual(mod_capture.main(args), 0)
            for bad in ("", '{"kind":"aborted"}\n', '{"kind":"error"}\n' + end,
                        '{"kind":"result","label":"x","error":"failed"}\n' + end,
                        'truncated\n' + end, '42\n' + end, end + result):
                with self.subTest(bad=bad):
                    for path in (orig, cand):
                        path.write_text(result + bad)
                        self.assertEqual(mod_capture.main(args), 2)
                    orig.write_text(result + end)
                    self.assertEqual(mod_capture.main(args), 2)
                    cand.write_text(result + end)

    def capture_fixture(self, root: Path) -> list[str]:
        game = root / "game"
        game.mkdir()
        for name in (mod_capture.STAGING_MARKER, "nvse_loader.exe", "FalloutNV.exe", "source.dll"):
            (game / name).touch()
        return ["run", "--use-nvse-loader", "--staging-game-dir", str(game),
                "--profile-dir", str(root / "profile"), "--capture-dll", str(game / "source.dll"),
                "--job", str(CAPTURE_DIR / "mod-jobs/pipboy_parity.steps.json"),
                "--load-save", "synthetic", "--out", str(root / "out")]

    def test_plain_logs_compare_without_job_end(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            log = Path(td) / "probes.log"
            log.write_text("PROBE|answer|42\n")
            self.assertEqual(mod_capture.main(["compare", "--orig", str(log), "--cand", str(log)]), 0)

    def test_rejects_launcher(self) -> None:
        with tempfile.TemporaryDirectory() as td, self.assertRaises(SystemExit) as err:
            mod_capture.build_parser().parse_args(self.capture_fixture(Path(td)) + ["--launcher", "other"])
        self.assertEqual(err.exception.code, 2)

    def test_linked_staging_and_profile_paths_refused_before_writes(self) -> None:
        for rel in ("game/Data", "game/Data/NVSE", "game/Data/NVSE/Plugins",
                    "profile/Documents", "profile/Documents/My Games",
                    "profile/Documents/My Games/FalloutNV", "profile/AppData",
                    "profile/AppData/Local", "profile/AppData/Local/FalloutNV",
                    "profile/Documents/My Games/FalloutNV/FalloutPrefs.ini",
                    "profile/AppData/Local/FalloutNV/plugins.txt",
                    "game/Data/NVSE/Plugins/nvf_capture.ini", "game/Data/NVSE/Plugins/nvf_capture.dll"):
            with self.subTest(rel=rel), tempfile.TemporaryDirectory() as td:
                root = Path(td)
                args = self.capture_fixture(root)
                link, outside = root / rel, root / "outside"
                link.parent.mkdir(parents=True, exist_ok=True)
                if link.suffix:
                    outside.write_bytes(b"original")
                    os.link(outside, link)
                else:
                    outside.mkdir()
                    if os.name == "nt":
                        subprocess.run(["cmd", "/c", "mklink", "/J", str(link), str(outside)],
                                       check=True, capture_output=True)
                    else:
                        link.symlink_to(outside, target_is_directory=True)
                with mock.patch.object(mod_capture, "verify_isolated_known_folders", return_value={}), \
                        mock.patch.object(mod_capture, "_open_staging_game_handles", return_value=[]), \
                        mock.patch.object(mod_capture.subprocess, "Popen") as launch, \
                        mock.patch.object(mod_capture, "wait_for_staging_game", return_value=(0, None, True)):
                    self.assertEqual(mod_capture.main(args), 2)
                    launch.assert_not_called()
                self.assertFalse((root / "out").exists())
                if link.suffix:
                    self.assertEqual(outside.read_bytes(), b"original")
                else:
                    self.assertEqual(list(outside.iterdir()), [])

    def test_pipboy_page_commands(self) -> None:
        job = CAPTURE_DIR / "mod-jobs/pipboy_parity.steps.json"
        steps = mod_capture.validate_job_file(job)["steps"]
        command = None
        pages = {}
        queries = {}
        for step in steps:
            if "script" in step:
                command = step["script"]
            if "query" in step:
                queries[step["label"]] = step["query"]
            if "screenshot" in step:
                pages[step["screenshot"]] = command
        self.assertNotIn("TogglePipBoy", job.read_text(encoding="utf-8"))
        self.assertEqual(pages["pipboy_stats"], "TapKey 59")
        self.assertEqual(pages["pipboy_items"], "TapKey 60")
        self.assertEqual(pages["pipboy_data"], "TapKey 61")
        self.assertEqual(queries["pipboy_stats"], "MenuMode 1003")
        self.assertEqual(queries["pipboy_items"], "MenuMode 1002")
        self.assertEqual(queries["pipboy_data"], "MenuMode 1023")

    def test_loader_success_requires_finished_job_and_pipboy_pictures(self) -> None:
        job = CAPTURE_DIR / "mod-jobs/pipboy_parity.steps.json"
        steps = mod_capture.validate_job_file(job)["steps"]
        labels = ["world", "pipboy_stats", "pipboy_items", "pipboy_data"]
        self.assertEqual([s for s in steps if "screenshot" in s], [{"screenshot": x} for x in labels])
        self.assertNotIn("CaptureScreenshotAlt", job.read_text())
        for case in ("cut", "error", "failed_result", "malformed", "missing", "unrecorded", "wrong_job", "escape",
                     "covered", "no_foreground", "ok"):
            with self.subTest(case=case), tempfile.TemporaryDirectory() as td:
                root = Path(td)
                args = self.capture_fixture(root)

                def simulate(*args, **kwargs):
                    cap = next((root / "out").glob("*/nvfcap"))
                    records = []
                    for label in labels:
                        file = f"shots/{label}.png"
                        if case != "missing":
                            (cap / "shots").mkdir(exist_ok=True)
                            (cap / file).write_bytes(b"picture")
                        if case == "escape":
                            file = "../" + file
                        if case != "unrecorded":
                            records.append({"kind": "screenshot", "label": label, "file": file,
                                            "foreground": True})
                    if case == "covered":
                        records[-1]["foreground"] = False
                    if case == "no_foreground":
                        del records[-1]["foreground"]
                    if case == "error":
                        records.append({"kind": "error"})
                    if case == "failed_result":
                        records.append({"kind": "result", "label": "x", "error": "failed"})
                    if case != "cut":
                        records.append({"kind": "end"})
                    text = "\n".join(map(json.dumps, records))
                    if case == "malformed":
                        text = "{\n" + text
                    name = "other" if case == "wrong_job" else "pipboy_parity"
                    (cap / f"out/{name}.123.jsonl").write_text(text)
                    return 0, None, True

                with mock.patch.object(mod_capture, "verify_isolated_known_folders", return_value={}), \
                        mock.patch.object(mod_capture, "_open_staging_game_handles", return_value=[]), \
                        mock.patch.object(mod_capture.subprocess, "Popen"), \
                        mock.patch.object(mod_capture, "wait_for_staging_game", side_effect=simulate):
                    self.assertEqual(mod_capture.main(args), 0 if case == "ok" else 1)
                if case == "ok":
                    self.assertEqual(len(list((root / "out").glob("*/nvfcap/shots/*.png"))), 4)

    def test_safe_config_backup_restores_byte_for_byte_even_on_error(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            prefs = root / "FalloutPrefs.ini"
            prefs.write_bytes(b"bFull Screen=1\r\niSize W=2560\r\niSize H=1440\r\n")
            src_dll = root / "src_capture.dll"
            src_dll.write_bytes(b"FAKE_DLL")
            dst_dll = root / "game" / "Data" / "NVSE" / "Plugins" / "nvf_capture.dll"

            with self.assertRaises(RuntimeError):
                with mod_capture.SafeConfigBackup({"prefs": prefs}, root / "bk") as bk:
                    prefs.write_bytes(mod_capture._patch_prefs_windowed(bk.saved["prefs"], 1280, 720))
                    bk.stage_copy(src_dll, dst_dll)
                    self.assertTrue(dst_dll.is_file())
                    raise RuntimeError("simulated mid-run crash")

            self.assertEqual(prefs.read_bytes(), b"bFull Screen=1\r\niSize W=2560\r\niSize H=1440\r\n")
            self.assertFalse(dst_dll.exists())

    def test_safe_config_backup_surfaces_restoration_failure(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            dst_file = root / "staged.ini"
            with self.assertRaises(RuntimeError) as ctx:
                with mod_capture.SafeConfigBackup({}, root / "bk") as bk:
                    bk.stage_text(dst_file, "dir=test\n")
                    with mock.patch.object(Path, "unlink", side_effect=OSError("locked")):
                        pass
                    # Simulate unlink failing during __exit__
                    orig_unlink = Path.unlink

                    def fail_staged(self_path: Path, *a: object, **kw: object) -> None:
                        if self_path == dst_file:
                            raise OSError("simulated lock")
                        orig_unlink(self_path, *a, **kw)

                    patcher = mock.patch.object(Path, "unlink", fail_staged)
                    patcher.start()
                    self.addCleanup(patcher.stop)
            self.assertIn("SafeConfigBackup restoration failed", str(ctx.exception))

    def test_safe_config_backup_fails_when_moved_backup_disappears_or_corrupts(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            existing = root / "nvf_capture.ini"
            existing.write_bytes(b"dir=original\n")
            with self.assertRaises(RuntimeError) as ctx:
                with mod_capture.SafeConfigBackup({}, root / "bk") as bk:
                    bk.stage_text(existing, "dir=temporary\n")
                    bak_path = bk.moved[0][0]
                    # Simulate moved backup disappearing before __exit__
                    bak_path.unlink()
            self.assertIn("backup disappeared before restoration", str(ctx.exception))

            # Simulate moved backup byte corruption before __exit__
            existing2 = root / "nvf_capture2.ini"
            existing2.write_bytes(b"dir=original2\n")
            with self.assertRaises(RuntimeError) as ctx2:
                with mod_capture.SafeConfigBackup({}, root / "bk2") as bk:
                    bk.stage_text(existing2, "dir=temporary2\n")
                    bk.moved[0][0].write_bytes(b"dir=corrupted\n")
            self.assertIn("restored backup byte mismatch", str(ctx2.exception))

    def test_all_writing_subcommands_unconditionally_refuse_inside_git_repo(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            scenario = root / "s.toml"
            scenario.write_text('[[scenario]]\nid = "x"\nname = "X"\n', encoding="utf-8")
            orig = root / "orig.jsonl"
            cand = root / "cand.jsonl"
            orig.write_text("PROBE|k|1\n", encoding="utf-8")
            cand.write_text("PROBE|k|1\n", encoding="utf-8")

            inside_job = REPO_DIR / "should_never_be_written.steps.json"
            inside_diff = REPO_DIR / "should_never_be_written.diff.json"
            inside_run = REPO_DIR / "should_never_be_written_run"

            rc_job = mod_capture.main(["job", "--scenario", str(scenario), "-o", str(inside_job)])
            self.assertEqual(rc_job, 2)
            self.assertFalse(inside_job.exists())

            rc_cmp = mod_capture.main(["compare", "--orig", str(orig), "--cand", str(cand), "-o", str(inside_diff)])
            self.assertEqual(rc_cmp, 2)
            self.assertFalse(inside_diff.exists())

            rc_run = mod_capture.main([
                "run",
                "--staging-game-dir", str(root),
                "--profile-dir", str(root / "prof"),
                "--capture-dll", str(orig),
                "--job", str(orig),
                "--load-save", "nvftest",
                "--out", str(inside_run),
            ])
            self.assertEqual(rc_run, 2)
            self.assertFalse(inside_run.exists())

    def test_run_requires_staging_marker_isolated_profile_and_propagates_errors(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            staging = root / "staging_fnv"
            staging.mkdir()
            (staging / "FalloutNV.exe").write_bytes(b"FAKE")
            iso_prof = root / "iso_profile"
            iso_prof.mkdir()
            dll = root / "nvf_capture.dll"
            dll.write_bytes(b"DLL")
            job = root / "job.steps.json"
            job.write_text(
                '{"format":"fnv.capture.steps/1","name":"job","steps":[{"frames":10}]}\n',
                encoding="utf-8",
            )
            out = root / "out"

            # 1. Missing .nvf_staging_copy marker is refused
            rc_no_marker = mod_capture.main([
                "run", "--staging-game-dir", str(staging), "--profile-dir", str(iso_prof),
                "--capture-dll", str(dll), "--job", str(job), "--load-save", "nvftest", "--out", str(out),
            ])
            self.assertEqual(rc_no_marker, 2)

            # 2. Real LOCALAPPDATA\FalloutNV profile is refused
            (staging / mod_capture.STAGING_MARKER).write_text("staging\n", encoding="utf-8")
            fake_local = root / "fake_localappdata"
            real_fnv_prof = fake_local / "FalloutNV"
            real_fnv_prof.mkdir(parents=True)
            with mock.patch.dict(os.environ, {"LOCALAPPDATA": str(fake_local)}):
                rc_real_prof = mod_capture.main([
                    "run", "--staging-game-dir", str(staging), "--profile-dir", str(real_fnv_prof),
                    "--capture-dll", str(dll), "--job", str(job), "--load-save", "nvftest", "--out", str(out),
                ])
                self.assertEqual(rc_real_prof, 2)

            # 3. Existing directory under out is preserved (unique run-* dir allocated, never rmtree'd)
            existing_nvfcap = out / "nvfcap"
            existing_nvfcap.mkdir(parents=True)
            sentinel = existing_nvfcap / "keep_me.txt"
            sentinel.write_text("preserved", encoding="utf-8")

            # Child process receives isolated LOCALAPPDATA/USERPROFILE/HOME env pointing at --profile-dir,
            # and non-zero exit code is propagated (not masked as 0).
            captured_kwargs: dict[str, object] = {}
            fake_proc = mock.MagicMock()
            fake_proc.poll.return_value = 7
            fake_proc.wait.return_value = 7

            def fake_popen(cmd: list[str], **kwargs: object) -> mock.MagicMock:
                captured_kwargs.update(kwargs)
                return fake_proc

            iso_kf = {
                "Documents": str((iso_prof / "Documents").resolve()),
                "LocalAppData": str((iso_prof / "AppData" / "Local").resolve()),
            }
            with mock.patch.object(mod_capture, "_probe_windows_known_folders", return_value=iso_kf), mock.patch.object(
                mod_capture, "_open_staging_game_handles", return_value=[]
            ), mock.patch.object(
                mod_capture.subprocess, "Popen", side_effect=fake_popen
            ):
                rc_fail = mod_capture.main([
                    "run", "--staging-game-dir", str(staging), "--profile-dir", str(iso_prof),
                    "--capture-dll", str(dll), "--job", str(job), "--load-save", "nvftest", "--out", str(out),
                ])
            self.assertEqual(rc_fail, 7)
            self.assertTrue(sentinel.is_file(), "existing directory must never be deleted")
            env_passed = captured_kwargs.get("env")
            assert isinstance(env_passed, dict)
            self.assertEqual(Path(env_passed["USERPROFILE"]).resolve(), iso_prof.resolve())
            self.assertEqual(Path(env_passed["LOCALAPPDATA"]).resolve(), (iso_prof / "AppData" / "Local").resolve())
            self.assertEqual(Path(env_passed["HOME"]).resolve(), iso_prof.resolve())

            # Exit 0 without JSONL capture output fails cleanly (never reports false success)
            fake_proc_ok = mock.MagicMock()
            fake_proc_ok.poll.return_value = 0
            fake_proc_ok.wait.return_value = 0
            with mock.patch.object(mod_capture, "_probe_windows_known_folders", return_value=iso_kf), mock.patch.object(
                mod_capture, "_open_staging_game_handles", return_value=[]
            ), mock.patch.object(
                mod_capture.subprocess, "Popen", return_value=fake_proc_ok
            ):
                rc_no_jsonl = mod_capture.main([
                    "run", "--staging-game-dir", str(staging), "--profile-dir", str(iso_prof),
                    "--capture-dll", str(dll), "--job", str(job), "--load-save", "nvftest", "--out", str(out),
                ])
            self.assertEqual(rc_no_jsonl, 1)

    def test_handle_pinned_lifecycle_timeout_unconfirmed_exit_observation_error_and_nonzero_loader(self) -> None:
        class FakeHandle:
            def __init__(self, pid: int, alive_polls: list[bool], wait_result: bool = True) -> None:
                self.pid = pid
                self._alive = list(alive_polls)
                self._wait_result = wait_result
                self.terminated = False
                self.closed = False

            def is_alive(self) -> bool:
                if self._alive:
                    return self._alive.pop(0)
                return False

            def wait(self, _timeout_s: float) -> bool:
                return self._wait_result

            def terminate(self) -> None:
                self.terminated = True

            def close(self) -> None:
                self.closed = True

        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            staging = root / "staging_fnv"
            staging.mkdir()
            (staging / "nvse_loader.exe").write_bytes(b"LOADER")
            (staging / "FalloutNV.exe").write_bytes(b"GAME")
            (staging / mod_capture.STAGING_MARKER).write_text("staging\n", encoding="utf-8")
            iso_prof = root / "iso_profile"
            iso_prof.mkdir()
            dll = root / "nvf_capture.dll"
            dll.write_bytes(b"DLL")
            job = root / "extender_versions.steps.json"
            job.write_text(
                '{"format":"fnv.capture.steps/1","name":"extender_versions","steps":[{"frames":5}]}\n',
                encoding="utf-8",
            )
            out = root / "out"
            iso_kf = {
                "Documents": str((iso_prof / "Documents").resolve()),
                "LocalAppData": str((iso_prof / "AppData" / "Local").resolve()),
            }
            staged_dll = staging / "Data" / "NVSE" / "Plugins" / "nvf_capture.dll"
            dll_present_while_game_alive: list[bool] = []

            # 1. Loader exits 0 immediately while verified handle (4242) stays alive for 2 polls, then exits.
            h_game = FakeHandle(4242, [True, False])
            open_calls = [0]

            def fake_open_handles(_game_dir: Path, known_pids: set[int] | None = None) -> list[FakeHandle]:
                open_calls[0] += 1
                # Call 1 = preflight (none running); Call 2 = post-launch discovery returns h_game
                if open_calls[0] == 2:
                    dll_present_while_game_alive.append(staged_dll.is_file())
                    return [h_game]
                if known_pids and 4242 in known_pids:
                    dll_present_while_game_alive.append(staged_dll.is_file())
                return []

            fake_loader = mock.MagicMock()
            fake_loader.poll.return_value = 0
            fake_loader.wait.return_value = 0

            with mock.patch.object(mod_capture, "_probe_windows_known_folders", return_value=iso_kf), mock.patch.object(
                mod_capture, "_open_staging_game_handles", side_effect=fake_open_handles
            ), mock.patch.object(
                mod_capture.subprocess, "Popen", return_value=fake_loader
            ), mock.patch.object(mod_capture.time, "sleep", return_value=None):
                rc = mod_capture.main([
                    "run", "--staging-game-dir", str(staging), "--profile-dir", str(iso_prof),
                    "--capture-dll", str(dll), "--job", str(job), "--load-save", "nvftest",
                    "--use-nvse-loader", "--out", str(out),
                ])
            # Call 2 = discovery; Call 3 = alive poll; Call 4 = post-exit scan; Call 5 = post-loader rescan.
            # PID 4242 stays in known_pids (tracked or exited_handles) through all post-discovery scans.
            self.assertEqual(dll_present_while_game_alive, [True, True, True, True])
            self.assertTrue(h_game.closed)
            self.assertFalse(staged_dll.exists())
            self.assertEqual(rc, 1)  # mocked game wrote no JSONL

            # 2. Timeout where handle survives TerminateProcess -> confirmed_exit=False,
            #    and SafeConfigBackup MUST preserve backups without restoring under live game!
            h_stuck = FakeHandle(7777, [True, True, True], wait_result=False)
            t = [0.0]

            def fake_clock_fast() -> float:
                t[0] += 6.0
                return t[0]

            open_seq_stuck = iter([[], [h_stuck], [], []])
            with mock.patch.object(mod_capture, "_probe_windows_known_folders", return_value=iso_kf), mock.patch.object(
                mod_capture, "_open_staging_game_handles", side_effect=lambda _g, known_pids=None: next(open_seq_stuck, [])
            ), mock.patch.object(
                mod_capture.subprocess, "Popen", return_value=fake_loader
            ), mock.patch.object(mod_capture.time, "monotonic", side_effect=fake_clock_fast), mock.patch.object(
                mod_capture.time, "sleep", return_value=None
            ):
                rc_stuck = mod_capture.main([
                    "run", "--staging-game-dir", str(staging), "--profile-dir", str(iso_prof),
                    "--capture-dll", str(dll), "--job", str(job), "--load-save", "nvftest",
                    "--use-nvse-loader", "--timeout", "10", "--out", str(out),
                ])
            self.assertEqual(rc_stuck, 1)
            self.assertTrue(h_stuck.terminated, "must terminate via verified handle")
            self.assertTrue(h_stuck.closed)
            self.assertTrue(staged_dll.is_file(), "must NOT unlink nvf_capture.dll while staging game exit is unconfirmed")
            staged_dll.unlink()
            (staging / "Data" / "NVSE" / "Plugins" / "nvf_capture.ini").unlink()

            # 3. Failed process observation (ProcessObservationError) -> confirmed_exit=False,
            #    NEVER treated as game exit and NEVER triggers destructive restore.
            def fail_obs(_g: Path, known_pids: set[int] | None = None) -> list[FakeHandle]:
                raise mod_capture.ProcessObservationError("CreateToolhelp32Snapshot failed: winerr=5")

            with mock.patch.object(mod_capture, "_open_staging_game_handles", side_effect=fail_obs):
                rc_obs, err_obs, conf_obs = mod_capture.wait_for_staging_game(
                    fake_loader,
                    staging,
                    direct_game=False,
                    timeout=10,
                    clock=lambda: 0.0,
                    sleep=lambda _: None,
                )
            self.assertEqual(rc_obs, 1)
            self.assertFalse(conf_obs)
            self.assertIn("observation failed", err_obs or "")

            # Interrupted wait inside SafeConfigBackup must preserve files/backups without destructive restore.
            prefs = root / "FalloutPrefs.ini"
            prefs.write_bytes(b"bFull Screen=1\r\n")
            with self.assertRaises(RuntimeError) as ctx_int:
                with mod_capture.SafeConfigBackup({"prefs": prefs}, root / "bk_int") as bk:
                    prefs.write_bytes(b"bFull Screen=0\r\n")
                    bk.defer_restore("staging game exit has not been confirmed")
                    raise KeyboardInterrupt("interrupted while game still running")
            self.assertIn("skipped destructive restoration", str(ctx_int.exception))
            self.assertEqual(prefs.read_bytes(), b"bFull Screen=0\r\n")
            self.assertTrue((root / "bk_int" / "prefs_FalloutPrefs.ini").is_file())

            # 4. Nonzero loader exit still waits bounded startup_grace window and preserves exit code.
            fake_bad_loader = mock.MagicMock()
            fake_bad_loader.poll.return_value = 5
            t_grace = [0.0]

            def clock_grace() -> float:
                t_grace[0] += 10.0
                return t_grace[0]

            polls_seen = [0]

            def count_polls(_g: Path, known_pids: set[int] | None = None) -> list[FakeHandle]:
                polls_seen[0] += 1
                return []

            with mock.patch.object(mod_capture, "_open_staging_game_handles", side_effect=count_polls):
                rc_nz, err_nz, conf_nz = mod_capture.wait_for_staging_game(
                    fake_bad_loader,
                    staging,
                    direct_game=False,
                    timeout=60,
                    startup_grace=30.0,
                    clock=clock_grace,
                    sleep=lambda _: None,
                )
            self.assertEqual(rc_nz, 5)
            self.assertTrue(conf_nz)
            self.assertGreaterEqual(polls_seen[0], 4, "nonzero loader exit must observe full bounded spawn grace window")
            self.assertIn("code 5", err_nz or "")

            # 5. Overall timeout shorter than startup_grace with nonzero loader exit (code 7):
            #    must preserve exit code 7 and return confirmed_exit=False!
            fake_loader_7 = mock.MagicMock()
            fake_loader_7.poll.return_value = 7
            t_short = [0.0]

            def clock_short() -> float:
                t_short[0] += 1.0
                return t_short[0]

            with mock.patch.object(mod_capture, "_open_staging_game_handles", return_value=[]):
                rc_short, err_short, conf_short = mod_capture.wait_for_staging_game(
                    fake_loader_7,
                    staging,
                    direct_game=False,
                    timeout=1,
                    startup_grace=3.0,
                    clock=clock_short,
                    sleep=lambda _: None,
                )
            self.assertEqual(rc_short, 7)
            self.assertFalse(conf_short)
            self.assertIn("startup observation window", err_short or "")

            # End-to-end cmd_run must also preserve nonzero loader exit code 7 (not overwrite
            # with 1) when SafeConfigBackup defers restoration and keeps recovery backups intact.
            docs_fnv = iso_prof / "Documents" / "My Games" / "FalloutNV"
            docs_fnv.mkdir(parents=True, exist_ok=True)
            (docs_fnv / "FalloutPrefs.ini").write_bytes(b"bFull Screen=1\r\niSize W=1920\r\niSize H=1080\r\n")
            out_e2e = root / "out_e2e_rc7"
            t_e2e = [0.0]

            def clock_e2e() -> float:
                t_e2e[0] += 1.0
                return t_e2e[0]

            with mock.patch.object(mod_capture, "_probe_windows_known_folders", return_value=iso_kf), mock.patch.object(
                mod_capture, "_open_staging_game_handles", return_value=[]
            ), mock.patch.object(
                mod_capture.subprocess, "Popen", return_value=fake_loader_7
            ), mock.patch.object(mod_capture.time, "monotonic", side_effect=clock_e2e), mock.patch.object(
                mod_capture.time, "sleep", return_value=None
            ):
                rc_e2e = mod_capture.main([
                    "run", "--staging-game-dir", str(staging), "--profile-dir", str(iso_prof),
                    "--capture-dll", str(dll), "--job", str(job), "--load-save", "nvftest",
                    "--use-nvse-loader", "--timeout", "1", "--out", str(out_e2e),
                ])
            self.assertEqual(rc_e2e, 7, "cmd_run must preserve nonzero loader exit code 7 on deferred restore")
            self.assertTrue(staged_dll.is_file(), "staged DLL must remain untouched when exit is unconfirmed")
            run_dirs = sorted(out_e2e.glob("run-*"))
            self.assertEqual(len(run_dirs), 1)
            self.assertTrue((run_dirs[0] / "_config_backups" / "prefs_FalloutPrefs.ini").is_file())
            staged_dll.unlink()
            (staging / "Data" / "NVSE" / "Plugins" / "nvf_capture.ini").unlink()

            # 6. Replacement staging game spawned while waiting for loader to exit must be tracked!
            h_first = FakeHandle(1001, [False])
            h_repl = FakeHandle(2002, [True, False])
            loader_polls = iter([None, None, 0, 0, 0])
            fake_slow_loader = mock.MagicMock()
            fake_slow_loader.poll.side_effect = lambda: next(loader_polls, 0)
            fake_slow_loader.wait.return_value = 0

            # Scan 1: discovers h_first; Scan 2: h_first exited, loader waited, post-loader rescan finds h_repl;
            # Scan 3..: h_repl tracked until dead.
            scan_seq = iter([[h_first], [], [h_repl], [], []])
            with mock.patch.object(
                mod_capture, "_open_staging_game_handles", side_effect=lambda _g, known_pids=None: next(scan_seq, [])
            ):
                rc_rep, err_rep, conf_rep = mod_capture.wait_for_staging_game(
                    fake_slow_loader,
                    staging,
                    direct_game=False,
                    timeout=30,
                    clock=lambda: 0.0,
                    sleep=lambda _: None,
                )
            self.assertEqual((rc_rep, err_rep, conf_rep), (0, None, True))
            self.assertTrue(h_first.closed)
            self.assertTrue(h_repl.closed)
            self.assertEqual(h_repl._alive, [], "replacement handle must be polled until confirmed exit")

    def test_exited_process_still_listed_is_skipped_and_handle_kept_open_until_return(self) -> None:
        class FakeHandle:
            def __init__(self, pid: int, alive_polls: list[bool]) -> None:
                self.pid = pid
                self._alive = list(alive_polls)
                self.closed = False

            def is_alive(self) -> bool:
                if self._alive:
                    return self._alive.pop(0)
                return False

            def wait(self, _timeout_s: float) -> bool:
                return True

            def terminate(self) -> None:
                pass

            def close(self) -> None:
                self.closed = True

        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            staging = root / "staging_fnv"
            staging.mkdir()
            (staging / "nvse_loader.exe").write_bytes(b"LOADER")
            (staging / "FalloutNV.exe").write_bytes(b"GAME")
            (staging / mod_capture.STAGING_MARKER).write_text("staging\n", encoding="utf-8")
            iso_prof = root / "iso_profile"
            iso_prof.mkdir()
            dll = root / "nvf_capture.dll"
            dll.write_bytes(b"DLL")
            job = root / "extender_versions.steps.json"
            job.write_text(
                '{"format":"fnv.capture.steps/1","name":"extender_versions","steps":[{"frames":5}]}\n',
                encoding="utf-8",
            )
            out = root / "out"
            iso_kf = {
                "Documents": str((iso_prof / "Documents").resolve()),
                "LocalAppData": str((iso_prof / "AppData" / "Local").resolve()),
            }

            # Case 1 (loader path): PID 5151 ends while still listed in later scans.
            # Re-opening PID 5151 would raise winerr=5; handle must stay open until return and then close.
            h_game = FakeHandle(5151, [True, False])
            handle_closed_during_scan: list[bool] = []
            scan_count = [0]

            def scan_with_zombie(_g: Path, known_pids: set[int] | None = None) -> list[FakeHandle]:
                scan_count[0] += 1
                skip = known_pids or set()
                if scan_count[0] == 1:
                    return [h_game]
                # On every subsequent scan, PID 5151 is still listed by the OS.
                handle_closed_during_scan.append(h_game.closed)
                if 5151 not in skip:
                    raise mod_capture.ProcessObservationError(
                        f"OpenProcess failed for {mod_capture.GAME_EXE} PID 5151: winerr=5"
                    )
                return []

            fake_loader = mock.MagicMock()
            fake_loader.poll.return_value = 0
            fake_loader.wait.return_value = 0
            with mock.patch.object(mod_capture, "_open_staging_game_handles", side_effect=scan_with_zombie):
                rc, err, conf = mod_capture.wait_for_staging_game(
                    fake_loader,
                    staging,
                    direct_game=False,
                    timeout=30,
                    clock=lambda: 0.0,
                    sleep=lambda _: None,
                )
            self.assertEqual((rc, err, conf), (0, None, True))
            self.assertGreaterEqual(scan_count[0], 3, "must run post-exit and post-loader scans while PID 5151 is listed")
            self.assertTrue(all(c is False for c in handle_closed_during_scan), "handle must stay open during later scans")
            self.assertTrue(h_game.closed, "exited handle must be closed in finally before returning")

            # Case 2 (direct game non-zero exit code / exit-time crash while PID still listed):
            # Reports failure cleanly AND restores staged files.
            h_crash = FakeHandle(6262, [True, False])
            crash_closed_during_scan: list[bool] = []
            crash_scans = [0]

            def scan_crash(_g: Path, known_pids: set[int] | None = None) -> list[FakeHandle]:
                crash_scans[0] += 1
                skip = known_pids or set()
                if crash_scans[0] == 1:
                    return []  # preflight
                if crash_scans[0] == 2:
                    return [h_crash]
                crash_closed_during_scan.append(h_crash.closed)
                if 6262 not in skip:
                    raise mod_capture.ProcessObservationError(
                        f"OpenProcess failed for {mod_capture.GAME_EXE} PID 6262: winerr=5"
                    )
                return []

            fake_crashed_game = mock.MagicMock()
            fake_crashed_game.poll.side_effect = [None, -1073741819, -1073741819]
            staged_dll = staging / "Data" / "NVSE" / "Plugins" / "nvf_capture.dll"
            staged_ini = staging / "Data" / "NVSE" / "Plugins" / "nvf_capture.ini"
            with mock.patch.object(mod_capture, "_probe_windows_known_folders", return_value=iso_kf), mock.patch.object(
                mod_capture, "_open_staging_game_handles", side_effect=scan_crash
            ), mock.patch.object(
                mod_capture.subprocess, "Popen", return_value=fake_crashed_game
            ), mock.patch.object(mod_capture.time, "sleep", return_value=None):
                rc_crash = mod_capture.main([
                    "run", "--staging-game-dir", str(staging), "--profile-dir", str(iso_prof),
                    "--capture-dll", str(dll), "--job", str(job), "--load-save", "nvftest",
                    "--out", str(out),
                ])
            self.assertEqual(rc_crash, -1073741819)
            self.assertTrue(all(c is False for c in crash_closed_during_scan))
            self.assertTrue(h_crash.closed)
            self.assertFalse(staged_dll.exists(), "staged DLL must be restored on non-zero exit code")
            self.assertFalse(staged_ini.exists(), "staged INI must be restored on non-zero exit code")

    def test_open_staging_handles_checks_process32next_error_and_closes_on_keyboard_interrupt(self) -> None:
        import ctypes

        with tempfile.TemporaryDirectory() as td:
            staging = Path(td) / "staging"
            staging.mkdir()
            target_exe = (staging / mod_capture.GAME_EXE).resolve()
            closed_handles: list[int] = []
            last_err = [0]

            class FakeK32:
                def __init__(self, fail_next_err: int = 18, interrupt_on_second: bool = False) -> None:
                    self.fail_next_err = fail_next_err
                    self.interrupt_on_second = interrupt_on_second
                    self.step = 0
                    self.CreateToolhelp32Snapshot = mock.MagicMock(return_value=900)
                    self.Process32FirstW = mock.MagicMock(side_effect=self._first)
                    self.Process32NextW = mock.MagicMock(side_effect=self._next)
                    self.OpenProcess = mock.MagicMock(side_effect=[101, 102])
                    self.QueryFullProcessImageNameW = mock.MagicMock(side_effect=self._query)
                    self.WaitForSingleObject = mock.MagicMock(return_value=0x102)
                    self.TerminateProcess = mock.MagicMock(return_value=1)
                    self.CloseHandle = mock.MagicMock(side_effect=lambda h: closed_handles.append(int(h)))

                def _first(self, _snap: object, pe_ref: object) -> int:
                    pe = pe_ref._obj
                    pe.th32ProcessID = 111
                    pe.szExeFile = mod_capture.GAME_EXE
                    return 1

                def _next(self, _snap: object, pe_ref: object) -> int:
                    self.step += 1
                    if self.interrupt_on_second and self.step == 1:
                        pe = pe_ref._obj
                        pe.th32ProcessID = 222
                        pe.szExeFile = mod_capture.GAME_EXE
                        return 1
                    last_err[0] = self.fail_next_err
                    return 0

                def _query(self, handle: int, _flags: int, buf: object, _size_ref: object) -> int:
                    if self.interrupt_on_second and int(handle) == 102:
                        raise KeyboardInterrupt("simulated interrupt during enumeration")
                    buf.value = str(target_exe)
                    return 1

            # Case A: Process32NextW returns False with ERROR_ACCESS_DENIED (5) -> must raise ProcessObservationError
            closed_handles.clear()
            fk_err = FakeK32(fail_next_err=5)
            with mock.patch.object(mod_capture, "_is_windows", return_value=True), mock.patch.object(
                ctypes, "WinDLL", create=True, return_value=fk_err
            ), mock.patch.object(ctypes, "get_last_error", create=True, side_effect=lambda: last_err[0]):
                with self.assertRaises(mod_capture.ProcessObservationError) as ctx:
                    mod_capture._open_staging_game_handles(staging)
                self.assertIn("Process32NextW failed: winerr=5", str(ctx.exception))
            self.assertIn(101, closed_handles, "accumulated handle must be closed on Process32NextW error")
            self.assertIn(900, closed_handles, "snapshot handle must be closed")

            # Case B: KeyboardInterrupt mid-verification must close BOTH current raw handle (102),
            #         already-accumulated handle (101), and snapshot (900).
            closed_handles.clear()
            fk_int = FakeK32(fail_next_err=18, interrupt_on_second=True)
            with mock.patch.object(mod_capture, "_is_windows", return_value=True), mock.patch.object(
                ctypes, "WinDLL", create=True, return_value=fk_int
            ), mock.patch.object(ctypes, "get_last_error", create=True, side_effect=lambda: last_err[0]):
                with self.assertRaises(KeyboardInterrupt):
                    mod_capture._open_staging_game_handles(staging)
            self.assertEqual(sorted(closed_handles), [101, 102, 900])

    def test_windows_known_folder_redirection_fails_closed_before_launch(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            staging = root / "staging_fnv"
            staging.mkdir()
            (staging / "FalloutNV.exe").write_bytes(b"FAKE")
            (staging / mod_capture.STAGING_MARKER).write_text("staging\n", encoding="utf-8")
            iso_prof = root / "iso_profile"
            iso_prof.mkdir()
            redirected_docs = root / "OneDrive" / "Documents"
            redirected_docs.mkdir(parents=True)
            dll = root / "nvf_capture.dll"
            dll.write_bytes(b"DLL")
            job = root / "job.steps.json"
            job.write_text(
                '{"format":"fnv.capture.steps/1","name":"job","steps":[{"frames":10}]}\n',
                encoding="utf-8",
            )
            plugins_txt = root / "plugins.txt"
            plugins_txt.write_text("FalloutNV.esm\n", encoding="utf-8")
            out = root / "out"

            redirected_kf = {
                "Documents": str(redirected_docs.resolve()),
                "LocalAppData": str((iso_prof / "AppData" / "Local").resolve()),
            }
            child_env, _, _ = mod_capture.build_isolated_child_env(iso_prof)
            with mock.patch.object(mod_capture, "_is_windows", return_value=True), mock.patch.object(
                mod_capture, "_probe_windows_known_folders", return_value=redirected_kf
            ), mock.patch.object(mod_capture, "_open_staging_game_handles", return_value=[]):
                with self.assertRaises(RuntimeError) as ctx:
                    mod_capture.verify_isolated_known_folders(iso_prof, child_env)
                self.assertIn("Documents", str(ctx.exception))
                self.assertIn("--profile-dir", str(ctx.exception))

                with mock.patch.object(mod_capture.subprocess, "Popen") as mock_popen:
                    rc = mod_capture.main([
                        "run",
                        "--staging-game-dir", str(staging),
                        "--profile-dir", str(iso_prof),
                        "--capture-dll", str(dll),
                        "--job", str(job),
                        "--plugins-file", str(plugins_txt),
                        "--load-save", "nvftest",
                        "--out", str(out),
                    ])
                self.assertEqual(rc, 2)
                mock_popen.assert_not_called()
                self.assertFalse(out.exists(), "no run directory may be allocated when Known Folder check fails")
                self.assertFalse((staging / "Data" / "NVSE" / "Plugins" / "nvf_capture.dll").exists())
                self.assertFalse((iso_prof / "AppData" / "Local" / "FalloutNV" / "plugins.txt").exists())

            # Probe failure itself must also fail closed (never silently pass).
            failed_proc = mock.MagicMock(returncode=1, stdout="", stderr="SHGetKnownFolderPath(Documents) failed")
            with mock.patch.object(mod_capture, "_is_windows", return_value=True), mock.patch.object(
                mod_capture.subprocess, "run", return_value=failed_proc
            ):
                with self.assertRaises(RuntimeError) as ctx2:
                    mod_capture.verify_isolated_known_folders(iso_prof, child_env)
                self.assertIn("preflight probe failed", str(ctx2.exception))

    def test_cli_parser_contract_matches_documented_flags(self) -> None:
        p = mod_capture.build_parser()
        a_job = p.parse_args(["job", "--scenario", "s.toml", "--id", "mod1", "-o", "out.steps.json"])
        self.assertEqual((a_job.cmd, a_job.scenario_id), ("job", "mod1"))
        # --load-save is required on run (capture plugin starts jobs only after a save loads).
        with self.assertRaises(SystemExit) as missing_save:
            p.parse_args([
                "run", "--staging-game-dir", "stage", "--profile-dir", "prof",
                "--capture-dll", "nvf_capture.dll", "--job", "j.steps.json", "--out", "out",
            ])
        self.assertEqual(missing_save.exception.code, 2)
        a_run = p.parse_args([
            "run", "--staging-game-dir", "stage", "--profile-dir", "prof",
            "--capture-dll", "nvf_capture.dll", "--job", "j.steps.json", "--out", "out",
            "--plugins-file", "plugins.txt", "--load-save", "nvftest", "--use-nvse-loader",
        ])
        self.assertEqual((a_run.cmd, a_run.load_save, a_run.use_nvse_loader), ("run", "nvftest", True))
        a_cmp = p.parse_args(["compare", "--orig", "a.jsonl", "--cand", "b.jsonl", "--tol", "0.02", "-o", "d.json"])
        self.assertEqual((a_cmp.cmd, a_cmp.tol), ("compare", 0.02))


if __name__ == "__main__":
    unittest.main()

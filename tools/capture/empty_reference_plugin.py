"""Test plugin of the capture p196_empty_reference_object_script_10655 (#10586).

Twelve markers, each with an object script that runs its case once: what stands before a
call on a `ref` that was never set, then that call. The hub quest NVFNullHub holds what the
job (tools/capture/jobs/p196_empty_reference_object_script_10655.steps.json) reads back.
The scripts are made up here; fnvtool compiles them. Results:
docs/spec-notes/layer5-captures.md §5.9.

    python tools/capture/empty_reference_plugin.py --fnvtool <fnvtool.exe> --data "<Data>" -o <folder>

writes NVFExtProbe.esp into <folder>. Load it after FalloutNV.esm in a copy of the game,
never in the owner's game folder. Run from the repository root. Standard library only.
"""
import argparse
import json
import pathlib
import struct
import subprocess
import sys

NAME = "NVFExtProbe.esp"
SCRIPT, QUEST, BASE = 0x01000800, 0x01000900, 0x01000A01
X = "RoseofSharonCassidyREF"  # 0x00135F19
CALL, CALL_VAR = f"{X}.evp", "rM.evp"
LINK, BARE = "set rNone to GetLinkedRef", "GetDisabled"
DISABLE, TURN = "rNone.Disable", "rNone.SetAngle Z 123"

# In the order of the job: the lines that stand before the empty call, and the call.
CASES = [
    ("A", CALL, DISABLE),
    ("B", CALL, LINK, DISABLE),
    ("C", CALL, LINK, TURN),
    ("D", CALL, BARE, DISABLE),
    ("E", CALL_VAR, DISABLE),
    ("F", CALL, TURN),
    ("G", CALL, BARE, TURN),
    ("H", CALL_VAR, TURN),
    ("I", DISABLE),
    ("J", TURN),
    ("K", CALL_VAR, LINK, DISABLE),
    ("M", LINK, CALL, DISABLE),
]


def scripts():
    """(editor id, SCHR type, source lines): the hub quest's script, then one per case."""
    out = [("NVFNullHubS", 1, ["scn NVFNullHubS", "short nB", "short nA", "float fA", "float fB",
                               "short dX", "Begin GameMode", "End"])]
    for key, *lines in CASES:
        out.append((f"NVFNull{key}S", 0, [
            f"scn NVFNull{key}S", "ref rNone", "ref rM", "short iOnce", "Begin GameMode",
            "if iOnce == 0", "  set iOnce to 1", f"  set rM to {X}",
            f"  set NVFNullHub.fB to {X}.GetAngle Z", "  set NVFNullHub.nB to NVFNullHub.nB + 1",
            *("  " + line for line in lines),
            "  set NVFNullHub.nA to NVFNullHub.nA + 1", f"  set NVFNullHub.dX to {X}.GetDisabled",
            f"  set NVFNullHub.fA to {X}.GetAngle Z", "endif", "End"]))
    return out


def sub(sig, data):
    return sig.encode() + struct.pack("<H", len(data)) + data


def text(value):
    return value.encode("latin1") + b"\0"


def record(sig, form, subs):
    data = b"".join(subs)
    return sig.encode() + struct.pack("<IIIIHH", len(data), 0, form, 0, 15, 0) + data


def group(sig, records):
    data = b"".join(records)
    return b"GRUP" + struct.pack("<I4sIIHH", len(data) + 24, sig.encode(), 0, 0, 0, 0) + data


def plugin(compiled):
    """The plugin's bytes; a script not in `compiled` gets an empty body."""
    scpt = []
    for i, (edid, kind, source) in enumerate(scripts()):
        unit = compiled.get(edid, {"bytes": "1d000000", "variables": [], "refs": []})
        code, refs, variables = bytes.fromhex(unit["bytes"]), unit["refs"], unit["variables"]
        subs = [sub("EDID", text(edid)),
                sub("SCHR", struct.pack("<IIIIHH", 0, len(refs), len(code), len(variables), kind, 1)),
                sub("SCDA", code), sub("SCTX", "\r\n".join(source).encode("latin1"))]
        for v in variables:
            subs += [sub("SLSD", struct.pack("<I12xB7x", v["index"], v["ty"] == "int")), sub("SCVR", text(v["name"]))]
        subs += [sub("SCRV" if r["slot"] == "local" else "SCRO", struct.pack("<I", r["value"])) for r in refs]
        scpt.append(record("SCPT", SCRIPT + i, subs))
    quest = [record("QUST", QUEST, [sub("EDID", text("NVFNullHub")), sub("SCRI", struct.pack("<I", SCRIPT)),
                                    sub("DATA", struct.pack("<BBHf", 0, 0, 0, 0.1))])]
    markers = [record("ACTI", BASE + i, [sub("EDID", text(f"NVFNullA{i + 1}")), sub("OBND", b"\0" * 12),
                                         sub("MODL", text("Marker_X.nif")),
                                         sub("SCRI", struct.pack("<I", SCRIPT + 1 + i))])
               for i in range(len(CASES))]
    count = len(scpt) + len(quest) + len(markers) + 3
    head = record("TES4", 0, [sub("HEDR", struct.pack("<fII", 1.34, count, 0xB00)), sub("CNAM", text("NVF")),
                              sub("MAST", text("FalloutNV.esm")), sub("DATA", b"\0" * 8)])
    return head + group("SCPT", scpt) + group("QUST", quest) + group("ACTI", markers)


def find_ours(node):
    """Our compiler's unit in fnvtool's report."""
    if isinstance(node, dict):
        if isinstance(node.get("ours"), dict) and "bytes" in node["ours"]:
            return node["ours"]
        node = list(node.values())
    if isinstance(node, list):
        return next((found for found in map(find_ours, node) if found), None)
    return None


def main():
    p = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    p.add_argument("--fnvtool", required=True)
    p.add_argument("--data", required=True, help="the game's Data folder (only read)")
    p.add_argument("-o", "--out", required=True, type=pathlib.Path)
    a = p.parse_args()
    path = a.out / NAME
    # The hub first: the cases' scripts name its variables.
    compiled = {}
    for i, (edid, _, _) in enumerate(scripts()):
        path.write_bytes(plugin(compiled))
        r = subprocess.run([a.fnvtool, "script", "compile", "--schema", "schemas/fnv", "--fresh", "--unit",
                            f"{NAME}|SCPT 0x{SCRIPT + i:08X}", a.data, "FalloutNV.esm", str(path)],
                           capture_output=True, text=True)
        if r.returncode:
            sys.exit(r.stderr)
        report = json.loads(r.stdout)
        diags = report["units"][0]["detail"]["diags"]
        if diags:
            sys.exit(f"{edid}: {diags}")
        compiled[edid] = find_ours(report)
    path.write_bytes(plugin(compiled))
    print(path)


if __name__ == "__main__":
    main()

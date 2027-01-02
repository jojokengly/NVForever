"""Play the blast falloff runs in a copy of the original game (Windows).

Usage: python run_original.py COPY [try|falloff|own] [--jip-defaults] [--device NAME] [--prepare]

Everything is ../creature_dt/run_original.py's: the copy it needs, its settings, the new start after a crash, and what the options do.
Only the scripts and the reader are this folder's. Each target is a start of its own; the logs are COPY\\creaturedt-falloff-1.log to -3.log.
"""
import importlib.util
import sys
from pathlib import Path
from types import SimpleNamespace

HERE = Path(__file__).resolve().parent


def load(name, path):
    """A module by its file: the folders have files of the same names."""
    spec = importlib.util.spec_from_file_location(name, path)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


runner = load("creature_dt_run_original", HERE.parent / "creature_dt/run_original.py")
scripts, analyze = load("blast_falloff_make_scripts", HERE / "make_scripts.py"), load("blast_falloff_analyze", HERE / "analyze.py")
runner.make_scripts = SimpleNamespace(main=scripts.main, parts=scripts.parts)
runner.verdict, runner.JOBS, runner.__doc__ = analyze.verdict, scripts.JOBS, __doc__


def main(args):
    if not {a for a in args if a in scripts.JOBS}:
        sys.exit(__doc__)
    runner.main(args)


if __name__ == "__main__":
    main(sys.argv[1:])

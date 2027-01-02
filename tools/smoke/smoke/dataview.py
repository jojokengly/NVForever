"""A Data folder without the loose files of the installed game's (`plain_data = true`, #7901).

What lies loose in the game's Data is one machine's: a mod's menu files there add tiles to
the HUD, its JSON files add pages to the Mods page, and a scenario that counts either gives
another number on every install. Such a scenario sets `plain_data = true`. The runner then
passes `--data` a folder it makes, `<out>/data-views/<key>/Data`, that holds of the game's
Data only

- the game's masters (suite.toml's `masters`) and the game's archives: the base list,
  `Update.bsa`, and the add-on masters' own;
- what the scenario names in `data_files`: a file, a folder with all that is in it, or a
  plugin with its archives. No other loose file or folder is there, Music and Video neither.

Nothing is copied and nothing is written in the game folder. Each file is a hard link, or a
symbolic link where a hard link cannot be made (another drive or file system). Windows makes
hard links without any privilege, but only on one drive, and symbolic links only for an
administrator or in Developer Mode; where neither works the scenario is skipped with the
reason. `NVF_SMOKE_DATA_VIEWS=<folder>` makes the views in that folder instead: one on the
game's drive, outside the game folder. A file system that has neither kind of link (exFAT)
runs no such scenario.

A view is kept from run to run and brought up to date before it is used (`build`): what the
game updated is linked again, what does not belong is removed. Removing a link never touches
the file it names. The files of a view are the game's own, so nothing here writes into one or
changes its attributes; a file that cannot be removed (read-only on Windows) is a reason to
skip, not to change it.

Two things differ from a run on the installed Data beside the loose files: no music plays,
and an install of Steam's in another language than English is read as the plugins' text says,
as the view does not lie in a Steam library (engine/nvforever/src/setup.rs `steam_language`).
"""
from __future__ import annotations

import hashlib
import os
import re
import stat
import threading
from pathlib import Path

VIEWS_ENV = "NVF_SMOKE_DATA_VIEWS"
FOLDER = "data-views"

# The archives of the base game: fnv_vfs::DEFAULT_ARCHIVE_LIST and Update.bsa
# (tests/test_plain_data.py keeps the two lists together).
BASE_ARCHIVES = (
    "Fallout - Textures.bsa", "Fallout - Textures2.bsa", "Fallout - Meshes.bsa",
    "Fallout - Voices1.bsa", "Fallout - Sound.bsa", "Fallout - Misc.bsa", "Update.bsa",
)
# The base master has no archives named after it: `FalloutNV - MyHud.bsa` is a mod's.
BASE_MASTER = "falloutnv.esm"

_LOCK = threading.Lock()  # launches of one run share a view


class ViewError(Exception):
    """Why no view could be made: the reason the scenario is skipped with."""


def _names(folder: Path) -> list[str]:
    try:
        return sorted(os.listdir(folder))
    except OSError:
        return []


def find(data: str | Path, name: str) -> Path | None:
    """The file or folder `name` (a path under Data, `/` or `\\` between its folders), its
    names compared without case, as Windows finds them; None when Data does not hold it."""
    at = Path(data)
    parts = [p for p in name.replace("\\", "/").split("/") if p]
    if not parts or any(p in (".", "..") for p in parts):
        return None
    for part in parts:
        match = next((n for n in _names(at) if n.lower() == part.lower()), None)
        if match is None:
            return None
        at = at / match
    return at


def owns(plugin: str, archive: str) -> bool:
    """Whether `archive` is `plugin`'s by its name: `<stem>.bsa`, `<stem> *.bsa` and the
    numbered pieces (fnv_vfs `plugin_archive_piece`)."""
    stem = re.escape(plugin.rsplit(".", 1)[0])
    return re.fullmatch(rf"{stem}\d*( .*)?\.bsa", archive, re.IGNORECASE) is not None


def _files_under(folder: Path, rel: Path, seen: tuple[str, ...] = ()) -> dict[Path, Path]:
    """Every file in `folder`, by its place in the view. Links are followed (a mod manager's
    Data is made of them), a folder inside itself once."""
    real = os.path.realpath(folder)
    if real in seen:
        return {}
    out: dict[Path, Path] = {}
    for n in _names(folder):
        p = folder / n
        if p.is_dir():
            out.update(_files_under(p, rel / n, (*seen, real)))
        elif p.is_file():
            out[rel / n] = p
    return out


def wanted(data: str | Path, masters: list[str], extra: list[str] = ()) -> dict[Path, Path]:
    """What the view of `data` holds: place in the view -> the game's file. `extra`: the
    scenario's `data_files`."""
    data = Path(os.path.abspath(data))
    top = [n for n in _names(data) if (data / n).is_file()]
    if not top:
        raise ViewError(f"plain_data: no files in {data}")
    plugins = [m for m in masters if m.lower() != BASE_MASTER]
    out: dict[Path, Path] = {}
    for name in extra:
        at = find(data, name)
        if at is None:
            raise ViewError(f"plain_data: {name} is not in {data}")
        rel = at.relative_to(data)
        if at.is_dir():
            out.update(_files_under(at, rel))
        else:
            out[rel] = at
            if len(rel.parts) == 1 and at.suffix.lower() in (".esm", ".esp"):
                plugins.append(at.name)
    whole = {n.lower() for n in (*masters, *BASE_ARCHIVES)}
    for n in top:
        if n.lower() in whole or any(owns(p, n) for p in plugins):
            out[Path(n)] = data / n
    return out


def _is_link(path: str | Path) -> bool:
    """A symbolic link, or a Windows junction."""
    try:
        st = os.lstat(path)
    except OSError:
        return False
    return stat.S_ISLNK(st.st_mode) or bool(
        getattr(st, "st_file_attributes", 0) & getattr(stat, "FILE_ATTRIBUTE_REPARSE_POINT", 0))


def _remove(path: Path) -> None:
    """Remove `path` from the view: links as links, a folder with what is in it. Never
    follows a link, never changes a file's attributes (they are the game's file's too)."""
    if path.is_dir() and not _is_link(path):
        for n in os.listdir(path):
            _remove(path / n)
        os.rmdir(path)
        return
    try:
        os.unlink(path)
    except OSError:
        if not (_is_link(path) and path.is_dir()):
            raise
        os.rmdir(path)  # a junction


def _same(a: Path, b: Path) -> bool:
    try:
        return os.path.samefile(a, b)
    except OSError:
        return False


def _link(src: Path, dst: Path) -> None:
    # The file itself, not a link a mod manager left in Data in its place.
    src = Path(os.path.realpath(src))
    try:
        os.link(src, dst)
        return
    except OSError as e:
        if _same(src, dst):  # another runner made it just now
            return
        hard = e
    try:
        os.symlink(src, dst)
    except OSError as soft:
        if _same(src, dst):
            return
        raise ViewError(
            f"plain_data: no link to {src} can be made in {dst.parent} (hard link: {hard.strerror or hard}; "
            f"symbolic link: {soft.strerror or soft}); set {VIEWS_ENV} to a folder on the game's drive, "
            "outside the game folder") from soft


def _prune(folder: Path, rel: Path, files: dict[Path, Path], folders: set[Path]) -> None:
    """Remove from the view what does not belong, or no longer is the game's file."""
    for n in os.listdir(folder):
        p, r = folder / n, rel / n
        if r in folders and p.is_dir() and not _is_link(p):
            _prune(p, r, files, folders)
        elif r not in files or not _same(files[r], p):
            _remove(p)


def _inside(path: str, folder: str) -> bool:
    path, folder = os.path.normcase(os.path.realpath(path)), os.path.normcase(os.path.realpath(folder))
    try:
        return os.path.commonpath([path, folder]) == folder
    except ValueError:  # two drives
        return False


def build(data: str | Path, out: Path, masters: list[str], extra: list[str] = ()) -> Path:
    """The view of `data` for a scenario naming `extra`, made or brought up to date; returns
    its Data folder. ViewError says why there is none."""
    data = Path(os.path.abspath(data))
    files = wanted(data, masters, extra)
    chosen = os.environ.get(VIEWS_ENV)
    base = Path(os.path.abspath(chosen)) if chosen else Path(out).absolute() / FOLDER
    if _inside(str(base), str(data.parent)):
        raise ViewError(f"plain_data: {base} is in the game folder, where nothing is written; "
                        f"set {VIEWS_ENV} (or --out) to a folder outside it")
    # A view for each Data folder and each set of extra files, named by them.
    named = "\n".join([os.path.normcase(str(data)), *sorted(n.replace("\\", "/").lower() for n in extra)])
    view = base / hashlib.sha256(named.encode("utf-8")).hexdigest()[:12] / "Data"
    folders = {p for rel in files for p in rel.parents}
    with _LOCK:
        try:
            view.mkdir(parents=True, exist_ok=True)
            _prune(view, Path(), files, folders)
            for rel, src in files.items():
                dst = view / rel
                if not _same(src, dst):
                    dst.parent.mkdir(parents=True, exist_ok=True)
                    _link(src, dst)
        except OSError as e:
            raise ViewError(f"plain_data: cannot make {view}: {e}") from e
    return view

//! The outside programs that unpack the archives the launcher's own readers do not read
//! (`.7z`, `.rar`; `fomod::extract_external`), and where each is looked for (#10482).
//!
//! A program is looked for at its own install place first (the folder its installer writes
//! into the registry, then its usual folders under Program Files), then by its bare name,
//! which the system finds on `PATH` or beside the launcher (#9993 kept that). The bare-name
//! search never includes the current folder [documented: Rust's `std::process::Command`
//! on Windows searches the launcher's folder, the system folders and `PATH`, not the current
//! one], and a program found at an install place is refused if it is in the archive's own
//! folder: nothing from beside the archive or from inside a mod is ever run. The archive's
//! path goes to the program as an argument, never through a shell.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

/// How a program is told to list and unpack an archive.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Syntax {
    /// 7-Zip's console program: `l -slt -ba <archive>`, `x -y -o<folder> <archive>`.
    SevenZip,
    /// libarchive's `bsdtar`: `-tf`/`-tvf <archive>`, `-xf <archive> -C <folder>`.
    Bsdtar,
    /// The Unarchiver: `lsar -j <archive>`, `unar -f -o <folder> <archive>`.
    Unar,
    /// RAR's console unpacker: `lt <archive>`, `x -o+ -y <archive> <folder>/`.
    Unrar,
}

/// A registry value naming a program's install place: the key under `HKLM` or `HKCU`, the
/// value's name, and whether it names the program's folder or the path of one of its files
/// (then its folder is taken).
#[derive(Clone, Copy, Debug)]
pub struct RegValue {
    pub key: &'static str,
    pub value: &'static str,
    pub names_a_file: bool,
}

/// One program the launcher knows: its name for the message, how it is told what to do, its
/// list and unpack programs' file names, the registry values and the folders (under
/// `%ProgramFiles%`, `%ProgramFiles(x86)%` or `%LOCALAPPDATA%`) it is looked for in on
/// Windows, and whether it is also looked for by bare name.
#[derive(Clone, Copy, Debug)]
pub struct Program {
    pub name: &'static str,
    pub syntax: Syntax,
    pub lister: &'static str,
    pub unpacker: &'static str,
    pub registry: &'static [RegValue],
    pub folders: &'static [(Base, &'static str)],
    pub by_name: bool,
}

/// The folder a usual install place is under.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Base {
    ProgramFiles,
    ProgramFilesX86,
    LocalAppData,
}

/// The programs, in the order they are tried. Adding a program is one entry here, once its
/// command line has been checked against the program itself.
pub const PROGRAMS: &[Program] = &[
    // [observed: #10482, Windows 10 with 7-Zip: `7z.exe` in `C:\Program Files\7-Zip`, the key
    // `HKLM\SOFTWARE\7-Zip` naming that folder, and `7z` not found by name.]
    Program {
        name: "7-Zip",
        syntax: Syntax::SevenZip,
        lister: "7z",
        unpacker: "7z",
        registry: &[
            RegValue { key: r"SOFTWARE\7-Zip", value: "Path64", names_a_file: false },
            RegValue { key: r"SOFTWARE\7-Zip", value: "Path", names_a_file: false },
        ],
        folders: &[(Base::ProgramFiles, "7-Zip"), (Base::ProgramFilesX86, "7-Zip")],
        by_name: true,
    },
    // 7-Zip's own console build for Linux and macOS.
    Program { name: "7-Zip", syntax: Syntax::SevenZip, lister: "7zz", unpacker: "7zz", registry: &[], folders: &[], by_name: true },
    // NanaZip, a fork of 7-Zip from the Microsoft Store: its console program `NanaZipC`,
    // whose command line is 7-Zip's, as a Store app's alias in `%LOCALAPPDATA%\Microsoft\WindowsApps`
    // (which Windows puts on `PATH`) [hypothesis: not run here; to be checked with NanaZip
    // installed before it is counted as working].
    Program {
        name: "NanaZip",
        syntax: Syntax::SevenZip,
        lister: "NanaZipC",
        unpacker: "NanaZipC",
        registry: &[],
        folders: &[(Base::LocalAppData, r"Microsoft\WindowsApps")],
        by_name: true,
    },
    // WinRAR: its console unpacker `UnRAR.exe` in WinRAR's own folder, whose command line is
    // `unrar`'s [hypothesis: the folder and the registry values (`HKLM\SOFTWARE\WinRAR`,
    // `exe64` and `exe32`, naming `WinRAR.exe`) are not checked here with WinRAR installed].
    Program {
        name: "WinRAR",
        syntax: Syntax::Unrar,
        lister: "UnRAR",
        unpacker: "UnRAR",
        registry: &[
            RegValue { key: r"SOFTWARE\WinRAR", value: "exe64", names_a_file: true },
            RegValue { key: r"SOFTWARE\WinRAR", value: "exe32", names_a_file: true },
        ],
        folders: &[(Base::ProgramFiles, "WinRAR"), (Base::ProgramFilesX86, "WinRAR")],
        by_name: false,
    },
    Program { name: "bsdtar", syntax: Syntax::Bsdtar, lister: "bsdtar", unpacker: "bsdtar", registry: &[], folders: &[], by_name: true },
    Program { name: "The Unarchiver", syntax: Syntax::Unar, lister: "lsar", unpacker: "unar", registry: &[], folders: &[], by_name: true },
    Program { name: "unrar", syntax: Syntax::Unrar, lister: "unrar", unpacker: "unrar", registry: &[], folders: &[], by_name: true },
];

/// A program found: what it is, and the list and unpack programs to run (a full path when it
/// was found at an install place, a bare name for the system to find otherwise).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Found {
    pub name: &'static str,
    pub syntax: Syntax,
    pub lister: OsString,
    pub unpacker: OsString,
}

/// What the lookup asks of the system, so the tests can give their own answers.
pub trait System {
    /// A registry value's text, from `HKLM` then `HKCU` (Windows; `None` elsewhere).
    fn registry(&self, key: &str, value: &str) -> Option<String>;
    /// An environment variable.
    fn var(&self, name: &str) -> Option<OsString>;
    /// Whether a file is there.
    fn is_file(&self, path: &Path) -> bool;
    /// Whether this is Windows (install places and `.exe` names).
    fn windows(&self) -> bool;
}

/// The running system.
pub struct Here;

impl System for Here {
    fn registry(&self, key: &str, value: &str) -> Option<String> {
        registry_text(key, value)
    }
    fn var(&self, name: &str) -> Option<OsString> {
        std::env::var_os(name)
    }
    fn is_file(&self, path: &Path) -> bool {
        path.is_file()
    }
    fn windows(&self) -> bool {
        cfg!(windows)
    }
}

/// The programs to try for `archive`, in order: each program of [`PROGRAMS`] at its install
/// places, then by bare name. A path found twice is tried once.
pub fn find(sys: &dyn System, archive: &Path) -> Vec<Found> {
    let archive = archive.to_string_lossy();
    let beside_archive = parent_windows(&archive).map(|f| normal(Path::new(f)));
    let mut out: Vec<Found> = Vec::new();
    let mut push = |f: Found| {
        if !out.contains(&f) {
            out.push(f);
        }
    };
    for p in PROGRAMS {
        if sys.windows() {
            for folder in install_folders(sys, p) {
                let exe = |stem: &str| PathBuf::from(format!("{}\\{stem}.exe", folder.trim_end_matches(['\\', '/'])));
                let (lister, unpacker) = (exe(p.lister), exe(p.unpacker));
                // Never a program beside the archive (a download folder, a mod's folder).
                if beside_archive.as_ref().is_some_and(|b| *b == normal(Path::new(&folder))) {
                    continue;
                }
                if sys.is_file(&lister) && sys.is_file(&unpacker) {
                    push(Found { name: p.name, syntax: p.syntax, lister: lister.into(), unpacker: unpacker.into() });
                }
            }
        }
        if p.by_name {
            push(Found { name: p.name, syntax: p.syntax, lister: p.lister.into(), unpacker: p.unpacker.into() });
        }
    }
    out
}

/// The folders `p` is looked for in on Windows: the registry's first, then its usual ones.
/// Only absolute paths count. They are Windows paths, kept as text so that the tests read
/// them the same way on any system.
fn install_folders(sys: &dyn System, p: &Program) -> Vec<String> {
    let mut out = Vec::new();
    for r in p.registry {
        let Some(text) = sys.registry(r.key, r.value) else { continue };
        let path = text.trim().trim_matches('"').to_string();
        let folder = if r.names_a_file { parent_windows(&path).map(str::to_string) } else { Some(path) };
        if let Some(f) = folder.filter(|f| is_absolute_windows(Path::new(f))) {
            out.push(f);
        }
    }
    for (base, sub) in p.folders {
        let var = match base {
            Base::ProgramFiles => "ProgramFiles",
            Base::ProgramFilesX86 => "ProgramFiles(x86)",
            Base::LocalAppData => "LOCALAPPDATA",
        };
        if let Some(root) = sys.var(var).map(|r| r.to_string_lossy().into_owned()).filter(|r| is_absolute_windows(Path::new(r))) {
            out.push(format!("{}\\{sub}", root.trim_end_matches(['\\', '/'])));
        }
    }
    out
}

/// The folder of a Windows path (either separator), if it has one.
fn parent_windows(p: &str) -> Option<&str> {
    p.trim_end_matches(['\\', '/']).rsplit_once(['\\', '/']).map(|(folder, _)| folder)
}

/// A Windows path from a drive or a share (`C:\…`, `\\server\…`), whatever the system the
/// tests run on.
fn is_absolute_windows(p: &Path) -> bool {
    let s = p.to_string_lossy();
    let b = s.as_bytes();
    (b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && (b[2] == b'\\' || b[2] == b'/')) || s.starts_with(r"\\")
}

/// A folder's path for comparing: separators one way, no trailing one, case folded (Windows
/// paths are compared without case).
fn normal(p: &Path) -> String {
    p.to_string_lossy().replace('/', "\\").trim_end_matches('\\').to_lowercase()
}

/// What the "no program found" message names: the programs looked for, each once, in order.
pub fn looked_for(sys: &dyn System) -> String {
    let mut installed: Vec<&str> = Vec::new();
    let mut names: Vec<&str> = Vec::new();
    for p in PROGRAMS {
        if sys.windows() && (!p.registry.is_empty() || !p.folders.is_empty()) && !installed.contains(&p.name) {
            installed.push(p.name);
        }
        if p.by_name && !names.contains(&p.lister) {
            names.push(p.lister);
        }
    }
    let list = |v: &[&str]| match v {
        [] => String::new(),
        [one] => (*one).to_string(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    };
    if installed.is_empty() {
        format!("Looked for {} on PATH.", list(&names))
    } else {
        format!("Looked for {} in their install folders, and for {} on PATH and beside the launcher.", list(&installed), list(&names))
    }
}

/// The message when no program that unpacks the archive was found.
pub fn none_found(sys: &dyn System) -> String {
    format!("Could not open that archive: no program that unpacks it was found. {} Install 7-Zip, then try again.", looked_for(sys))
}

/// A `REG_SZ` or `REG_EXPAND_SZ` value from `HKLM` then `HKCU`, in the launcher's own
/// registry view and then the 32-bit one (where a 32-bit installer writes).
#[cfg(windows)]
#[allow(unsafe_code)]
fn registry_text(key: &str, value: &str) -> Option<String> {
    use windows_sys::Win32::System::Registry::*;
    let wide = |s: &str| s.encode_utf16().chain([0]).collect::<Vec<_>>();
    let (key, value) = (wide(key), wide(value));
    for root in [HKEY_LOCAL_MACHINE, HKEY_CURRENT_USER] {
        for view in [0, RRF_SUBKEY_WOW6432KEY] {
            let flags = RRF_RT_REG_SZ | RRF_RT_REG_EXPAND_SZ | view;
            let mut size = 0u32;
            // SAFETY: both strings are terminated and live through the call; a null buffer
            // asks only for the size, written to `size`.
            let r = unsafe { RegGetValueW(root, key.as_ptr(), value.as_ptr(), flags, std::ptr::null_mut(), std::ptr::null_mut(), &mut size) };
            if r != 0 || !(2..=64 * 1024).contains(&size) {
                continue;
            }
            let mut buf = vec![0u16; (size as usize).div_ceil(2)];
            let mut got = size;
            // SAFETY: as above; `buf` holds `size` bytes and `got` says so.
            let r = unsafe { RegGetValueW(root, key.as_ptr(), value.as_ptr(), flags, std::ptr::null_mut(), buf.as_mut_ptr().cast(), &mut got) };
            if r != 0 {
                continue;
            }
            let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
            let text = String::from_utf16_lossy(&buf[..len]);
            if !text.trim().is_empty() {
                return Some(text);
            }
        }
    }
    None
}

#[cfg(not(windows))]
fn registry_text(_key: &str, _value: &str) -> Option<String> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::{HashMap, HashSet};

    /// A made-up Windows: its registry values, variables and files.
    #[derive(Default)]
    struct Fake {
        reg: HashMap<(String, String), String>,
        vars: HashMap<String, String>,
        files: HashSet<String>,
        windows: bool,
    }

    impl Fake {
        fn windows() -> Self {
            let mut f = Fake { windows: true, ..Default::default() };
            f.vars.insert("ProgramFiles".into(), r"C:\Program Files".into());
            f.vars.insert("ProgramFiles(x86)".into(), r"C:\Program Files (x86)".into());
            f.vars.insert("LOCALAPPDATA".into(), r"C:\Users\p\AppData\Local".into());
            f
        }
        fn file(mut self, p: &str) -> Self {
            self.files.insert(normal(Path::new(p)));
            self
        }
        fn reg(mut self, key: &str, value: &str, text: &str) -> Self {
            self.reg.insert((key.into(), value.into()), text.into());
            self
        }
    }

    impl System for Fake {
        fn registry(&self, key: &str, value: &str) -> Option<String> {
            self.reg.get(&(key.to_string(), value.to_string())).cloned()
        }
        fn var(&self, name: &str) -> Option<OsString> {
            self.vars.get(name).map(OsString::from)
        }
        fn is_file(&self, path: &Path) -> bool {
            self.files.contains(&normal(path))
        }
        fn windows(&self) -> bool {
            self.windows
        }
    }

    fn paths(found: &[Found]) -> Vec<String> {
        found.iter().map(|f| f.lister.to_string_lossy().replace('/', "\\")).collect()
    }

    const ARCHIVE: &str = r"C:\Users\p\Downloads\Mod.7z";

    #[test]
    fn seven_zip_is_found_from_the_registry_before_its_usual_folder_and_its_name() {
        let sys = Fake::windows().reg(r"SOFTWARE\7-Zip", "Path64", r"D:\Tools\7-Zip\").file(r"D:\Tools\7-Zip\7z.exe").file(r"C:\Program Files\7-Zip\7z.exe");
        let p = paths(&find(&sys, Path::new(ARCHIVE)));
        assert_eq!(&p[..3], [r"D:\Tools\7-Zip\7z.exe", r"C:\Program Files\7-Zip\7z.exe", "7z"]);
    }

    #[test]
    fn seven_zip_is_found_in_program_files_with_no_registry_value() {
        let sys = Fake::windows().file(r"C:\Program Files (x86)\7-Zip\7z.exe");
        let found = find(&sys, Path::new(ARCHIVE));
        assert_eq!(paths(&found)[0], r"C:\Program Files (x86)\7-Zip\7z.exe");
        assert_eq!(found[0].syntax, Syntax::SevenZip);
        assert_eq!(found[0].unpacker, found[0].lister);
    }

    #[test]
    fn winrar_is_found_by_the_folder_of_its_program_and_unpacks_with_unrar() {
        let sys = Fake::windows().reg(r"SOFTWARE\WinRAR", "exe64", r"E:\WinRAR\WinRAR.exe").file(r"E:\WinRAR\UnRAR.exe");
        let found = find(&sys, Path::new(r"C:\Users\p\Downloads\Mod.rar"));
        let w = found.iter().find(|f| f.name == "WinRAR").expect("WinRAR found");
        assert_eq!(w.lister.to_string_lossy().replace('/', "\\"), r"E:\WinRAR\UnRAR.exe");
        assert_eq!(w.syntax, Syntax::Unrar);
        // WinRAR's folder is not on PATH: its program is never asked for by name.
        assert!(!found.iter().any(|f| f.lister == "UnRAR"));
    }

    #[test]
    fn a_registry_value_that_is_not_an_absolute_path_is_ignored() {
        let sys = Fake::windows().reg(r"SOFTWARE\7-Zip", "Path64", r"7-Zip").file(r"7-Zip\7z.exe");
        assert_eq!(paths(&find(&sys, Path::new(ARCHIVE)))[0], "7z");
    }

    #[test]
    fn a_program_in_the_archives_own_folder_is_never_run() {
        let sys = Fake::windows().reg(r"SOFTWARE\7-Zip", "Path64", r"C:\Users\p\Downloads").file(r"C:\Users\p\Downloads\7z.exe");
        let p = paths(&find(&sys, Path::new(ARCHIVE)));
        assert!(!p.iter().any(|x| x.to_lowercase().starts_with(r"c:\users\p\downloads")), "{p:?}");
    }

    #[test]
    fn nothing_installed_leaves_the_names_in_the_old_order() {
        let p = paths(&find(&Fake::windows(), Path::new(ARCHIVE)));
        assert_eq!(p, ["7z", "7zz", "NanaZipC", "bsdtar", "lsar", "unrar"]);
        let elsewhere = Fake::default();
        assert_eq!(paths(&find(&elsewhere, Path::new("/home/p/Mod.7z"))), ["7z", "7zz", "NanaZipC", "bsdtar", "lsar", "unrar"]);
    }

    #[test]
    fn the_order_is_the_tables_and_a_path_is_tried_once() {
        let sys = Fake::windows()
            .reg(r"SOFTWARE\7-Zip", "Path64", r"C:\Program Files\7-Zip")
            .reg(r"SOFTWARE\7-Zip", "Path", r"C:\Program Files\7-Zip\")
            .file(r"C:\Program Files\7-Zip\7z.exe")
            .file(r"C:\Program Files\WinRAR\UnRAR.exe");
        let p = paths(&find(&sys, Path::new(ARCHIVE)));
        assert_eq!(p.iter().filter(|x| x.as_str() == r"C:\Program Files\7-Zip\7z.exe").count(), 1, "{p:?}");
        let seven = p.iter().position(|x| x == r"C:\Program Files\7-Zip\7z.exe").unwrap();
        let rar = p.iter().position(|x| x == r"C:\Program Files\WinRAR\UnRAR.exe").unwrap();
        assert!(seven < rar);
    }

    #[test]
    fn the_message_says_what_was_looked_for() {
        let m = none_found(&Fake::windows());
        assert!(m.contains("7-Zip, NanaZip and WinRAR in their install folders"), "{m}");
        assert!(m.contains("7z, 7zz, NanaZipC, bsdtar, lsar and unrar on PATH"), "{m}");
        let m = none_found(&Fake::default());
        assert!(m.contains("Looked for 7z, 7zz, NanaZipC, bsdtar, lsar and unrar on PATH."), "{m}");
        assert!(!m.contains("install folders"), "{m}");
    }
}

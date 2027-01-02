//! Whether this Windows build runs on a Windows on Arm PC (#10017), and whether as an x64
//! program under Windows' emulation: a graphics driver there is another one than on an x64
//! PC, so the run log says so at the start, and a crash report repeats it.
//!
//! `IsWow64Process2` gives the machine Windows itself runs on, `IMAGE_FILE_MACHINE_ARM64` on
//! such a PC [documented: windows-sys 0.61, the function's and the constant's declarations;
//! hypothesis: that it answers so to an emulated x64 program too, which
//! `GetNativeSystemInfo` is not relied on for; not run on an Arm PC yet]. It is looked up,
//! not linked: a Windows without it would refuse to start the game over a missing import.

use std::sync::OnceLock;

/// `IMAGE_FILE_MACHINE_ARM64` [documented: windows-sys 0.61, `SystemInformation`].
#[cfg_attr(not(windows), allow(dead_code))]
const ARM64: u16 = 0xAA64;

/// What the log and the crash reports say of an Arm PC; `None` on any other.
static SAID: OnceLock<Option<&'static str>> = OnceLock::new();

/// Look once, at the start: the crash handler only reads it ([`said`]).
pub fn install() {
    let _ = SAID.set(native_machine().and_then(|m| describe(m, cfg!(target_arch = "aarch64"))));
}

/// What to say of the Arm PC the game runs on, once [`install`] has looked.
pub fn said() -> Option<&'static str> {
    SAID.get().copied().flatten()
}

/// What to say of a PC whose Windows runs on `native`, for a build made for Arm64 or not.
fn describe(native: u16, arm_build: bool) -> Option<&'static str> {
    match (native == ARM64, arm_build) {
        (false, _) => None,
        (true, true) => Some("Windows on Arm; NVForever runs as an Arm64 program"),
        (true, false) => Some("Windows on Arm; NVForever is an x64 program and runs under emulation"),
    }
}

/// The machine Windows itself runs on.
#[cfg(windows)]
fn native_machine() -> Option<u16> {
    use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    type IsWow64Process2 = unsafe extern "system" fn(windows_sys::Win32::Foundation::HANDLE, *mut u16, *mut u16) -> i32;
    let name: Vec<u16> = "kernel32.dll".encode_utf16().chain(Some(0)).collect();
    // SAFETY: a NUL-terminated wide string; kernel32 is loaded in every Windows process, and
    // the handle is not freed (GetModuleHandleW takes no reference).
    let kernel32 = unsafe { GetModuleHandleW(name.as_ptr()) };
    if kernel32.is_null() {
        return None;
    }
    // SAFETY: a valid module handle and a NUL-terminated ANSI name.
    let f = unsafe { GetProcAddress(kernel32, c"IsWow64Process2".as_ptr().cast()) }?;
    // SAFETY: the export's signature, as windows-sys declares it (a BOOL is an i32, an
    // IMAGE_FILE_MACHINE a u16).
    let f = unsafe { std::mem::transmute::<unsafe extern "system" fn() -> isize, IsWow64Process2>(f) };
    let (mut process, mut native) = (0u16, 0u16);
    // SAFETY: this process's own pseudo handle, and two values to write.
    (unsafe { f(GetCurrentProcess(), &mut process, &mut native) } != 0).then_some(native)
}

#[cfg(not(windows))]
fn native_machine() -> Option<u16> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `IMAGE_FILE_MACHINE_AMD64`.
    const X64: u16 = 0x8664;

    #[test]
    fn only_an_arm_pc_is_named_and_emulation_only_for_an_x64_build() {
        assert_eq!((describe(X64, false), describe(0, false)), (None, None));
        assert!(describe(ARM64, false).unwrap().contains("x64 program and runs under emulation"));
        assert!(!describe(ARM64, true).unwrap().contains("emulation"));
    }

    #[cfg(windows)]
    #[test]
    fn windows_says_which_machine_it_runs_on() {
        assert_eq!(ARM64, windows_sys::Win32::System::SystemInformation::IMAGE_FILE_MACHINE_ARM64);
        assert!(matches!(native_machine(), Some(X64 | ARM64)));
    }
}

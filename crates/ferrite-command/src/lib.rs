//! Starting other programs without a console window appearing on Windows.
//!
//! Windows gives a console program (`java.exe`, `git.exe`) the console of
//! the program that starts it, and opens a new console window when there
//! is none. The desktop app has none, so each such program would flash a
//! terminal, or keep one open for as long as it runs.
//!
//! Every program Ferrite starts comes from [`command`] (`clippy.toml`
//! refuses `Command::new` elsewhere) or uses [`creation_flags`]. Whether
//! to hide the window is decided by whether this process has a console:
//! started from a terminal, programs keep sharing it, so that Ctrl+C
//! reaches them and they can ask questions there.

use std::ffi::OsStr;
use std::process::Command;

/// A [`Command`] for `program` that opens no console window.
///
/// Calling `CommandExt::creation_flags` on it would undo that.
#[allow(clippy::disallowed_methods)]
pub fn command(program: impl AsRef<OsStr>) -> Command {
    #[allow(unused_mut)]
    let mut cmd = Command::new(program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(creation_flags());
    }
    cmd
}

/// Whether programs are started with a console nobody can see, so that
/// one asking a question on it would wait forever. Never the case outside
/// Windows.
pub fn hides_console() -> bool {
    #[cfg(windows)]
    return !has_console();
    #[cfg(not(windows))]
    false
}

/// The `CreateProcessW` flags that keep a console window from opening,
/// for code that cannot use [`command`].
#[cfg(windows)]
pub fn creation_flags() -> u32 {
    // Not DETACHED_PROCESS: a program without any console would make the
    // programs it starts itself (git starts ssh) open a window.
    if hides_console() {
        windows_sys::Win32::System::Threading::CREATE_NO_WINDOW
    } else {
        0
    }
}

#[cfg(windows)]
fn has_console() -> bool {
    let mut id = 0;
    // SAFETY: a buffer for one id, as the count says.
    unsafe { windows_sys::Win32::System::Console::GetConsoleProcessList(&mut id, 1) != 0 }
}

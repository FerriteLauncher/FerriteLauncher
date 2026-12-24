//! Where the user's browser puts downloads.
//!
//! The folder has another name on many Linux systems (`ダウンロード`,
//! `Téléchargements`) and can be moved to another drive on Windows, so the
//! system is asked. macOS shows a translated name, but it is always
//! `~/Downloads` on disk.

use std::path::PathBuf;

/// The user's Downloads folder, if there is one.
pub fn downloads_folder() -> Option<PathBuf> {
    let home = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
        .filter(|h| !h.is_empty())
        .map(PathBuf::from);
    named_by_system(home.as_deref())
        .filter(|d| d.is_dir())
        .or_else(|| home.map(|h| h.join("Downloads")).filter(|d| d.is_dir()))
}

#[cfg(all(unix, not(target_os = "macos")))]
fn named_by_system(home: Option<&std::path::Path>) -> Option<PathBuf> {
    let home = home?;
    let config = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|c| c.is_absolute())
        .unwrap_or_else(|| home.join(".config"));
    let text = std::fs::read_to_string(config.join("user-dirs.dirs")).ok()?;
    from_user_dirs(&text, home)
}

/// The download folder in the text of a `user-dirs.dirs`, which holds
/// lines like `XDG_DOWNLOAD_DIR="$HOME/Downloads"`. A folder set to the
/// home folder itself means that there is none.
#[cfg(all(unix, any(not(target_os = "macos"), test)))]
fn from_user_dirs(text: &str, home: &std::path::Path) -> Option<PathBuf> {
    let value = text
        .lines()
        .filter_map(|l| {
            let value = l.trim().strip_prefix("XDG_DOWNLOAD_DIR")?.trim_start();
            value.strip_prefix('=')?.trim().strip_prefix('"')
        })
        .next_back()?;
    // The rest up to the closing quote; `\` takes the next character as it
    // is.
    let mut path = String::new();
    let mut chars = value.chars();
    loop {
        match chars.next()? {
            '"' => break,
            '\\' => path.push(chars.next()?),
            c => path.push(c),
        }
    }
    let path = match path.strip_prefix("$HOME/") {
        Some(rest) => home.join(rest),
        None => PathBuf::from(path),
    };
    (path.is_absolute() && path.components().ne(home.components())).then_some(path)
}

#[cfg(windows)]
fn named_by_system(_home: Option<&std::path::Path>) -> Option<PathBuf> {
    use std::os::windows::ffi::OsStringExt as _;
    use windows_sys::Win32::System::Com::CoTaskMemFree;
    use windows_sys::Win32::UI::Shell::{FOLDERID_Downloads, SHGetKnownFolderPath};

    let mut text = std::ptr::null_mut();
    // SAFETY: both pointers are valid for the call; a null token means the
    // current user.
    let result =
        unsafe { SHGetKnownFolderPath(&FOLDERID_Downloads, 0, std::ptr::null_mut(), &mut text) };
    let path = (result >= 0 && !text.is_null()).then(|| {
        // SAFETY: on success `text` is a wide string that ends with a zero.
        let wide = unsafe {
            let len = (0..).take_while(|&i| *text.add(i) != 0).count();
            std::slice::from_raw_parts(text, len)
        };
        PathBuf::from(std::ffi::OsString::from_wide(wide))
    });
    // SAFETY: the call gave the string to us to free, also when it failed.
    unsafe { CoTaskMemFree(text.cast()) };
    path
}

#[cfg(target_os = "macos")]
fn named_by_system(_home: Option<&std::path::Path>) -> Option<PathBuf> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    #[test]
    fn windows_names_a_folder() {
        assert!(named_by_system(None).unwrap().is_absolute());
    }

    #[cfg(unix)]
    #[test]
    fn user_dirs() {
        let get = |text: &str| from_user_dirs(text, std::path::Path::new("/home/yu"));
        let some = |p: &str| Some(PathBuf::from(p));
        assert_eq!(
            get("# a comment\nXDG_DESKTOP_DIR=\"$HOME/デスクトップ\"\n\
                 XDG_DOWNLOAD_DIR=\"$HOME/ダウンロード\"\n"),
            some("/home/yu/ダウンロード")
        );
        assert_eq!(
            get("  XDG_DOWNLOAD_DIR = \"/data/my \\\"dl\\\"\" "),
            some("/data/my \"dl\"")
        );
        // Switched off.
        assert_eq!(get("XDG_DOWNLOAD_DIR=\"$HOME/\""), None);
        assert_eq!(get("XDG_DOWNLOAD_DIR=\"$HOME\""), None);
        // Not what the format allows.
        assert_eq!(get("XDG_DOWNLOAD_DIR=\"dl\""), None);
        assert_eq!(get("XDG_DOWNLOAD_DIR=\"$HOME/dl"), None);
        assert_eq!(get("#XDG_DOWNLOAD_DIR=\"/dl\""), None);
        assert_eq!(get(""), None);
    }
}

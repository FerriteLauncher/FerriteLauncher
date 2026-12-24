//! Where the system keeps what programs keep: the folders in which other
//! launchers are looked for.

use std::path::{Path, PathBuf};

/// The user's folders. Each can be a made-up one in tests.
#[derive(Debug, Clone, Default)]
pub struct Places {
    pub home: PathBuf,
    /// `%APPDATA%`, `~/Library/Application Support` or `~/.local/share`.
    pub data: PathBuf,
    /// `%LOCALAPPDATA%`; the same as `data` elsewhere.
    pub local_data: PathBuf,
    /// Where documents are, which people move (to OneDrive, for example).
    pub documents: Vec<PathBuf>,
    /// Folders that launchers were told to use in the environment:
    /// `PRISMLAUNCHER_DATA_DIR` and the like.
    pub told: Vec<(&'static str, PathBuf)>,
}

/// Variables that move the data of a launcher elsewhere.
pub(crate) const PRISM_VARIABLE: &str = "PRISMLAUNCHER_DATA_DIR";
pub(crate) const MODRINTH_VARIABLE: &str = "THESEUS_CONFIG_DIR";
pub(crate) const GDLAUNCHER_VARIABLE: &str = "GDL_RUNTIME_PATH";

fn variable(name: &str) -> Option<PathBuf> {
    std::env::var_os(name)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
}

impl Places {
    /// Those of the current user; `None` when the system does not tell.
    pub fn of_user() -> Option<Places> {
        let home = variable(if cfg!(windows) { "USERPROFILE" } else { "HOME" })?;
        let (data, local_data) = if cfg!(windows) {
            let roaming = variable("APPDATA").unwrap_or_else(|| home.join("AppData/Roaming"));
            let local = variable("LOCALAPPDATA").unwrap_or_else(|| home.join("AppData/Local"));
            (roaming, local)
        } else if cfg!(target_os = "macos") {
            let data = home.join("Library/Application Support");
            (data.clone(), data)
        } else {
            let data = variable("XDG_DATA_HOME").unwrap_or_else(|| home.join(".local/share"));
            (data.clone(), data)
        };
        let mut documents: Vec<PathBuf> = documents_by_system(&home).into_iter().collect();
        let usual = home.join("Documents");
        if !documents.contains(&usual) {
            documents.push(usual);
        }
        let told = [PRISM_VARIABLE, MODRINTH_VARIABLE, GDLAUNCHER_VARIABLE]
            .into_iter()
            .filter_map(|name| Some((name, variable(name)?)))
            .collect();
        Some(Places {
            home,
            data,
            local_data,
            documents,
            told,
        })
    }

    pub(crate) fn told(&self, name: &str) -> Option<PathBuf> {
        self.told
            .iter()
            .find(|(n, _)| *n == name)
            .map(|(_, path)| path.clone())
    }
}

/// The documents folder, whose name follows the system's language on Linux
/// and which can be anywhere on Windows.
#[cfg(all(unix, not(target_os = "macos")))]
fn documents_by_system(home: &Path) -> Option<PathBuf> {
    let config = variable("XDG_CONFIG_HOME").unwrap_or_else(|| home.join(".config"));
    let text = std::fs::read_to_string(config.join("user-dirs.dirs")).ok()?;
    documents_in(&text, home)
}

/// The folder in the line `XDG_DOCUMENTS_DIR="$HOME/Documents"`.
#[cfg(all(unix, any(not(target_os = "macos"), test)))]
fn documents_in(text: &str, home: &Path) -> Option<PathBuf> {
    let value = text
        .lines()
        .filter_map(|l| l.trim().strip_prefix("XDG_DOCUMENTS_DIR=\""))
        .filter_map(|l| l.strip_suffix('"'))
        .next_back()?;
    let path = match value.strip_prefix("$HOME/") {
        Some(rest) => home.join(rest),
        None => PathBuf::from(value),
    };
    path.is_absolute().then_some(path)
}

#[cfg(target_os = "macos")]
fn documents_by_system(_home: &Path) -> Option<PathBuf> {
    None
}

#[cfg(windows)]
fn documents_by_system(_home: &Path) -> Option<PathBuf> {
    use std::os::windows::ffi::OsStringExt as _;
    use windows_sys::Win32::System::Com::CoTaskMemFree;
    use windows_sys::Win32::UI::Shell::{FOLDERID_Documents, SHGetKnownFolderPath};

    let mut text = std::ptr::null_mut();
    // SAFETY: both pointers are valid for the call; a null token means the
    // current user.
    let result =
        unsafe { SHGetKnownFolderPath(&FOLDERID_Documents, 0, std::ptr::null_mut(), &mut text) };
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_users_own() {
        let places = Places::of_user().unwrap();
        assert!(places.home.is_absolute());
        assert!(!places.documents.is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn documents_with_another_name() {
        let get = |text: &str| documents_in(text, Path::new("/home/yu"));
        assert_eq!(
            get("XDG_DESKTOP_DIR=\"$HOME/x\"\nXDG_DOCUMENTS_DIR=\"$HOME/ドキュメント\"\n"),
            Some("/home/yu/ドキュメント".into())
        );
        assert_eq!(
            get("XDG_DOCUMENTS_DIR=\"/data/docs\""),
            Some("/data/docs".into())
        );
        assert_eq!(get("XDG_DOCUMENTS_DIR=\"docs\""), None);
        assert_eq!(get(""), None);
    }
}

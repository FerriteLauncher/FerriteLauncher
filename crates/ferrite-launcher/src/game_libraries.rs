//! Libraries of the system that the game opens by name while it runs, on
//! Linux.
//!
//! GLFW, which makes the game's window, opens libXcursor and libXi itself
//! when it runs on X11, and goes on without them without a word. Without
//! libXcursor it cannot hide the pointer, so the pointer stays in the middle
//! of the game, and Xwayland (also under xwayland-satellite) holds the
//! pointer in the window only while it is hidden. Without libXi the view is
//! turned by moving the pointer back to the middle after each move, which
//! goes wrong under Xwayland.
//!
//! * The Nix package lists folders of such libraries in
//!   [`LIBRARY_PATH_VARIABLE`]. A folder that holds one of [`OPENED`] that
//!   the game would not find otherwise goes in front of the game's
//!   `LD_LIBRARY_PATH`. Folders whose libraries the system already has are
//!   left out, so that the system's own libraries, made for its own glibc,
//!   stay in use.
//! * When the game would still miss libXcursor or libXi, the launch log
//!   says so ([`GameLibraries::warnings`]).

use std::collections::HashSet;
use std::ffi::OsString;
use std::path::{Path, PathBuf};

/// Folders, separated by `:`, of libraries for the game. The Nix package
/// sets it; the folders are used only where the system lacks a library.
pub const LIBRARY_PATH_VARIABLE: &str = "FERRITE_GAME_LIBRARY_PATH";

/// What the game is given, and what it will still miss.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct GameLibraries {
    /// The game's `LD_LIBRARY_PATH`, when it differs from the launcher's.
    pub library_path: Option<String>,
    /// One line for the launch log about each library the game will miss.
    pub warnings: Vec<String>,
}

/// Libraries that the game, its libraries and common mods open by name.
const OPENED: &[&str] = &[
    // GLFW on X11
    "libX11.so.6",
    "libX11-xcb.so.1",
    "libXcursor.so.1",
    "libXext.so.6",
    "libXi.so.6",
    "libXinerama.so.1",
    "libXrandr.so.2",
    "libXxf86vm.so.1",
    // OpenGL
    "libGL.so.1",
    "libGLX.so.0",
    "libEGL.so.1",
    // GLFW on Wayland
    "libwayland-client.so.0",
    "libwayland-cursor.so.0",
    "libwayland-egl.so.1",
    "libxkbcommon.so.0",
    "libdecor-0.so.0",
    // OpenAL
    "libasound.so.2",
    "libjack.so.0",
    "libpulse.so.0",
    "libpipewire-0.3.so.0",
    // OSHI, Vulkan and the narrator
    "libudev.so.1",
    "libvulkan.so.1",
    "libflite.so.1",
    // natives of mods
    "libstdc++.so.6",
    "libgcc_s.so.1",
];

/// Libraries that GLFW does without in silence, and what goes wrong then.
const SILENT: &[(&str, &str, &str)] = &[
    (
        "libXcursor.so.1",
        "libxcursor",
        "the pointer stays visible in the game",
    ),
    (
        "libXi.so.6",
        "libxi",
        "turning the view with the mouse can jump or stop under Xwayland",
    ),
];

/// The environment and files of this computer, read for a launch with the
/// Java at `java`.
pub fn for_java(java: &Path) -> GameLibraries {
    let java = std::fs::canonicalize(java).unwrap_or_else(|_| java.to_owned());
    let cache = if java.starts_with("/nix/store") {
        // Java built by Nix has a glibc of Nix, which reads neither the
        // system's cache nor its folders.
        None
    } else {
        Some(std::fs::read("/etc/ld.so.cache").unwrap_or_default())
    };
    plan(&|name| std::env::var_os(name), cache.as_deref())
}

/// [`for_java`] with the environment from `var`, and the system's cache of
/// libraries (`None`: the game's loader uses no system folders).
fn plan(var: &dyn Fn(&str) -> Option<OsString>, cache: Option<&[u8]>) -> GameLibraries {
    let inherited = paths(var("LD_LIBRARY_PATH"));
    let mut search = Search {
        folders: inherited.clone(),
        known: HashSet::new(),
    };
    // nix-ld gives programs that are not built for NixOS these folders.
    search.folders.extend(paths(var("NIX_LD_LIBRARY_PATH")));
    if let Some(cache) = cache {
        search.known = cached_names(cache);
        search.folders.extend(system_folders());
    }

    let mut added = Vec::new();
    for folder in paths(var(LIBRARY_PATH_VARIABLE)) {
        if !folder.is_absolute() || added.contains(&folder) {
            continue;
        }
        let lacks = |name: &String| OPENED.contains(&name.as_str()) && !search.finds(name);
        if sonames(&folder).iter().any(lacks) {
            added.push(folder);
        }
    }
    search.folders.extend(added.iter().cloned());

    let library_path = if added.is_empty() {
        None
    } else {
        std::env::join_paths(added.iter().chain(&inherited))
            .ok()
            .and_then(|p| p.into_string().ok())
    };

    let x11 = var("DISPLAY").is_some_and(|d| !d.is_empty());
    let missing: Vec<_> = SILENT
        .iter()
        .filter(|(name, _, _)| x11 && !search.finds(name))
        .collect();
    let warnings = missing
        .iter()
        .map(|(name, package, what)| {
            format!(
                "the game will not find {name}, so {what}. Install the system's {package} package; on NixOS, add {package} to programs.nix-ld.libraries or use Ferrite's flake"
            )
        })
        .collect();
    GameLibraries {
        library_path,
        warnings,
    }
}

/// Where the game's loader would look for a library.
struct Search {
    folders: Vec<PathBuf>,
    /// File names of the libraries in the system's cache.
    known: HashSet<String>,
}

impl Search {
    fn finds(&self, name: &str) -> bool {
        self.known.contains(name) || self.folders.iter().any(|f| f.join(name).exists())
    }
}

fn paths(value: Option<OsString>) -> Vec<PathBuf> {
    value
        .map(|v| {
            std::env::split_paths(&v)
                .filter(|p| !p.as_os_str().is_empty())
                .collect()
        })
        .unwrap_or_default()
}

/// The folders glibc looks in after its cache.
fn system_folders() -> Vec<PathBuf> {
    let triplet = format!("{}-linux-gnu", std::env::consts::ARCH);
    ["/lib64", "/usr/lib64", "/lib", "/usr/lib"]
        .into_iter()
        .map(PathBuf::from)
        .chain([
            Path::new("/lib").join(&triplet),
            Path::new("/usr/lib").join(&triplet),
        ])
        .collect()
}

/// The file names of the libraries in `/etc/ld.so.cache` whose files are
/// there. The cache is a list of names and paths ended by zero bytes, with
/// numbers in between; only the paths are read.
fn cached_names(cache: &[u8]) -> HashSet<String> {
    cache
        .split(|b| *b == 0)
        // Numbers can stand right before a path, with no zero between.
        .filter_map(|s| s.get(s.iter().position(|b| *b == b'/')?..))
        .filter_map(|s| std::str::from_utf8(s).ok())
        .filter(|p| Path::new(p).exists())
        .filter_map(|p| Some(Path::new(p).file_name()?.to_str()?.to_owned()))
        .collect()
}

/// The names that programs open the libraries in `folder` by:
/// `libname.so.N`.
fn sonames(folder: &Path) -> Vec<String> {
    let Ok(entries) = std::fs::read_dir(folder) else {
        return Vec::new();
    };
    let mut names: Vec<String> = entries
        .flatten()
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|name| is_soname(name))
        .collect();
    names.sort();
    names
}

fn is_soname(name: &str) -> bool {
    name.starts_with("lib")
        && name
            .rsplit_once(".so.")
            .is_some_and(|(_, v)| !v.is_empty() && v.bytes().all(|b| b.is_ascii_digit()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::fs;

    fn env(pairs: &[(&str, &Path)]) -> impl Fn(&str) -> Option<OsString> + use<> {
        let map: HashMap<String, OsString> = pairs
            .iter()
            .map(|(k, v)| ((*k).to_owned(), v.as_os_str().to_owned()))
            .collect();
        move |k| map.get(k).cloned()
    }

    fn library(folder: &Path, name: &str) {
        fs::create_dir_all(folder).unwrap();
        fs::write(folder.join(name), b"").unwrap();
    }

    #[test]
    fn sonames_are_names_with_one_number() {
        assert!(is_soname("libXcursor.so.1"));
        assert!(is_soname("libpipewire-0.3.so.0"));
        assert!(!is_soname("libXcursor.so.1.0.2"));
        assert!(!is_soname("libXcursor.so"));
        assert!(!is_soname("libXcursor.la"));
        assert!(!is_soname("Xcursor.so.1"));
    }

    #[test]
    fn folders_of_missing_libraries_go_first() {
        let dir = tempfile::tempdir().unwrap();
        let nix_x = dir.path().join("x/lib");
        let nix_sound = dir.path().join("sound/lib");
        let system = dir.path().join("system");
        library(&nix_x, "libXcursor.so.1");
        library(&nix_x, "libXcursor.so.1.0.2");
        library(&nix_sound, "libpulse.so.0");
        library(&system, "libpulse.so.0");
        let ours = std::env::join_paths([&nix_x, &nix_sound]).unwrap();
        let got = plan(
            &env(&[
                (LIBRARY_PATH_VARIABLE, Path::new(&ours)),
                ("LD_LIBRARY_PATH", &system),
            ]),
            None,
        );
        let want = std::env::join_paths([&nix_x, &system]).unwrap();
        assert_eq!(got.library_path.as_deref(), want.to_str());
    }

    #[test]
    fn libraries_the_game_does_not_open_are_not_counted() {
        let dir = tempfile::tempdir().unwrap();
        let gcc = dir.path().join("gcc");
        let system = dir.path().join("system");
        library(&gcc, "libstdc++.so.6");
        library(&gcc, "libasan.so.8");
        library(&system, "libstdc++.so.6");
        let got = plan(
            &env(&[(LIBRARY_PATH_VARIABLE, &gcc), ("LD_LIBRARY_PATH", &system)]),
            None,
        );
        assert_eq!(got.library_path, None);
    }

    #[test]
    fn nothing_changes_when_the_system_has_everything() {
        let dir = tempfile::tempdir().unwrap();
        let nix = dir.path().join("nix");
        let system = dir.path().join("system");
        for name in ["libXcursor.so.1", "libXi.so.6"] {
            library(&nix, name);
            library(&system, name);
        }
        let got = plan(
            &env(&[
                (LIBRARY_PATH_VARIABLE, &nix),
                ("NIX_LD_LIBRARY_PATH", &system),
                ("DISPLAY", Path::new(":0")),
            ]),
            None,
        );
        assert_eq!(got, GameLibraries::default());
    }

    #[test]
    fn missing_libraries_are_told_on_x11_only() {
        let dir = tempfile::tempdir().unwrap();
        let system = dir.path().join("system");
        library(&system, "libXi.so.6");
        let got = plan(
            &env(&[("LD_LIBRARY_PATH", &system), ("DISPLAY", Path::new(":1"))]),
            None,
        );
        assert_eq!(got.library_path, None);
        assert_eq!(got.warnings.len(), 1);
        assert!(got.warnings[0].contains("libXcursor.so.1"), "{got:?}");
        assert!(got.warnings[0].contains("pointer stays visible"), "{got:?}");

        let wayland = plan(&env(&[("LD_LIBRARY_PATH", &system)]), None);
        assert!(wayland.warnings.is_empty());
    }

    #[test]
    fn libraries_we_add_are_not_missing() {
        let dir = tempfile::tempdir().unwrap();
        let nix = dir.path().join("nix");
        library(&nix, "libXcursor.so.1");
        library(&nix, "libXi.so.6");
        let got = plan(
            &env(&[(LIBRARY_PATH_VARIABLE, &nix), ("DISPLAY", Path::new(":0"))]),
            None,
        );
        assert_eq!(got.library_path.as_deref(), nix.to_str());
        assert!(got.warnings.is_empty(), "{got:?}");
    }

    #[test]
    fn the_cache_counts_unless_java_comes_from_nix() {
        let dir = tempfile::tempdir().unwrap();
        let system = dir.path().join("usr/lib");
        library(&system, "libXcursor.so.1");
        let nix = dir.path().join("nix");
        library(&nix, "libXcursor.so.1");
        // Names and paths as in the cache, with a number glued in front.
        let mut cache = b"glibc-ld.so.cache1.1\0libXcursor.so.1\0\x07".to_vec();
        cache.extend_from_slice(system.join("libXcursor.so.1").to_str().unwrap().as_bytes());
        cache.push(0);
        let vars = env(&[(LIBRARY_PATH_VARIABLE, &nix)]);
        assert_eq!(plan(&vars, Some(&cache)).library_path, None);
        assert_eq!(
            plan(&vars, None).library_path.as_deref(),
            nix.to_str(),
            "Java from Nix does not read the cache"
        );
    }
}

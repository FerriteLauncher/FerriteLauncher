//! Sandbox levels and the access policy of a sandboxed game.
//!
//! This crate decides *what* a sandboxed game may touch: which paths it
//! may read, execute or write, which devices and UNIX sockets it needs,
//! whether it may use the network, which environment variables it sees
//! and which JVM arguments move its scratch files into its own
//! directory. It does not enforce anything: `ferrite-confine` turns a
//! [`Policy`] into kernel restrictions with the backend of the running OS.
//!
//! Building a policy does no I/O. Everything it needs from the running
//! system is captured in a [`Host`], so policies can be tested for any OS
//! on any OS.

use std::fmt;
use std::net::{IpAddr, SocketAddr};
use std::path::{Path, PathBuf};
use std::str::FromStr;

use ferrite_paths::NOTES_DIR;
use serde::{Deserialize, Serialize};

/// Name of the directory inside [`NOTES_DIR`] of the game directory that
/// holds the sandbox's private temporary, home and native library
/// directories.
pub const PRIVATE_DIR: &str = "sandbox";

/// How strongly a game is isolated from the rest of the system.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SandboxLevel {
    /// No isolation: the game runs like any other program of the user.
    #[default]
    Off,
    /// The game may only read what it needs to run and only write to its
    /// own game directory. The network stays available, so multiplayer
    /// and skins work.
    Filesystem,
    /// Like [`Filesystem`](Self::Filesystem), and the game may not open
    /// IP network connections at all.
    Strict,
}

impl SandboxLevel {
    pub const ALL: [SandboxLevel; 3] = [
        SandboxLevel::Off,
        SandboxLevel::Filesystem,
        SandboxLevel::Strict,
    ];

    /// The lowercase key used in files and on the command line.
    pub fn key(self) -> &'static str {
        match self {
            SandboxLevel::Off => "off",
            SandboxLevel::Filesystem => "filesystem",
            SandboxLevel::Strict => "strict",
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            SandboxLevel::Off => "Off",
            SandboxLevel::Filesystem => "Filesystem",
            SandboxLevel::Strict => "Strict",
        }
    }

    /// One line describing the level, for help texts and settings pages.
    pub fn description(self) -> &'static str {
        match self {
            SandboxLevel::Off => "no isolation",
            SandboxLevel::Filesystem => {
                "files limited to the game directory and what the game needs; network allowed"
            }
            SandboxLevel::Strict => "files limited like filesystem, and no network",
        }
    }

    pub fn is_enabled(self) -> bool {
        self != SandboxLevel::Off
    }

    pub fn blocks_network(self) -> bool {
        self == SandboxLevel::Strict
    }
}

impl fmt::Display for SandboxLevel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.key())
    }
}

impl FromStr for SandboxLevel {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        SandboxLevel::ALL
            .into_iter()
            .find(|l| l.key().eq_ignore_ascii_case(s))
            .ok_or_else(|| {
                format!("unknown sandbox level {s:?} (expected off, filesystem or strict)")
            })
    }
}

/// The operating system a policy is built for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HostOs {
    Linux,
    MacOs,
    Windows,
    Other,
}

impl HostOs {
    pub fn current() -> Self {
        if cfg!(target_os = "linux") {
            HostOs::Linux
        } else if cfg!(target_os = "macos") {
            HostOs::MacOs
        } else if cfg!(windows) {
            HostOs::Windows
        } else {
            HostOs::Other
        }
    }
}

/// What the game may do with a path (and everything below it).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Access {
    /// Read files and list directories.
    Read,
    /// Read and execute programs.
    ReadExec,
    /// Read, write, create, rename and delete. Never execute.
    ReadWrite,
    /// See the names of what is in a directory, and no more.
    List,
    /// Open device nodes for reading and writing and send them ioctls.
    Device,
    /// Connect to UNIX domain sockets.
    UnixSocket,
}

/// One entry of a policy.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PathRule {
    pub path: PathBuf,
    pub access: Access,
    /// The launch must fail when the path cannot be used. Optional rules
    /// (system directories that only some distributions have, devices
    /// that only some machines have) are skipped when missing.
    pub required: bool,
}

/// Everything a sandboxed game may access.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Policy {
    pub level: SandboxLevel,
    /// The game directory; backends that keep per-game state (the
    /// Windows AppContainer) derive their name from it.
    pub game_dir: PathBuf,
    pub rules: Vec<PathRule>,
    /// Whether IP networking stays available.
    pub network: bool,
    /// The complete environment of the game. The launcher's own
    /// environment is not inherited.
    pub env: Vec<(String, String)>,
    /// JVM arguments to add after the version's own JVM arguments (later
    /// `-D` options win).
    pub jvm_args: Vec<String>,
    /// Directories to create before the launch.
    pub private_dirs: Vec<PathBuf>,
    /// The user's home directory. Backends that start from "everything
    /// readable" (macOS) hide it, except for the rules above.
    pub home: Option<PathBuf>,
    /// Abstract UNIX sockets outside the sandbox that the game may connect
    /// to (Linux), without the leading zero byte: the one of the X11
    /// display. libxcb reaches the X server through its abstract socket
    /// first and gives up, instead of trying the socket file, when that
    /// connection is refused.
    pub abstract_sockets: Vec<String>,
    /// What does not work, or is not protected, because of how this system
    /// is set up.
    pub notes: Vec<String>,
    /// The only addresses that the game may connect to over IP, when the
    /// network is limited to them ([`limit_network`]). `None` for any.
    #[serde(default)]
    pub destinations: Option<Vec<Destination>>,
}

/// An address that a game whose network is limited may connect to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Destination {
    pub ip: IpAddr,
    /// Any port when `None`.
    pub port: Option<u16>,
}

impl Destination {
    /// Whether a connection to `to` goes here. An IPv4 address written as
    /// IPv6 (`::ffff:a.b.c.d`) is the same address.
    pub fn allows(&self, to: SocketAddr) -> bool {
        let plain = |ip: IpAddr| match ip {
            IpAddr::V6(v6) => v6.to_ipv4_mapped().map_or(ip, IpAddr::V4),
            v4 => v4,
        };
        plain(self.ip) == plain(to.ip()) && self.port.is_none_or(|p| p == to.port())
    }
}

/// A server that a game with a limited network may connect to, as the
/// player writes it: a name or an IP address, with a port or without
/// (`mc.example.com`, `mc.example.com:25566`, `203.0.113.7`, `[2001:db8::1]:25565`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerName {
    pub host: String,
    /// Any port when `None`.
    pub port: Option<u16>,
}

impl FromStr for ServerName {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let s = s.trim();
        let bad = || {
            format!(
                "{s:?} is not a server name or address (like mc.example.com or mc.example.com:25566)"
            )
        };
        let port = |p: &str| p.parse::<u16>().ok().filter(|p| *p > 0).ok_or_else(bad);
        if let Ok(ip) = s.parse::<IpAddr>() {
            return Ok(ServerName {
                host: ip.to_string(),
                port: None,
            });
        }
        let (host, port) = if let Some(rest) = s.strip_prefix('[') {
            let (ip, after) = rest.split_once(']').ok_or_else(bad)?;
            let ip: std::net::Ipv6Addr = ip.parse().map_err(|_| bad())?;
            let port = match after {
                "" => None,
                p => Some(port(p.strip_prefix(':').ok_or_else(bad)?)?),
            };
            (ip.to_string(), port)
        } else {
            match s.rsplit_once(':') {
                Some((host, p)) => (host.to_owned(), Some(port(p)?)),
                None => (s.to_owned(), None),
            }
        };
        let label_ok = |l: &str| {
            !l.is_empty()
                && l.len() <= 63
                && l.chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        };
        let named = host.parse::<IpAddr>().is_ok()
            || (host.len() <= 253 && host.trim_end_matches('.').split('.').all(label_ok));
        if !named {
            return Err(bad());
        }
        Ok(ServerName {
            host: host.to_ascii_lowercase(),
            port,
        })
    }
}

impl fmt::Display for ServerName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let v6 = self.host.contains(':');
        match (self.port, v6) {
            (None, _) => f.write_str(&self.host),
            (Some(p), true) => write!(f, "[{}]:{p}", self.host),
            (Some(p), false) => write!(f, "{}:{p}", self.host),
        }
    }
}

/// Names whose addresses a game with a limited network always gets: the
/// services that sign the player in on a server, the player's own profile
/// and the skins. Without them no online server can be joined.
pub const GAME_SERVICES: &[&str] = &[
    "sessionserver.mojang.com",
    "api.minecraftservices.com",
    "api.mojang.com",
    "textures.minecraft.net",
];

/// Limit the network of `policy` to `destinations`, and have Java find the
/// names in `names` (name and address, as the launcher looked them up) in
/// the file `hosts_file`, which the launcher writes, and nowhere else: the
/// services that look up names for programs stay out of reach, as through
/// them names could carry data out. Without the network this changes
/// nothing.
pub fn limit_network(policy: &mut Policy, destinations: Vec<Destination>, hosts_file: &Path) {
    if !policy.network {
        return;
    }
    policy.destinations = Some(destinations);
    policy.rules.retain(|r| {
        !(r.access == Access::UnixSocket && LINUX_RESOLVERS.iter().any(|p| r.path == Path::new(p)))
    });
    policy
        .jvm_args
        .push(format!("-Djdk.net.hosts.file={}", hosts_file.display()));
}

/// The text of the hosts file of [`limit_network`] for `names`.
pub fn hosts_file_text(names: &[(String, IpAddr)]) -> String {
    let mut out = String::from("127.0.0.1 localhost\n::1 localhost\n");
    for (name, ip) in names {
        out.push_str(&format!("{ip} {name}\n"));
    }
    out
}

impl Policy {
    /// Rules with the given access.
    pub fn paths(&self, access: Access) -> impl Iterator<Item = &PathRule> {
        self.rules.iter().filter(move |r| r.access == access)
    }
}

/// The files of one launch, as decided by the launcher.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GameFiles {
    /// The `java` executable that will be started.
    pub java_executable: PathBuf,
    /// The game directory (saves, options, mods, logs). Fully writable.
    pub game_dir: PathBuf,
    /// Shared launcher data the game reads: versions, libraries, assets,
    /// the log configuration and so on. Never the accounts file.
    pub read_only: Vec<PathBuf>,
    /// Shared caches the game writes to (the skin cache).
    pub writable: Vec<PathBuf>,
    /// Folders of the user's that the player chose to let the game use,
    /// such as one with schematics. See [`check_folder`].
    pub chosen: Vec<SharedFolder>,
}

/// A folder of the user's that a sandboxed game may use besides its own.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct SharedFolder {
    pub path: PathBuf,
    /// Whether the game may change what is in it, and not only read it.
    #[serde(default, skip_serializing_if = "is_false")]
    pub write: bool,
}

fn is_false(b: &bool) -> bool {
    !*b
}

impl SharedFolder {
    pub fn read_only(path: impl Into<PathBuf>) -> Self {
        SharedFolder {
            path: path.into(),
            write: false,
        }
    }

    pub fn writable(path: impl Into<PathBuf>) -> Self {
        SharedFolder {
            path: path.into(),
            write: true,
        }
    }
}

/// Why a folder cannot be given to a sandboxed game.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FolderRefused {
    /// Only a full path says which folder it is.
    NotAbsolute,
    /// It is the root of a drive or of the file system.
    Root,
    /// It is the home folder, or a folder above it: everything of the
    /// user's would be open.
    Home,
    /// It holds the launcher's data (the accounts, the other profiles), or
    /// is a folder in it.
    LauncherData,
}

impl fmt::Display for FolderRefused {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            FolderRefused::NotAbsolute => "it is not a full path",
            FolderRefused::Root => "it is the root of a drive",
            FolderRefused::Home => "it is your home folder or a folder above it",
            FolderRefused::LauncherData => {
                "it holds Ferrite's data, with your accounts and the other profiles, or is in it"
            }
        })
    }
}

/// Whether `folder` may be given to a sandboxed game: not a root, not the
/// home folder `home` or one above it, and nothing that holds the launcher's
/// data `launcher` or is inside it. Paths are compared as they are written;
/// the launcher calls this with both made canonical where they exist.
pub fn check_folder(
    folder: &Path,
    home: Option<&Path>,
    launcher: &Path,
) -> Result<(), FolderRefused> {
    if !folder.is_absolute() {
        return Err(FolderRefused::NotAbsolute);
    }
    if folder.parent().is_none() {
        return Err(FolderRefused::Root);
    }
    if home.is_some_and(|home| home.starts_with(folder)) {
        return Err(FolderRefused::Home);
    }
    if launcher.starts_with(folder) || folder.starts_with(launcher) {
        return Err(FolderRefused::LauncherData);
    }
    Ok(())
}

/// The parts of the running system a policy depends on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Host {
    pub os: HostOs,
    /// The user's real home directory.
    pub home: Option<PathBuf>,
    /// The launcher's environment.
    pub env: Vec<(String, String)>,
    /// Names of the entries directly in `/dev` (Linux), used to find GPU
    /// device nodes whose names vary between drivers.
    pub dev_entries: Vec<String>,
    /// The game controllers in `/dev/input` (Linux), if other devices there
    /// can be opened too. `None` when the user can open nothing else, which
    /// is the usual case.
    pub controllers: Option<Vec<PathBuf>>,
    /// The X11 authority file the game needs to open a window, if any.
    pub xauthority: Option<PathBuf>,
    /// See [`Host::without_a_window`].
    pub headless: bool,
}

impl Host {
    /// Capture the running system.
    pub fn current() -> Self {
        let os = HostOs::current();
        let env: Vec<(String, String)> = std::env::vars().collect();
        let home_var = if os == HostOs::Windows {
            "USERPROFILE"
        } else {
            "HOME"
        };
        let home = std::env::var_os(home_var)
            .map(PathBuf::from)
            .filter(|p| p.is_absolute());
        let dev_entries = if os == HostOs::Linux {
            std::fs::read_dir("/dev")
                .map(|rd| {
                    rd.filter_map(|e| e.ok())
                        .filter_map(|e| e.file_name().into_string().ok())
                        .collect()
                })
                .unwrap_or_default()
        } else {
            Vec::new()
        };
        let xauthority = match std::env::var_os("XAUTHORITY") {
            Some(p) => Some(PathBuf::from(p)),
            None => home
                .as_ref()
                .map(|h| h.join(".Xauthority"))
                .filter(|p| p.is_file()),
        };
        Host {
            os,
            home,
            env,
            dev_entries,
            controllers: if os == HostOs::Linux {
                controllers(&input_devices())
            } else {
                None
            },
            xauthority,
            headless: false,
        }
    }

    /// This system for a program without a window, such as a server: it gets
    /// no display, no sound and no devices of the user.
    #[must_use]
    pub fn without_a_window(mut self) -> Self {
        self.headless = true;
        self.xauthority = None;
        self.env.retain(|(k, _)| !DESKTOP_ENV.contains(&k.as_str()));
        self
    }

    fn var(&self, name: &str) -> Option<&str> {
        self.env
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.as_str())
    }
}

/// A device in `/dev/input` that the user can open.
struct InputDevice {
    path: PathBuf,
    kind: InputKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
enum InputKind {
    Controller,
    /// A keyboard, a mouse, or something unknown.
    Private,
    /// Anything else, such as the touchpad of a gamepad.
    Other,
}

/// The devices in `/dev/input` that this process can open.
fn input_devices() -> Vec<InputDevice> {
    let Ok(entries) = std::fs::read_dir("/dev/input") else {
        return Vec::new();
    };
    entries
        .filter_map(|e| Some(e.ok()?.path()))
        .filter(|path| !path.is_dir() && std::fs::File::open(path).is_ok())
        .map(|path| InputDevice {
            kind: input_kind(&path),
            path,
        })
        .collect()
}

#[cfg(target_os = "linux")]
fn input_kind(path: &Path) -> InputKind {
    use std::os::linux::fs::MetadataExt as _;

    // What udev found out about the device with these numbers.
    std::fs::metadata(path)
        .and_then(|m| {
            let number = m.st_rdev();
            let major = (number >> 8) & 0xfff;
            let minor = (number & 0xff) | ((number >> 12) & 0xfff00);
            std::fs::read_to_string(format!("/run/udev/data/c{major}:{minor}"))
        })
        .map_or(InputKind::Private, |record| kind_in_record(&record))
}

#[cfg(not(target_os = "linux"))]
fn input_kind(_path: &Path) -> InputKind {
    InputKind::Private
}

/// The kind of the device that a record of udev is about.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn kind_in_record(record: &str) -> InputKind {
    let has = |property: &str| record.lines().any(|l| l == format!("E:{property}=1"));
    if !has("ID_INPUT") || has("ID_INPUT_KEYBOARD") || has("ID_INPUT_MOUSE") {
        InputKind::Private
    } else if has("ID_INPUT_JOYSTICK") {
        InputKind::Controller
    } else {
        InputKind::Other
    }
}

/// [`Host::controllers`] for the devices that can be opened.
fn controllers(devices: &[InputDevice]) -> Option<Vec<PathBuf>> {
    if devices.iter().all(|d| d.kind != InputKind::Private) {
        return None;
    }
    let controllers = devices.iter().filter(|d| d.kind == InputKind::Controller);
    Some(controllers.map(|d| d.path.clone()).collect())
}

/// Environment variables passed through unchanged: locale, display,
/// audio and graphics driver settings. Anything else (tokens, agent
/// sockets, the D-Bus address) is dropped.
const KEEP_ENV: &[&str] = &[
    "PATH",
    "USER",
    "LOGNAME",
    "LANG",
    "LANGUAGE",
    "TZ",
    "TERM",
    "DISPLAY",
    "WAYLAND_DISPLAY",
    "XDG_RUNTIME_DIR",
    "XDG_SESSION_TYPE",
    "XDG_SESSION_DESKTOP",
    "XDG_CURRENT_DESKTOP",
    "XDG_DATA_DIRS",
    "XDG_CONFIG_DIRS",
    "PULSE_SERVER",
    "PIPEWIRE_RUNTIME_DIR",
    "LD_LIBRARY_PATH",
    "DRI_PRIME",
    "vblank_mode",
    "VK_ICD_FILENAMES",
    "VK_DRIVER_FILES",
    "GDK_SCALE",
    "__CF_USER_TEXT_ENCODING",
];

/// The variables that lead to the display and the sound of the desktop.
const DESKTOP_ENV: &[&str] = &[
    "DISPLAY",
    "WAYLAND_DISPLAY",
    "XDG_RUNTIME_DIR",
    "PULSE_SERVER",
    "PIPEWIRE_RUNTIME_DIR",
];

/// Prefixes of environment variables passed through unchanged.
const KEEP_ENV_PREFIXES: &[&str] = &[
    "LC_",
    "__GL",
    "__EGL",
    "__NV",
    "__VK",
    "MESA_",
    "LIBGL_",
    "GALLIUM_",
    "ALSOFT_",
    "LIBDECOR_",
    "XCURSOR_",
    "SDL_",
];

/// Variables the sandbox sets itself, so a value inherited from the
/// launcher must not win.
const OWN_ENV: &[&str] = &["HOME", "TMPDIR", "XAUTHORITY"];

/// Windows variables passed through unchanged (compared ignoring case):
/// where the system is, processor details, and the user's name. Without
/// `SystemRoot` even sockets fail to initialise.
const KEEP_ENV_WINDOWS: &[&str] = &[
    "SYSTEMROOT",
    "WINDIR",
    "SYSTEMDRIVE",
    "PATH",
    "PATHEXT",
    "COMSPEC",
    "OS",
    "NUMBER_OF_PROCESSORS",
    "PROGRAMDATA",
    "PROGRAMFILES",
    "PROGRAMFILES(X86)",
    "PROGRAMW6432",
    "COMMONPROGRAMFILES",
    "COMMONPROGRAMFILES(X86)",
    "COMMONPROGRAMW6432",
    "ALLUSERSPROFILE",
    "PUBLIC",
    "DRIVERDATA",
    "USERNAME",
    "USERDOMAIN",
];

const KEEP_ENV_PREFIXES_WINDOWS: &[&str] = &["PROCESSOR_", "ALSOFT_", "SDL_"];

/// Windows variables the sandbox sets itself.
const OWN_ENV_WINDOWS: &[&str] = &[
    "USERPROFILE",
    "HOME",
    "TEMP",
    "TMP",
    "APPDATA",
    "LOCALAPPDATA",
];

fn keep_env(name: &str, os: HostOs) -> bool {
    if os == HostOs::Windows {
        let upper = name.to_ascii_uppercase();
        let name = upper.as_str();
        return !OWN_ENV_WINDOWS.contains(&name)
            && (KEEP_ENV_WINDOWS.contains(&name)
                || KEEP_ENV_PREFIXES_WINDOWS
                    .iter()
                    .any(|p| name.starts_with(p)));
    }
    !OWN_ENV.contains(&name)
        && (KEEP_ENV.contains(&name) || KEEP_ENV_PREFIXES.iter().any(|p| name.starts_with(p)))
}

/// Directories of the sandbox's own scratch space inside `game_dir`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrivateDirs {
    pub root: PathBuf,
    /// `java.io.tmpdir` and `TMPDIR`.
    pub tmp: PathBuf,
    /// `user.home` and `HOME`; caches (`~/.cache`) end up here too.
    pub home: PathBuf,
    /// Where LWJGL, JNA and Netty extract native libraries.
    pub natives: PathBuf,
    /// `APPDATA` on Windows.
    pub appdata: PathBuf,
    /// `LOCALAPPDATA` on Windows.
    pub local_appdata: PathBuf,
}

impl PrivateDirs {
    pub fn new(game_dir: &Path) -> Self {
        let root = game_dir.join(NOTES_DIR).join(PRIVATE_DIR);
        PrivateDirs {
            tmp: root.join("tmp"),
            home: root.join("home"),
            natives: root.join("natives"),
            appdata: root.join("appdata"),
            local_appdata: root.join("localappdata"),
            root,
        }
    }
}

/// The Java installation directory of a `java` executable
/// (`<home>/bin/java`), or the bundle root for macOS JDK bundles
/// (`<x>.jdk/Contents/Home/bin/java`).
pub fn java_home(executable: &Path) -> Option<PathBuf> {
    let home = executable.parent()?.parent()?;
    let mut ancestors = home.ancestors();
    if home.ends_with("Contents/Home") {
        ancestors.nth(2).map(Path::to_path_buf)
    } else {
        Some(home.to_path_buf())
    }
}

struct Builder {
    rules: Vec<PathRule>,
}

impl Builder {
    fn add(&mut self, path: impl Into<PathBuf>, access: Access, required: bool) {
        let path = path.into();
        if path.as_os_str().is_empty() || !path.is_absolute() {
            return;
        }
        if let Some(r) = self
            .rules
            .iter_mut()
            .find(|r| r.path == path && r.access == access)
        {
            r.required |= required;
        } else {
            self.rules.push(PathRule {
                path,
                access,
                required,
            });
        }
    }

    fn optional(&mut self, paths: &[&str], access: Access) {
        for p in paths {
            self.add(*p, access, false);
        }
    }
}

/// Linux system directories with programs and shared libraries.
const LINUX_EXEC: &[&str] = &[
    "/usr",
    "/bin",
    "/sbin",
    "/lib",
    "/lib32",
    "/lib64",
    "/libx32",
    "/opt",
    "/nix/store",
    "/gnu/store",
    "/run/opengl-driver",
    "/run/opengl-driver-32",
    "/run/current-system",
];

/// Linux system data the JVM, the graphics and audio stacks read.
const LINUX_READ: &[&str] = &[
    "/etc",
    "/proc",
    "/sys",
    "/var/cache/fontconfig",
    "/var/lib/dbus/machine-id",
    "/run/systemd/resolve",
    "/run/resolvconf",
    "/run/NetworkManager/resolv.conf",
];

/// Linux device nodes every program may open.
const LINUX_DEVICES: &[&str] = &[
    "/dev/null",
    "/dev/zero",
    "/dev/full",
    "/dev/random",
    "/dev/urandom",
];

/// Linux device nodes for graphics and sound.
const LINUX_GAME_DEVICES: &[&str] = &["/dev/dri", "/dev/snd"];

const INPUT_NOTE: &str = "you can open keyboards and mice directly (for example because you are in the group \"input\"), so the game gets only the controllers that are connected when it starts";

/// Build the policy for `level`. `None` when the level is
/// [`SandboxLevel::Off`].
pub fn policy(level: SandboxLevel, files: &GameFiles, host: &Host) -> Option<Policy> {
    if !level.is_enabled() {
        return None;
    }
    let private = PrivateDirs::new(&files.game_dir);
    let mut b = Builder { rules: Vec::new() };
    let mut notes = Vec::new();

    // The game's own files.
    b.add(&files.game_dir, Access::ReadWrite, true);
    for p in &files.writable {
        b.add(p, Access::ReadWrite, true);
    }
    for p in &files.read_only {
        b.add(p, Access::Read, true);
    }
    for folder in &files.chosen {
        let access = match folder.write {
            true => Access::ReadWrite,
            false => Access::Read,
        };
        b.add(&folder.path, access, true);
    }
    if let Some(home) = java_home(&files.java_executable) {
        b.add(home, Access::ReadExec, true);
    } else {
        b.add(&files.java_executable, Access::ReadExec, true);
    }

    match host.os {
        HostOs::Linux => {
            b.optional(LINUX_EXEC, Access::ReadExec);
            b.optional(LINUX_READ, Access::Read);
            b.optional(LINUX_DEVICES, Access::Device);
            if !host.headless {
                linux_game_devices(&mut b, host, &mut notes);
            }
            b.add("/dev/shm", Access::ReadWrite, false);
            linux_sockets(&mut b, host, !level.blocks_network());
        }
        HostOs::MacOs | HostOs::Windows | HostOs::Other => {}
    }
    if let Some(x) = &host.xauthority {
        b.add(x, Access::Read, false);
    }

    let mut env: Vec<(String, String)> = host
        .env
        .iter()
        .filter(|(k, _)| keep_env(k, host.os))
        .cloned()
        .collect();
    let display = |p: &Path| p.to_string_lossy().into_owned();
    let mut private_dirs = vec![
        private.tmp.clone(),
        private.home.clone(),
        private.natives.clone(),
    ];
    if host.os == HostOs::Windows {
        env.push(("USERPROFILE".into(), display(&private.home)));
        env.push(("TEMP".into(), display(&private.tmp)));
        env.push(("TMP".into(), display(&private.tmp)));
        env.push(("APPDATA".into(), display(&private.appdata)));
        env.push(("LOCALAPPDATA".into(), display(&private.local_appdata)));
        private_dirs.push(private.appdata.clone());
        private_dirs.push(private.local_appdata.clone());
    } else {
        env.push(("HOME".into(), display(&private.home)));
        env.push(("TMPDIR".into(), display(&private.tmp)));
        if let Some(x) = &host.xauthority {
            env.push(("XAUTHORITY".into(), display(x)));
        }
    }

    let natives = display(&private.natives);
    let mut jvm_args = vec![
        format!("-Djava.io.tmpdir={}", display(&private.tmp)),
        format!("-Duser.home={}", display(&private.home)),
        format!("-Dorg.lwjgl.system.SharedLibraryExtractPath={natives}"),
        format!("-Djna.tmpdir={natives}"),
        format!("-Dio.netty.native.workdir={natives}"),
        // The JVM keeps performance counters in /tmp/hsperfdata_<user>,
        // which the sandbox does not allow.
        "-XX:-UsePerfData".to_owned(),
    ];
    if host.os == HostOs::Linux {
        // Where Java writes about its own crash anyway. It is said here for
        // `ferrite-confine`, which puts an id in the place of `%p` when the
        // game does not know its own.
        let game = display(&files.game_dir).replace('%', "%%");
        jvm_args.push(format!("-XX:ErrorFile={game}/hs_err_pid%p.log"));
    }

    Some(Policy {
        level,
        game_dir: files.game_dir.clone(),
        rules: b.rules,
        network: !level.blocks_network(),
        env,
        jvm_args,
        private_dirs,
        home: host.home.clone(),
        abstract_sockets: match host.os {
            HostOs::Linux => x11_socket(host).into_iter().collect(),
            _ => Vec::new(),
        },
        notes,
        destinations: None,
    })
}

/// The devices of a game with a window: graphics, sound and controllers.
fn linux_game_devices(b: &mut Builder, host: &Host, notes: &mut Vec<String>) {
    b.optional(LINUX_GAME_DEVICES, Access::Device);
    for name in &host.dev_entries {
        if name.starts_with("nvidia") {
            b.add(Path::new("/dev").join(name), Access::Device, false);
        }
    }
    match &host.controllers {
        None => b.optional(&["/dev/input"], Access::Device),
        // The user is allowed to open the keyboard itself. The game
        // could read every key, also those typed elsewhere, and type
        // keys of its own.
        Some(controllers) => {
            b.optional(&["/dev/input"], Access::List);
            for device in controllers {
                b.add(device, Access::Device, false);
            }
            notes.push(INPUT_NOTE.to_owned());
        }
    }
}

/// The socket of the X11 server (or Xwayland) that `DISPLAY` names, if it is
/// on this computer. The server listens on a file with this path and on an
/// abstract socket with this name.
fn x11_socket(host: &Host) -> Option<String> {
    let (server, display) = host.var("DISPLAY")?.rsplit_once(':')?;
    if !(server.is_empty() || server == "unix" || server.ends_with("/unix")) {
        return None;
    }
    let number: u32 = display.split('.').next()?.parse().ok()?;
    Some(format!("/tmp/.X11-unix/X{number}"))
}

/// Services that look up names for programs that have the network. In
/// `strict` a lookup would carry data out.
const LINUX_RESOLVERS: &[&str] = &[
    "/run/systemd/resolve/io.systemd.Resolve",
    "/run/nscd/socket",
    "/var/run/nscd/socket",
    "/run/avahi-daemon/socket",
];

/// UNIX sockets of the display server, the sound server and, with the
/// network, the services that look up names. Every other socket outside the
/// sandbox is refused: through the D-Bus session bus alone the game could
/// start programs outside the sandbox and read the keychain.
fn linux_sockets(b: &mut Builder, host: &Host, network: bool) {
    if let Some(x11) = x11_socket(host) {
        b.add(x11, Access::UnixSocket, false);
    }
    if network {
        b.optional(LINUX_RESOLVERS, Access::UnixSocket);
    }
    let runtime = host
        .var("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute());
    if let Some(dir) = &runtime {
        let wayland = host.var("WAYLAND_DISPLAY").unwrap_or("wayland-0");
        b.add(dir.join(wayland), Access::UnixSocket, false);
        b.add(dir.join("pulse"), Access::UnixSocket, false);
        // The client library opens the directory before the socket in it, and
        // gives up on sound when it cannot.
        b.add(dir.join("pulse"), Access::Read, false);
        b.add(dir.join("pipewire-0"), Access::UnixSocket, false);
    }
    if let Some(server) = host.var("PULSE_SERVER") {
        for entry in server.split_whitespace() {
            if let Some(path) = entry.strip_prefix("unix:") {
                b.add(path, Access::UnixSocket, false);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn host(os: HostOs) -> Host {
        Host {
            os,
            home: Some("/home/u".into()),
            env: vec![
                ("PATH".into(), "/usr/bin".into()),
                ("HOME".into(), "/home/u".into()),
                ("LC_ALL".into(), "C".into()),
                ("WAYLAND_DISPLAY".into(), "wayland-1".into()),
                ("XDG_RUNTIME_DIR".into(), "/run/user/1000".into()),
                (
                    "DBUS_SESSION_BUS_ADDRESS".into(),
                    "unix:path=/run/user/1000/bus".into(),
                ),
                ("SSH_AUTH_SOCK".into(), "/tmp/ssh-x/agent.1".into()),
                ("GITHUB_TOKEN".into(), "secret".into()),
                ("__GL_THREADED_OPTIMIZATIONS".into(), "1".into()),
                (
                    "PULSE_SERVER".into(),
                    "unix:/tmp/pulse.sock tcp:host".into(),
                ),
            ],
            dev_entries: vec!["nvidia0".into(), "nvidiactl".into(), "sda".into()],
            controllers: None,
            headless: false,
            xauthority: Some("/home/u/.Xauthority".into()),
        }
    }

    fn files() -> GameFiles {
        GameFiles {
            java_executable: "/data/runtimes/java-21/bin/java".into(),
            game_dir: "/data/instances/p".into(),
            read_only: vec!["/data/versions".into(), "/data/libraries".into()],
            writable: vec!["/data/assets/skins".into()],
            chosen: Vec::new(),
        }
    }

    #[cfg(unix)]
    fn has(p: &Policy, path: &str, access: Access) -> bool {
        p.rules
            .iter()
            .any(|r| r.path == Path::new(path) && r.access == access)
    }

    #[test]
    fn levels_parse_and_print() {
        for l in SandboxLevel::ALL {
            assert_eq!(l.key().parse::<SandboxLevel>().unwrap(), l);
            assert_eq!(
                serde_json::to_string(&l).unwrap(),
                format!("\"{}\"", l.key())
            );
        }
        assert_eq!("STRICT".parse::<SandboxLevel>(), Ok(SandboxLevel::Strict));
        assert!("full".parse::<SandboxLevel>().is_err());
        assert!(!SandboxLevel::Filesystem.blocks_network());
        assert!(SandboxLevel::Strict.blocks_network());
    }

    #[test]
    fn off_has_no_policy() {
        assert!(policy(SandboxLevel::Off, &files(), &host(HostOs::Linux)).is_none());
    }

    // Paths of a UNIX system are not absolute on Windows, which never
    // builds this policy.
    #[cfg(unix)]
    #[test]
    fn linux_policy_covers_the_game_and_the_system() {
        let p = policy(SandboxLevel::Filesystem, &files(), &host(HostOs::Linux)).unwrap();
        assert!(p.network);
        assert!(has(&p, "/data/instances/p", Access::ReadWrite));
        assert!(has(&p, "/data/assets/skins", Access::ReadWrite));
        assert!(has(&p, "/data/versions", Access::Read));
        assert!(has(&p, "/data/runtimes/java-21", Access::ReadExec));
        assert!(has(&p, "/usr", Access::ReadExec));
        assert!(has(&p, "/etc", Access::Read));
        assert!(has(&p, "/dev/dri", Access::Device));
        assert!(has(&p, "/dev/nvidia0", Access::Device));
        assert!(has(&p, "/dev/nvidiactl", Access::Device));
        assert!(!p.rules.iter().any(|r| r.path == Path::new("/dev/sda")));
        assert!(has(&p, "/home/u/.Xauthority", Access::Read));
        assert!(has(&p, "/run/user/1000/wayland-1", Access::UnixSocket));
        assert!(has(&p, "/tmp/pulse.sock", Access::UnixSocket));
        assert!(has(&p, "/run/user/1000/pulse", Access::UnixSocket));
        assert!(has(&p, "/run/user/1000/pulse", Access::Read));
        // Nothing grants the home directory or the launcher root.
        assert!(!p.rules.iter().any(|r| r.path == Path::new("/home/u")));
        assert!(!p.rules.iter().any(|r| r.path == Path::new("/data")));
        let required: Vec<_> = p.rules.iter().filter(|r| r.required).collect();
        assert_eq!(required.len(), 5);
        // A Wayland session without DISPLAY has no X11 server to talk to.
        assert_eq!(p.abstract_sockets, Vec::<String>::new());
        assert!(!p.rules.iter().any(|r| r.path.starts_with("/tmp/.X11-unix")));
        // Lookups go with the network.
        let resolver = "/run/systemd/resolve/io.systemd.Resolve";
        assert!(has(&p, resolver, Access::UnixSocket));
        let strict = policy(SandboxLevel::Strict, &files(), &host(HostOs::Linux)).unwrap();
        assert!(!has(&strict, resolver, Access::UnixSocket));
        for p in [&p, &strict] {
            let bus = Path::new("/run/user/1000/bus");
            let sockets = || {
                p.paths(Access::UnixSocket)
                    .chain(p.paths(Access::ReadWrite))
            };
            assert!(!sockets().any(|r| bus.starts_with(&r.path)));
        }
    }

    #[cfg(unix)]
    #[test]
    fn chosen_folders_are_open_as_chosen() {
        let mut f = files();
        f.chosen = vec![
            SharedFolder::read_only("/home/u/schematics"),
            SharedFolder::writable("/home/u/screenshots"),
        ];
        for os in [HostOs::Linux, HostOs::MacOs] {
            let p = policy(SandboxLevel::Strict, &f, &host(os)).unwrap();
            assert!(has(&p, "/home/u/schematics", Access::Read));
            assert!(!has(&p, "/home/u/schematics", Access::ReadWrite));
            assert!(has(&p, "/home/u/screenshots", Access::ReadWrite));
            let chosen = |r: &&PathRule| r.path.starts_with("/home/u/s");
            assert!(p.rules.iter().filter(chosen).all(|r| r.required));
            assert!(!p.rules.iter().any(|r| r.path == Path::new("/home/u")));
        }
        let json = serde_json::to_string(&f.chosen).unwrap();
        assert_eq!(
            json,
            r#"[{"path":"/home/u/schematics"},{"path":"/home/u/screenshots","write":true}]"#
        );
    }

    #[cfg(unix)]
    #[test]
    fn broad_folders_are_refused() {
        let home = Some(Path::new("/home/u"));
        let data = Path::new("/home/u/.local/share/ferrite");
        let check = |p: &str| check_folder(Path::new(p), home, data);
        assert_eq!(check("/home/u/schematics"), Ok(()));
        assert_eq!(check("/home/u/.local/share/other"), Ok(()));
        assert_eq!(check("/media/disk/maps"), Ok(()));
        assert_eq!(check("schematics"), Err(FolderRefused::NotAbsolute));
        assert_eq!(check("/"), Err(FolderRefused::Root));
        assert_eq!(check("/home/u"), Err(FolderRefused::Home));
        assert_eq!(check("/home"), Err(FolderRefused::Home));
        assert_eq!(check("/home/u/.local"), Err(FolderRefused::LauncherData));
        assert_eq!(
            check("/home/u/.local/share/ferrite"),
            Err(FolderRefused::LauncherData)
        );
        let other = "/home/u/.local/share/ferrite/instances/other";
        assert_eq!(check(other), Err(FolderRefused::LauncherData));
    }

    #[test]
    fn controllers_are_told_from_keyboards() {
        use InputKind::{Controller, Other, Private};

        let gamepad = "I:1\nE:ID_INPUT=1\nE:ID_INPUT_JOYSTICK=1\nG:uaccess\n";
        assert_eq!(kind_in_record(gamepad), Controller);
        let keyboard = "E:ID_INPUT=1\nE:ID_INPUT_KEY=1\nE:ID_INPUT_KEYBOARD=1\n";
        assert_eq!(kind_in_record(keyboard), Private);
        let both = format!("{gamepad}{keyboard}");
        assert_eq!(kind_in_record(&both), Private);
        assert_eq!(kind_in_record(""), Private);
        let touchpad = "E:ID_INPUT=1\nE:ID_INPUT_TOUCHPAD=1\n";
        assert_eq!(kind_in_record(touchpad), Other);

        let device = |path: &str, kind| InputDevice {
            path: path.into(),
            kind,
        };
        let (pad, keys) = ("/dev/input/event7", "/dev/input/event1");
        let its_touchpad = device("/dev/input/event8", Other);
        assert_eq!(controllers(&[]), None);
        assert_eq!(controllers(&[device(pad, Controller), its_touchpad]), None);
        assert_eq!(
            controllers(&[device(pad, Controller), device(keys, Private)]),
            Some(vec![pad.into()])
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_keyboard_that_can_be_opened_stays_out_of_reach() {
        let mut h = host(HostOs::Linux);
        let p = policy(SandboxLevel::Filesystem, &files(), &h).unwrap();
        assert!(has(&p, "/dev/input", Access::Device));
        assert!(p.notes.is_empty());
        h.controllers = Some(vec!["/dev/input/event7".into()]);
        let p = policy(SandboxLevel::Filesystem, &files(), &h).unwrap();
        assert!(!has(&p, "/dev/input", Access::Device));
        assert!(has(&p, "/dev/input", Access::List));
        assert!(has(&p, "/dev/input/event7", Access::Device));
        assert_eq!(p.notes.len(), 1);
    }

    #[test]
    fn a_server_gets_nothing_of_the_desktop() {
        let mut h = host(HostOs::Linux);
        h.env.push(("DISPLAY".into(), ":0".into()));
        h.controllers = Some(vec!["/dev/input/event7".into()]);
        let p = policy(SandboxLevel::Filesystem, &files(), &h.without_a_window()).unwrap();
        assert!(p.network && p.abstract_sockets.is_empty() && p.notes.is_empty());
        for r in &p.rules {
            for no in [
                "/run/user",
                "/tmp",
                "/home",
                "/dev/input",
                "/dev/dri",
                "/dev/nvidia0",
            ] {
                assert!(!r.path.starts_with(no), "{r:?}");
            }
        }
        for name in [
            "DISPLAY",
            "WAYLAND_DISPLAY",
            "XDG_RUNTIME_DIR",
            "XAUTHORITY",
        ] {
            assert!(!p.env.iter().any(|(k, _)| k == name), "{name}");
        }
        assert!(p.env.iter().any(|(k, _)| k == "PATH"));
    }

    #[test]
    fn x11_is_the_display_of_this_computer() {
        let x11 = |os, display: &str| {
            let mut h = host(os);
            h.env.push(("DISPLAY".into(), display.into()));
            let p = policy(SandboxLevel::Strict, &files(), &h).unwrap();
            assert!(p.env.iter().any(|(k, v)| k == "DISPLAY" && v == display));
            for name in &p.abstract_sockets {
                let file = |r: &PathRule| r.path == Path::new(name);
                assert!(cfg!(windows) || p.paths(Access::UnixSocket).any(file));
            }
            p.abstract_sockets
        };
        for display in [":0", ":0.0", "unix:0", "me/unix:0"] {
            assert_eq!(x11(HostOs::Linux, display), ["/tmp/.X11-unix/X0"]);
        }
        assert_eq!(x11(HostOs::Linux, ":12.1"), ["/tmp/.X11-unix/X12"]);
        for display in ["", "server:0", "localhost:10.0", ":", ":x/../y"] {
            assert!(x11(HostOs::Linux, display).is_empty(), "{display}");
        }
        assert!(x11(HostOs::MacOs, ":0").is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn a_limited_network_reaches_only_its_destinations() {
        let mut p = policy(SandboxLevel::Filesystem, &files(), &host(HostOs::Linux)).unwrap();
        let resolver = "/run/systemd/resolve/io.systemd.Resolve";
        assert!(has(&p, resolver, Access::UnixSocket));
        let server = Destination {
            ip: "203.0.113.7".parse().unwrap(),
            port: Some(25565),
        };
        let any_port = Destination {
            ip: "2001:db8::1".parse().unwrap(),
            port: None,
        };
        limit_network(&mut p, vec![server, any_port], Path::new("/g/hosts"));
        assert!(p.network);
        assert!(!has(&p, resolver, Access::UnixSocket));
        assert!(has(&p, "/run/user/1000/pulse", Access::UnixSocket));
        assert!(
            p.jvm_args
                .contains(&"-Djdk.net.hosts.file=/g/hosts".to_owned())
        );
        assert!(server.allows("203.0.113.7:25565".parse().unwrap()));
        assert!(server.allows("[::ffff:203.0.113.7]:25565".parse().unwrap()));
        assert!(!server.allows("203.0.113.7:25566".parse().unwrap()));
        assert!(!server.allows("203.0.113.8:25565".parse().unwrap()));
        assert!(any_port.allows("[2001:db8::1]:443".parse().unwrap()));
        let json = serde_json::to_string(&p).unwrap();
        let back: Policy = serde_json::from_str(&json).unwrap();
        assert_eq!(back.destinations, p.destinations);

        let mut strict = policy(SandboxLevel::Strict, &files(), &host(HostOs::Linux)).unwrap();
        limit_network(&mut strict, vec![server], Path::new("/g/hosts"));
        assert_eq!(strict.destinations, None);
        let text = hosts_file_text(&[("mc.example.com".into(), server.ip)]);
        assert!(text.ends_with("203.0.113.7 mc.example.com\n"));
    }

    #[test]
    fn server_names_are_read() {
        let read = |s: &str| s.parse::<ServerName>().map(|n| n.to_string());
        for (given, read_as) in [
            ("mc.example.com", "mc.example.com"),
            (" MC.Example.com:25566 ", "mc.example.com:25566"),
            ("203.0.113.7", "203.0.113.7"),
            ("203.0.113.7:25565", "203.0.113.7:25565"),
            ("2001:db8::1", "2001:db8::1"),
            ("[2001:db8::1]:25565", "[2001:db8::1]:25565"),
            ("localhost", "localhost"),
        ] {
            assert_eq!(read(given).as_deref(), Ok(read_as), "{given}");
        }
        for bad in [
            "",
            "mc.example.com:0",
            "mc.example.com:x",
            "a b",
            "[::1",
            "https://x.y",
            "a..b",
        ] {
            assert!(read(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn strict_blocks_network() {
        let p = policy(SandboxLevel::Strict, &files(), &host(HostOs::Linux)).unwrap();
        assert!(!p.network);
    }

    #[cfg(unix)]
    #[test]
    fn environment_is_filtered() {
        let p = policy(SandboxLevel::Filesystem, &files(), &host(HostOs::Linux)).unwrap();
        let get = |k: &str| p.env.iter().find(|(n, _)| n == k).map(|(_, v)| v.as_str());
        assert_eq!(get("PATH"), Some("/usr/bin"));
        assert_eq!(get("LC_ALL"), Some("C"));
        assert_eq!(get("__GL_THREADED_OPTIMIZATIONS"), Some("1"));
        assert_eq!(get("GITHUB_TOKEN"), None);
        assert_eq!(get("SSH_AUTH_SOCK"), None);
        assert_eq!(get("DBUS_SESSION_BUS_ADDRESS"), None);
        assert_eq!(get("HOME"), Some("/data/instances/p/.ferrite/sandbox/home"));
        assert_eq!(
            get("TMPDIR"),
            Some("/data/instances/p/.ferrite/sandbox/tmp")
        );
        assert_eq!(get("XAUTHORITY"), Some("/home/u/.Xauthority"));
        assert_eq!(p.env.iter().filter(|(k, _)| k == "HOME").count(), 1);
    }

    #[cfg(unix)]
    #[test]
    fn scratch_files_move_into_the_game_dir() {
        let p = policy(SandboxLevel::Filesystem, &files(), &host(HostOs::Linux)).unwrap();
        assert!(
            p.jvm_args
                .contains(&"-Djava.io.tmpdir=/data/instances/p/.ferrite/sandbox/tmp".to_owned())
        );
        assert!(p.jvm_args.iter().any(|a| a
            == "-Dorg.lwjgl.system.SharedLibraryExtractPath=/data/instances/p/.ferrite/sandbox/natives"));
        assert_eq!(p.private_dirs.len(), 3);
        assert!(
            p.private_dirs
                .iter()
                .all(|d| d.starts_with("/data/instances/p"))
        );
    }

    #[test]
    fn macos_policy_has_no_linux_paths() {
        let p = policy(SandboxLevel::Strict, &files(), &host(HostOs::MacOs)).unwrap();
        assert!(!p.rules.iter().any(|r| r.path.starts_with("/dev")));
        assert!(!p.rules.iter().any(|r| r.path == Path::new("/usr")));
        assert_eq!(p.home.as_deref(), Some(Path::new("/home/u")));
    }

    #[test]
    fn windows_environment() {
        let mut h = host(HostOs::Windows);
        h.env = vec![
            ("Path".into(), "C:\\Windows".into()),
            ("SystemRoot".into(), "C:\\Windows".into()),
            ("PROCESSOR_ARCHITECTURE".into(), "AMD64".into()),
            ("USERPROFILE".into(), "C:\\Users\\u".into()),
            ("APPDATA".into(), "C:\\Users\\u\\AppData\\Roaming".into()),
            ("GITHUB_TOKEN".into(), "secret".into()),
            ("OneDrive".into(), "C:\\Users\\u\\OneDrive".into()),
        ];
        h.xauthority = None;
        let p = policy(SandboxLevel::Filesystem, &files(), &h).unwrap();
        let get = |k: &str| p.env.iter().find(|(n, _)| n == k).map(|(_, v)| v.as_str());
        assert_eq!(get("Path"), Some("C:\\Windows"));
        assert_eq!(get("SystemRoot"), Some("C:\\Windows"));
        assert_eq!(get("PROCESSOR_ARCHITECTURE"), Some("AMD64"));
        assert_eq!(get("GITHUB_TOKEN"), None);
        assert_eq!(get("OneDrive"), None);
        assert_eq!(get("HOME"), None);
        assert_eq!(get("TMPDIR"), None);
        assert_eq!(
            get("USERPROFILE").map(Path::new),
            Some(Path::new("/data/instances/p/.ferrite/sandbox/home"))
        );
        assert_eq!(
            get("APPDATA").map(Path::new),
            Some(Path::new("/data/instances/p/.ferrite/sandbox/appdata"))
        );
        assert_eq!(get("TEMP"), get("TMP"));
        assert_eq!(p.env.iter().filter(|(k, _)| k == "USERPROFILE").count(), 1);
        assert_eq!(p.private_dirs.len(), 5);
        assert!(!p.rules.iter().any(|r| r.path.starts_with("/dev")));
    }

    #[test]
    fn java_home_of_bundles() {
        assert_eq!(
            java_home(Path::new("/usr/lib/jvm/java-21/bin/java")),
            Some("/usr/lib/jvm/java-21".into())
        );
        assert_eq!(
            java_home(Path::new(
                "/Library/Java/JavaVirtualMachines/temurin-21.jdk/Contents/Home/bin/java"
            )),
            Some("/Library/Java/JavaVirtualMachines/temurin-21.jdk".into())
        );
    }
}

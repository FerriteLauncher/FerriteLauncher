//! Builds the full command line (JVM arguments, main class, game
//! arguments) from a resolved version JSON and a [`LaunchContext`].
//!
//! Both argument formats are supported:
//! * 1.13+ structured `arguments.jvm` / `arguments.game` with rules, and
//! * the older space separated `minecraftArguments` string, for which a
//!   default set of JVM arguments is used.

use std::collections::HashMap;
use std::path::PathBuf;

use ferrite_meta::rules::{Environment, OsName, features};
use ferrite_meta::{Argument, VersionJson};
use ferrite_multiplayer::address::{Address, AddressError};

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum ArgsError {
    #[error("version {0} has no main class")]
    NoMainClass(String),
    #[error("version {0} has neither `arguments` nor `minecraftArguments`")]
    NoGameArguments(String),
    /// The version has no way to go straight into what was asked for.
    #[error("Minecraft {version} cannot {}", .what)]
    QuickPlayUnsupported { version: String, what: &'static str },
    #[error(transparent)]
    Address(#[from] AddressError),
}

/// Starts the game straight into a world, server or realm.
///
/// Worlds and realms need the Quick Play options of 1.20 (snapshot
/// 23w14a) and later. A server also works on 1.6 to 1.19.4, whose client
/// takes `--server` and `--port`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum QuickPlay {
    /// The name of a world's folder in `saves`, which can differ from the
    /// world's name in the game.
    Singleplayer(String),
    /// A server address. Written as in the game's server list, the game
    /// takes that entry (its icon, its answer about resource packs).
    Multiplayer(String),
    Realms(String),
}

/// Player identity passed to the game.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Player {
    pub name: String,
    /// UUID without dashes.
    pub uuid: String,
    pub access_token: String,
    /// `msa` for Microsoft accounts, `legacy` for offline play.
    pub user_type: String,
    pub xuid: String,
    pub client_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LaunchContext {
    pub player: Player,
    pub game_dir: PathBuf,
    pub assets_root: PathBuf,
    /// Name-addressed assets directory for legacy versions.
    pub game_assets: PathBuf,
    pub natives_dir: PathBuf,
    pub libraries_dir: PathBuf,
    /// Full classpath including the client jar.
    pub classpath: Vec<PathBuf>,
    pub launcher_name: String,
    pub launcher_version: String,
    pub resolution: Option<(u32, u32)>,
    pub demo: bool,
    pub quick_play: Option<QuickPlay>,
    /// Log configuration file for the `logging.client.argument` template.
    pub logging_config: Option<PathBuf>,
    /// Inserted before the version's JVM arguments (e.g. `-Xmx4G`).
    pub extra_jvm_args: Vec<String>,
    /// Appended after the game arguments.
    pub extra_game_args: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LaunchArgs {
    pub jvm: Vec<String>,
    pub main_class: String,
    pub game: Vec<String>,
}

impl LaunchArgs {
    /// Arguments to pass to the `java` executable, in order.
    pub fn to_vec(&self) -> Vec<String> {
        let mut v = self.jvm.clone();
        v.push(self.main_class.clone());
        v.extend(self.game.iter().cloned());
        v
    }

    /// Same as [`to_vec`](Self::to_vec) with every occurrence of `secret`
    /// replaced, for logging.
    pub fn redacted(&self, secret: &str) -> Vec<String> {
        self.to_vec()
            .into_iter()
            .map(|a| {
                if secret.is_empty() {
                    a
                } else {
                    a.replace(secret, "<redacted>")
                }
            })
            .collect()
    }
}

pub fn classpath_separator(os: OsName) -> &'static str {
    if os == OsName::Windows { ";" } else { ":" }
}

/// Build the command line for `version` (already merged with its parents).
pub fn build(
    version: &VersionJson,
    ctx: &LaunchContext,
    base_env: &Environment,
) -> Result<LaunchArgs, ArgsError> {
    let main_class = version
        .main_class
        .clone()
        .ok_or_else(|| ArgsError::NoMainClass(version.id.clone()))?;

    let env = feature_environment(base_env, ctx);
    let vars = variables(version, ctx, &env);

    let mut jvm: Vec<String> = ctx.extra_jvm_args.clone();
    let structured_jvm = version.arguments.as_ref().filter(|a| !a.jvm.is_empty());
    match structured_jvm {
        Some(args) => jvm.extend(expand(&args.jvm, &env, &vars)),
        None => jvm.extend(
            default_jvm_args(env.os)
                .iter()
                .map(|a| substitute(a, &vars)),
        ),
    }
    if let (Some(path), Some(logging)) = (
        &ctx.logging_config,
        version.logging.as_ref().and_then(|l| l.client.as_ref()),
    ) {
        jvm.push(logging.argument.replace("${path}", &path.to_string_lossy()));
    }

    let mut game = match (&version.arguments, &version.minecraft_arguments) {
        (Some(args), _) if !args.game.is_empty() => expand(&args.game, &env, &vars),
        (_, Some(legacy)) => legacy
            .split_whitespace()
            .map(|a| substitute(a, &vars))
            .collect(),
        _ => return Err(ArgsError::NoGameArguments(version.id.clone())),
    };
    // Legacy versions have no feature-gated arguments, so add them here.
    if version.minecraft_arguments.is_some() && version.arguments.is_none() {
        if let Some((w, h)) = ctx.resolution {
            game.extend([
                "--width".into(),
                w.to_string(),
                "--height".into(),
                h.to_string(),
            ]);
        }
        if ctx.demo {
            game.push("--demo".into());
        }
    }
    if let Some(target) = &ctx.quick_play {
        game.extend(quick_play_args(version, target)?);
    }
    game.extend(ctx.extra_game_args.iter().cloned());

    Ok(LaunchArgs {
        jvm,
        main_class,
        game,
    })
}

/// Whether the game can open a world when it starts.
pub fn opens_worlds(version: &VersionJson) -> bool {
    takes(version, SINGLEPLAYER_VALUE)
}

const SINGLEPLAYER_VALUE: &str = "${quickPlaySingleplayer}";

/// Whether the version's game arguments have a place for `placeholder`.
fn takes(version: &VersionJson, placeholder: &str) -> bool {
    version.arguments.as_ref().is_some_and(|a| {
        a.game.iter().any(|arg| match arg {
            Argument::Plain(s) => s.contains(placeholder),
            Argument::Conditional { value, .. } => {
                value.values().iter().any(|s| s.contains(placeholder))
            }
        })
    })
}

/// `folder` as the game reads it from its command line.
///
/// From 1.20.2 on the game takes Java escapes in it, so a backslash has to
/// be written as one. Everything beyond ASCII is escaped as well: Java
/// reads its command line in the system's encoding, which may not have
/// those characters. A `-` in front would make it an option of its own,
/// because newer versions do not need a value there.
fn world_argument(version: &VersionJson, folder: &str) -> String {
    // The asset index tells the versions apart: with a mod loader, the id
    // and the release time are the loader's. 1.20 and 1.20.1 have number
    // 5, 1.20.2 has 8 and it only goes up.
    let reads_escapes = version
        .asset_index_id()
        .and_then(|id| id.parse::<u32>().ok())
        .is_some_and(|n| n >= 8);
    if !reads_escapes {
        return folder.to_owned();
    }
    let mut out = String::with_capacity(folder.len());
    for (i, unit) in folder.encode_utf16().enumerate() {
        match u8::try_from(unit) {
            Ok(c @ b' '..=b'~') if c != b'\\' && (c, i) != (b'-', 0) => out.push(c.into()),
            _ => out.push_str(&format!("\\u{unit:04x}")),
        }
    }
    out
}

/// What `target` needs beyond the version's own arguments: nothing when
/// those have the Quick Play option (its rule let it through already).
fn quick_play_args(version: &VersionJson, target: &QuickPlay) -> Result<Vec<String>, ArgsError> {
    let (placeholder, what) = match target {
        QuickPlay::Singleplayer(_) => (SINGLEPLAYER_VALUE, "open a world when it starts"),
        QuickPlay::Multiplayer(_) => ("${quickPlayMultiplayer}", "join a server when it starts"),
        QuickPlay::Realms(_) => ("${quickPlayRealms}", "join a realm when it starts"),
    };
    let address = match target {
        QuickPlay::Multiplayer(a) => Some(a.parse::<Address>()?),
        _ => None,
    };
    if takes(version, placeholder) {
        return Ok(Vec::new());
    }
    // The client reads named options since 1.6; before, the player's name
    // came first and there was no option for a server.
    let named_options = version
        .arguments
        .as_ref()
        .is_some_and(|a| !a.game.is_empty())
        || version
            .minecraft_arguments
            .as_ref()
            .is_some_and(|a| a.split_whitespace().any(|w| w == "--username"));
    match address {
        Some(a) if named_options => Ok(vec![
            "--server".into(),
            a.host.clone(),
            "--port".into(),
            a.port_or_default().to_string(),
        ]),
        _ => Err(ArgsError::QuickPlayUnsupported {
            version: version.id.clone(),
            what,
        }),
    }
}

fn feature_environment(base: &Environment, ctx: &LaunchContext) -> Environment {
    let qp = ctx.quick_play.as_ref();
    base.clone()
        .with_feature(features::IS_DEMO_USER, ctx.demo)
        .with_feature(features::HAS_CUSTOM_RESOLUTION, ctx.resolution.is_some())
        .with_feature(features::HAS_QUICK_PLAYS_SUPPORT, false)
        .with_feature(
            features::IS_QUICK_PLAY_SINGLEPLAYER,
            matches!(qp, Some(QuickPlay::Singleplayer(_))),
        )
        .with_feature(
            features::IS_QUICK_PLAY_MULTIPLAYER,
            matches!(qp, Some(QuickPlay::Multiplayer(_))),
        )
        .with_feature(
            features::IS_QUICK_PLAY_REALMS,
            matches!(qp, Some(QuickPlay::Realms(_))),
        )
}

fn default_jvm_args(os: OsName) -> Vec<&'static str> {
    let mut v = Vec::new();
    match os {
        OsName::Osx => v.push("-XstartOnFirstThread"),
        OsName::Windows => v.push(
            "-XX:HeapDumpPath=MojangTricksIntelDriversForPerformance_javaw.exe_minecraft.exe.heapdump",
        ),
        _ => {}
    }
    v.extend([
        "-Djava.library.path=${natives_directory}",
        "-Dminecraft.launcher.brand=${launcher_name}",
        "-Dminecraft.launcher.version=${launcher_version}",
        "-cp",
        "${classpath}",
    ]);
    v
}

fn variables(
    version: &VersionJson,
    ctx: &LaunchContext,
    env: &Environment,
) -> HashMap<&'static str, String> {
    let path = |p: &PathBuf| p.to_string_lossy().into_owned();
    let sep = classpath_separator(env.os);
    let classpath = ctx
        .classpath
        .iter()
        .map(|p| p.to_string_lossy().into_owned())
        .collect::<Vec<_>>()
        .join(sep);
    let p = &ctx.player;
    let (w, h) = ctx.resolution.unwrap_or((854, 480));
    let qp =
        |want: fn(&QuickPlay) -> Option<&String>| ctx.quick_play.as_ref().and_then(want).cloned();

    let mut m = HashMap::new();
    m.insert("auth_player_name", p.name.clone());
    m.insert("auth_uuid", p.uuid.clone());
    m.insert("auth_access_token", p.access_token.clone());
    m.insert(
        "auth_session",
        format!("token:{}:{}", p.access_token, p.uuid),
    );
    m.insert("auth_xuid", p.xuid.clone());
    m.insert("clientid", p.client_id.clone());
    m.insert("user_type", p.user_type.clone());
    m.insert("user_properties", "{}".to_owned());
    m.insert("version_name", version.id.clone());
    m.insert(
        "version_type",
        version.kind.clone().unwrap_or_else(|| "release".into()),
    );
    m.insert("game_directory", path(&ctx.game_dir));
    m.insert("assets_root", path(&ctx.assets_root));
    m.insert("game_assets", path(&ctx.game_assets));
    m.insert(
        "assets_index_name",
        version.asset_index_id().unwrap_or("legacy").to_owned(),
    );
    m.insert("natives_directory", path(&ctx.natives_dir));
    m.insert("library_directory", path(&ctx.libraries_dir));
    m.insert("classpath", classpath);
    m.insert("classpath_separator", sep.to_owned());
    m.insert("launcher_name", ctx.launcher_name.clone());
    m.insert("launcher_version", ctx.launcher_version.clone());
    m.insert("resolution_width", w.to_string());
    m.insert("resolution_height", h.to_string());
    m.insert("quickPlayPath", String::new());
    m.insert(
        "quickPlaySingleplayer",
        qp(|q| {
            if let QuickPlay::Singleplayer(s) = q {
                Some(s)
            } else {
                None
            }
        })
        .map(|folder| world_argument(version, &folder))
        .unwrap_or_default(),
    );
    m.insert(
        "quickPlayMultiplayer",
        qp(|q| {
            if let QuickPlay::Multiplayer(s) = q {
                Some(s)
            } else {
                None
            }
        })
        .unwrap_or_default(),
    );
    m.insert(
        "quickPlayRealms",
        qp(|q| {
            if let QuickPlay::Realms(s) = q {
                Some(s)
            } else {
                None
            }
        })
        .unwrap_or_default(),
    );
    m
}

fn expand(
    args: &[Argument],
    env: &Environment,
    vars: &HashMap<&'static str, String>,
) -> Vec<String> {
    let mut out = Vec::new();
    for arg in args {
        match arg {
            Argument::Plain(s) => out.push(substitute(s, vars)),
            Argument::Conditional { rules, value } => {
                if ferrite_meta::rules::is_allowed(rules, env) {
                    out.extend(value.values().iter().map(|s| substitute(s, vars)));
                }
            }
        }
    }
    out
}

/// Replace `${name}` placeholders. Unknown placeholders are kept as-is.
pub fn substitute(input: &str, vars: &HashMap<&'static str, String>) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(start) = rest.find("${") {
        out.push_str(&rest[..start]);
        let after = &rest[start + 2..];
        match after.find('}') {
            Some(end) => {
                let name = &after[..end];
                match vars.get(name) {
                    Some(v) => out.push_str(v),
                    None => {
                        out.push_str("${");
                        out.push_str(name);
                        out.push('}');
                    }
                }
                rest = &after[end + 1..];
            }
            None => {
                out.push_str(&rest[start..]);
                rest = "";
            }
        }
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;

    fn ctx() -> LaunchContext {
        LaunchContext {
            player: Player {
                name: "Steve".into(),
                uuid: "0123".into(),
                access_token: "SECRET".into(),
                user_type: "msa".into(),
                xuid: "x".into(),
                client_id: "c".into(),
            },
            game_dir: "/g".into(),
            assets_root: "/r/assets".into(),
            game_assets: "/r/assets/virtual/legacy".into(),
            natives_dir: "/r/n".into(),
            libraries_dir: "/r/libraries".into(),
            classpath: vec!["/r/a.jar".into(), "/r/client.jar".into()],
            launcher_name: "ferrite".into(),
            launcher_version: "0.1".into(),
            resolution: None,
            demo: false,
            quick_play: None,
            logging_config: Some("/r/log.xml".into()),
            extra_jvm_args: vec!["-Xmx2G".into()],
            extra_game_args: vec![],
        }
    }

    fn env(os: OsName) -> Environment {
        Environment {
            os,
            arch: "x86_64".into(),
            os_version: String::new(),
            features: BTreeMap::new(),
        }
    }

    fn modern() -> VersionJson {
        serde_json::from_str(
            r#"{"id":"1.21","type":"release","mainClass":"net.minecraft.client.main.Main",
            "assetIndex":{"id":"17","sha1":"a","size":1,"url":"u"},
            "logging":{"client":{"argument":"-Dlog4j.configurationFile=${path}","file":{"id":"l.xml","sha1":"a","size":1,"url":"u"}}},
            "arguments":{
              "game":["--username","${auth_player_name}","--assetIndex","${assets_index_name}","--accessToken","${auth_access_token}",
                {"rules":[{"action":"allow","features":{"has_custom_resolution":true}}],"value":["--width","${resolution_width}","--height","${resolution_height}"]},
                {"rules":[{"action":"allow","features":{"is_quick_play_singleplayer":true}}],"value":["--quickPlaySingleplayer","${quickPlaySingleplayer}"]},
                {"rules":[{"action":"allow","features":{"is_quick_play_multiplayer":true}}],"value":["--quickPlayMultiplayer","${quickPlayMultiplayer}"]}],
              "jvm":[{"rules":[{"action":"allow","os":{"name":"osx"}}],"value":["-XstartOnFirstThread"]},
                "-Djava.library.path=${natives_directory}","-cp","${classpath}"]}}"#,
        )
        .unwrap()
    }

    #[test]
    fn modern_arguments() {
        let a = build(&modern(), &ctx(), &env(OsName::Linux)).unwrap();
        assert_eq!(
            a.jvm,
            [
                "-Xmx2G",
                "-Djava.library.path=/r/n",
                "-cp",
                "/r/a.jar:/r/client.jar",
                "-Dlog4j.configurationFile=/r/log.xml"
            ]
        );
        assert_eq!(a.main_class, "net.minecraft.client.main.Main");
        assert_eq!(
            a.game,
            [
                "--username",
                "Steve",
                "--assetIndex",
                "17",
                "--accessToken",
                "SECRET"
            ]
        );
        assert!(!a.redacted("SECRET").iter().any(|s| s.contains("SECRET")));
    }

    #[test]
    fn features_and_os() {
        let mut c = ctx();
        c.resolution = Some((1280, 720));
        c.quick_play = Some(QuickPlay::Multiplayer("example.org".into()));
        let a = build(&modern(), &c, &env(OsName::Osx)).unwrap();
        assert_eq!(a.jvm[1], "-XstartOnFirstThread");
        let tail: Vec<_> = a.game[6..].to_vec();
        assert_eq!(
            tail,
            [
                "--width",
                "1280",
                "--height",
                "720",
                "--quickPlayMultiplayer",
                "example.org"
            ]
        );
        let w = build(&modern(), &c, &env(OsName::Windows)).unwrap();
        assert!(w.jvm.contains(&"/r/a.jar;/r/client.jar".to_owned()));
    }

    #[test]
    fn legacy_arguments() {
        let v: VersionJson = serde_json::from_str(
            r#"{"id":"1.7.10","mainClass":"net.minecraft.client.main.Main","assets":"1.7.10",
            "minecraftArguments":"--username ${auth_player_name} --session ${auth_session} --assetsDir ${game_assets} --userProperties ${user_properties}"}"#,
        )
        .unwrap();
        let mut c = ctx();
        c.resolution = Some((800, 600));
        let a = build(&v, &c, &env(OsName::Linux)).unwrap();
        assert!(a.jvm.contains(&"-Djava.library.path=/r/n".to_owned()));
        assert!(
            a.jvm
                .contains(&"-Dminecraft.launcher.brand=ferrite".to_owned())
        );
        assert_eq!(
            a.game,
            [
                "--username",
                "Steve",
                "--session",
                "token:SECRET:0123",
                "--assetsDir",
                "/r/assets/virtual/legacy",
                "--userProperties",
                "{}",
                "--width",
                "800",
                "--height",
                "600"
            ]
        );
    }

    fn join(version: &str, target: QuickPlay) -> Result<Vec<String>, ArgsError> {
        let v: VersionJson = serde_json::from_str(version).unwrap();
        let mut c = ctx();
        c.quick_play = Some(target);
        c.extra_game_args = vec!["--mine".into()];
        build(&v, &c, &env(OsName::Linux)).map(|a| a.game)
    }

    // The argument shapes of Mojang's 1.19.4, 1.7.10 and 1.5.2.
    const V1_19: &str = r#"{"id":"1.19.4","mainClass":"M","arguments":{"jvm":[],
        "game":["--username","${auth_player_name}"]}}"#;
    const V1_7: &str =
        r#"{"id":"1.7.10","mainClass":"M","minecraftArguments":"--username ${auth_player_name}"}"#;
    const V1_5: &str = r#"{"id":"1.5.2","mainClass":"M",
        "minecraftArguments":"${auth_player_name} ${auth_session} --gameDir ${game_directory}"}"#;

    #[test]
    fn older_clients_get_host_and_port() {
        for v in [V1_19, V1_7] {
            let server = |a: &str| join(v, QuickPlay::Multiplayer(a.into())).unwrap();
            assert_eq!(
                server("example.org:25570")[2..],
                ["--server", "example.org", "--port", "25570", "--mine"]
            );
            assert_eq!(
                server("[::1]")[2..],
                ["--server", "::1", "--port", "25565", "--mine"]
            );
        }
    }

    #[test]
    fn a_version_that_cannot_join_says_so() {
        let server = || QuickPlay::Multiplayer("example.org".into());
        assert_eq!(
            join(V1_5, server()).unwrap_err().to_string(),
            "Minecraft 1.5.2 cannot join a server when it starts"
        );
        assert!(matches!(
            join(V1_19, QuickPlay::Singleplayer("World".into())),
            Err(ArgsError::QuickPlayUnsupported { .. })
        ));
    }

    #[test]
    fn a_world_goes_in_as_its_folder() {
        let mut v = modern();
        assert!(opens_worlds(&v));
        assert!(!opens_worlds(&serde_json::from_str(V1_19).unwrap()));
        assert!(!opens_worlds(&serde_json::from_str(V1_7).unwrap()));
        let mut open = |index: &str, folder: &str| {
            v.asset_index.as_mut().unwrap().id = index.into();
            let mut c = ctx();
            c.quick_play = Some(QuickPlay::Singleplayer(folder.into()));
            build(&v, &c, &env(OsName::Linux)).unwrap().game[6..].to_vec()
        };
        let mut check = |index: &str, folder: &str, argument: &str| {
            assert_eq!(open(index, folder), ["--quickPlaySingleplayer", argument]);
        };
        // 1.20.1 takes it as it is, 1.20.2 and later read escapes.
        for (index, escapes) in [("5", false), ("8", true), ("34", true)] {
            check(index, "New World (1)", "New World (1)");
            for (folder, escaped) in [
                ("a-b\\new", "a-b\\u005cnew"),
                ("新world", "\\u65b0world"),
                ("🎮", "\\ud83c\\udfae"),
                ("--demo", "\\u002d-demo"),
            ] {
                check(index, folder, if escapes { escaped } else { folder });
            }
        }
    }

    #[test]
    fn an_address_cannot_become_an_option() {
        for v in [V1_19, V1_7] {
            assert!(matches!(
                join(v, QuickPlay::Multiplayer("--accessToken".into())),
                Err(ArgsError::Address(_))
            ));
        }
        let mut c = ctx();
        c.quick_play = Some(QuickPlay::Multiplayer("--demo".into()));
        assert!(matches!(
            build(&modern(), &c, &env(OsName::Linux)),
            Err(ArgsError::Address(_))
        ));
    }

    #[test]
    fn missing_pieces() {
        let v: VersionJson = serde_json::from_str(r#"{"id":"x"}"#).unwrap();
        assert_eq!(
            build(&v, &ctx(), &env(OsName::Linux)),
            Err(ArgsError::NoMainClass("x".into()))
        );
        let v: VersionJson = serde_json::from_str(r#"{"id":"x","mainClass":"M"}"#).unwrap();
        assert_eq!(
            build(&v, &ctx(), &env(OsName::Linux)),
            Err(ArgsError::NoGameArguments("x".into()))
        );
    }

    #[test]
    fn substitution_edge_cases() {
        let mut vars = HashMap::new();
        vars.insert("a", "1".to_owned());
        assert_eq!(substitute("${a}-${b}-${a", &vars), "1-${b}-${a");
        assert_eq!(substitute("plain", &vars), "plain");
    }
}

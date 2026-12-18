//! Data model of `install_profile.json`, the file inside Forge-style mod
//! loader installers (NeoForge, and Forge since 1.13), and the rules for
//! turning its `data` values and processor arguments into concrete
//! strings and paths.
//!
//! This crate is pure data: it does no I/O. Reading the installer jar and
//! running processors happens elsewhere.
//!
//! # Values
//!
//! A `data` value or processor argument is one of:
//!
//! * `[group:artifact:version[:classifier][@ext]]` - a file in the
//!   libraries directory,
//! * `'text'` - the literal text,
//! * anything else in `data` - a path to a file inside the installer jar,
//!   which must be extracted first.
//!
//! In arguments and outputs, `{KEY}` is replaced by the value of `KEY`,
//! `'...'` is copied literally and `\` escapes the next character.

use std::collections::BTreeMap;
use std::path::PathBuf;

use ferrite_maven::Coordinate;
use ferrite_meta::Library;
use ferrite_paths::Layout;
use serde::Deserialize;

/// Highest `spec` version understood.
pub const MAX_SPEC: u32 = 1;

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum ProfileError {
    #[error("failed to parse install_profile.json: {0}")]
    Parse(String),
    #[error("install profile spec {0} is not supported (newest known: {MAX_SPEC})")]
    UnsupportedSpec(u32),
    #[error("install profile names an unusable version id {0:?}")]
    InvalidVersionId(String),
    #[error("invalid maven coordinate in {0:?}")]
    Coordinate(String),
    #[error("unknown token {{{token}}} in {value:?}")]
    UnknownToken { token: String, value: String },
    #[error("malformed value {0:?}")]
    Malformed(String),
}

/// `install_profile.json`.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InstallProfile {
    #[serde(default)]
    pub spec: u32,
    #[serde(default)]
    pub profile: Option<String>,
    /// Id of the version JSON the installer creates.
    pub version: String,
    /// Vanilla version the loader is built on.
    pub minecraft: String,
    /// Path of the version JSON inside the installer, e.g. `/version.json`.
    #[serde(default)]
    pub json: Option<String>,
    #[serde(default)]
    pub data: BTreeMap<String, SidedValue>,
    #[serde(default)]
    pub processors: Vec<Processor>,
    /// Libraries the processors need (not part of the game classpath).
    #[serde(default)]
    pub libraries: Vec<Library>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct SidedValue {
    #[serde(default)]
    pub client: Option<String>,
    #[serde(default)]
    pub server: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct Processor {
    /// Sides the step runs for; all sides when absent.
    #[serde(default)]
    pub sides: Option<Vec<String>>,
    /// Maven coordinate of the jar to run.
    pub jar: String,
    #[serde(default)]
    pub classpath: Vec<String>,
    #[serde(default)]
    pub args: Vec<String>,
    /// Files the step produces and their expected SHA-1 (both may use
    /// tokens).
    #[serde(default)]
    pub outputs: BTreeMap<String, String>,
}

impl Processor {
    pub fn runs_on_client(&self) -> bool {
        self.sides
            .as_ref()
            .is_none_or(|s| s.iter().any(|side| side == "client"))
    }
}

impl InstallProfile {
    pub fn from_slice(bytes: &[u8]) -> Result<Self, ProfileError> {
        let profile: Self =
            serde_json::from_slice(bytes).map_err(|e| ProfileError::Parse(e.to_string()))?;
        if profile.spec > MAX_SPEC {
            return Err(ProfileError::UnsupportedSpec(profile.spec));
        }
        if !ferrite_paths::is_valid_version_id(&profile.version) {
            return Err(ProfileError::InvalidVersionId(profile.version.clone()));
        }
        Ok(profile)
    }

    /// Path of the version JSON inside the installer, without the leading
    /// slash.
    pub fn version_json_entry(&self) -> &str {
        self.json
            .as_deref()
            .unwrap_or("/version.json")
            .trim_start_matches('/')
    }

    /// Processors that apply to the client, in order.
    pub fn client_processors(&self) -> impl Iterator<Item = &Processor> {
        self.processors.iter().filter(|p| p.runs_on_client())
    }
}

/// What a `data` value refers to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DataValue {
    Artifact(Coordinate),
    Literal(String),
    /// A file inside the installer jar (path without the leading slash).
    InstallerFile(String),
}

/// Classify a `data` value.
pub fn classify(value: &str) -> Result<DataValue, ProfileError> {
    if let Some(inner) = value.strip_prefix('[').and_then(|v| v.strip_suffix(']')) {
        return inner
            .parse()
            .map(DataValue::Artifact)
            .map_err(|_| ProfileError::Coordinate(value.to_owned()));
    }
    if value.len() >= 2 && value.starts_with('\'') && value.ends_with('\'') {
        return Ok(DataValue::Literal(value[1..value.len() - 1].to_owned()));
    }
    if value.is_empty() {
        return Err(ProfileError::Malformed(value.to_owned()));
    }
    Ok(DataValue::InstallerFile(
        value.trim_start_matches('/').to_owned(),
    ))
}

/// Path of a maven artifact in the libraries directory.
pub fn artifact_path(layout: &Layout, coordinate: &str) -> Result<PathBuf, ProfileError> {
    let c: Coordinate = coordinate
        .parse()
        .map_err(|_| ProfileError::Coordinate(coordinate.to_owned()))?;
    Ok(layout.library(&c.path()))
}

/// Replace `{KEY}` tokens and unquote `'...'` sections, following the
/// rules of the reference installer.
pub fn replace_tokens(
    tokens: &BTreeMap<String, String>,
    value: &str,
) -> Result<String, ProfileError> {
    let chars: Vec<char> = value.chars().collect();
    let mut out = String::with_capacity(value.len());
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        match c {
            '\\' => {
                let next = chars
                    .get(i + 1)
                    .ok_or_else(|| ProfileError::Malformed(value.to_owned()))?;
                out.push(*next);
                i += 2;
            }
            '{' | '\'' => {
                let close = if c == '{' { '}' } else { '\'' };
                let mut key = String::new();
                let mut j = i + 1;
                loop {
                    let Some(&d) = chars.get(j) else {
                        return Err(ProfileError::Malformed(value.to_owned()));
                    };
                    if d == '\\' {
                        let escaped = chars
                            .get(j + 1)
                            .ok_or_else(|| ProfileError::Malformed(value.to_owned()))?;
                        key.push(*escaped);
                        j += 2;
                    } else if d == close {
                        break;
                    } else {
                        key.push(d);
                        j += 1;
                    }
                }
                if c == '\'' {
                    out.push_str(&key);
                } else {
                    let v = tokens.get(&key).ok_or_else(|| ProfileError::UnknownToken {
                        token: key.clone(),
                        value: value.to_owned(),
                    })?;
                    out.push_str(v);
                }
                i = j + 1;
            }
            _ => {
                out.push(c);
                i += 1;
            }
        }
    }
    Ok(out)
}

/// Resolve a processor argument or output: `[coordinate]` becomes the
/// artifact's path, anything else goes through [`replace_tokens`].
pub fn resolve_value(
    tokens: &BTreeMap<String, String>,
    layout: &Layout,
    value: &str,
) -> Result<String, ProfileError> {
    if let Some(inner) = value.strip_prefix('[').and_then(|v| v.strip_suffix(']')) {
        return Ok(artifact_path(layout, inner)?.to_string_lossy().into_owned());
    }
    replace_tokens(tokens, value)
}

/// A processor with every coordinate and token resolved.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedProcessor {
    pub jar: PathBuf,
    pub classpath: Vec<PathBuf>,
    pub args: Vec<String>,
    /// Output files and their expected lowercase SHA-1.
    pub outputs: Vec<(PathBuf, String)>,
}

impl Processor {
    pub fn resolve(
        &self,
        tokens: &BTreeMap<String, String>,
        layout: &Layout,
    ) -> Result<ResolvedProcessor, ProfileError> {
        let classpath = self
            .classpath
            .iter()
            .map(|c| artifact_path(layout, c))
            .collect::<Result<_, _>>()?;
        let args = self
            .args
            .iter()
            .map(|a| resolve_value(tokens, layout, a))
            .collect::<Result<_, _>>()?;
        let outputs = self
            .outputs
            .iter()
            .map(|(k, v)| {
                Ok((
                    PathBuf::from(resolve_value(tokens, layout, k)?),
                    resolve_value(tokens, layout, v)?.to_ascii_lowercase(),
                ))
            })
            .collect::<Result<_, ProfileError>>()?;
        Ok(ResolvedProcessor {
            jar: artifact_path(layout, &self.jar)?,
            classpath,
            args,
            outputs,
        })
    }
}

/// The installer task that downloads Mojang's obfuscation mappings
/// (`installertools --task DOWNLOAD_MOJMAPS`).
pub const DOWNLOAD_MOJMAPS: &str = "DOWNLOAD_MOJMAPS";

/// What a `DOWNLOAD_MOJMAPS` processor would fetch and where it would
/// write it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MojmapsTask {
    /// `client` or `server`.
    pub side: String,
    /// Minecraft version whose mappings are wanted.
    pub version: String,
    pub output: PathBuf,
}

impl ResolvedProcessor {
    /// The value following `flag` in the arguments.
    fn arg(&self, flag: &str) -> Option<&str> {
        self.args
            .iter()
            .position(|a| a == flag)
            .and_then(|i| self.args.get(i + 1))
            .map(String::as_str)
    }

    /// If this processor only downloads Mojang's mappings, what it would
    /// download. The installer tool fetches them through Mojang's version
    /// manifest on its own; a launcher that already has the version JSON
    /// can download the same file itself instead.
    pub fn mojmaps_task(&self) -> Option<MojmapsTask> {
        if self.arg("--task")? != DOWNLOAD_MOJMAPS {
            return None;
        }
        Some(MojmapsTask {
            side: self.arg("--side")?.to_owned(),
            version: self.arg("--version")?.to_owned(),
            output: PathBuf::from(self.arg("--output")?),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tokens() -> BTreeMap<String, String> {
        [
            ("SIDE", "client"),
            ("MINECRAFT_JAR", "/r/versions/1.21.1/1.21.1.jar"),
            ("MC_SLIM_SHA", "ABCDEF"),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_owned(), v.to_owned()))
        .collect()
    }

    #[test]
    fn token_rules() {
        let t = tokens();
        assert_eq!(
            replace_tokens(&t, "--side={SIDE}").unwrap(),
            "--side=client"
        );
        assert_eq!(replace_tokens(&t, "'{SIDE}'").unwrap(), "{SIDE}");
        assert_eq!(replace_tokens(&t, "a\\{b").unwrap(), "a{b");
        assert!(matches!(
            replace_tokens(&t, "{NOPE}"),
            Err(ProfileError::UnknownToken { .. })
        ));
        assert!(matches!(
            replace_tokens(&t, "{SIDE"),
            Err(ProfileError::Malformed(_))
        ));
        assert!(matches!(
            replace_tokens(&t, "x\\"),
            Err(ProfileError::Malformed(_))
        ));
    }

    #[test]
    fn classifies_data_values() {
        assert_eq!(
            classify("[net.neoforged:neoform:1.21.1:mappings@txt]").unwrap(),
            DataValue::Artifact("net.neoforged:neoform:1.21.1:mappings@txt".parse().unwrap())
        );
        assert_eq!(
            classify("'0a1b'").unwrap(),
            DataValue::Literal("0a1b".into())
        );
        assert_eq!(
            classify("/data/client.lzma").unwrap(),
            DataValue::InstallerFile("data/client.lzma".into())
        );
        assert!(classify("[bad]").is_err());
    }

    const PROFILE: &str = r#"{
      "spec": 1, "profile": "NeoForge", "version": "neoforge-21.1.77", "minecraft": "1.21.1",
      "json": "/version.json", "path": null, "icon": "x", "logo": "/big_logo.png",
      "data": {
        "MC_SLIM": {"client": "[net.minecraft:client:1.21.1:slim]", "server": "[net.minecraft:server:1.21.1:slim]"},
        "MC_SLIM_SHA": {"client": "'abcdef'", "server": "'123'"},
        "BINPATCH": {"client": "/data/client.lzma", "server": "/data/server.lzma"}
      },
      "processors": [
        {"sides": ["server"], "jar": "net.neoforged.installertools:installertools:2.1.2", "args": ["--task", "EXTRACT_FILES"]},
        {"jar": "net.neoforged.installertools:jarsplitter:2.1.2", "classpath": ["net.sf.jopt-simple:jopt-simple:6.0-alpha-3"],
         "args": ["--input", "{MINECRAFT_JAR}", "--slim", "{MC_SLIM}", "--patch", "[net.neoforged:neoforge:21.1.77:client]"],
         "outputs": {"{MC_SLIM}": "{MC_SLIM_SHA}"}}
      ],
      "libraries": [{"name": "net.neoforged.installertools:jarsplitter:2.1.2",
         "downloads": {"artifact": {"path": "net/neoforged/installertools/jarsplitter/2.1.2/jarsplitter-2.1.2.jar", "url": "https://maven.neoforged.net/releases/net/neoforged/installertools/jarsplitter/2.1.2/jarsplitter-2.1.2.jar", "sha1": "aa", "size": 1}}}]
    }"#;

    #[test]
    fn parses_and_resolves_processors() {
        let p = InstallProfile::from_slice(PROFILE.as_bytes()).unwrap();
        assert_eq!(p.version_json_entry(), "version.json");
        let client: Vec<_> = p.client_processors().collect();
        assert_eq!(client.len(), 1);

        let layout = Layout::new("/r");
        let mut t = tokens();
        t.insert(
            "MC_SLIM".into(),
            "/r/libraries/net/minecraft/client/1.21.1/client-1.21.1-slim.jar".into(),
        );
        t.insert("MC_SLIM_SHA".into(), "ABCDEF".into());
        let r = client[0].resolve(&t, &layout).unwrap();
        assert_eq!(
            r.jar,
            PathBuf::from(
                "/r/libraries/net/neoforged/installertools/jarsplitter/2.1.2/jarsplitter-2.1.2.jar"
            )
        );
        assert_eq!(r.classpath.len(), 1);
        assert_eq!(r.args[1], "/r/versions/1.21.1/1.21.1.jar");
        assert_eq!(
            r.args[5],
            "/r/libraries/net/neoforged/neoforge/21.1.77/neoforge-21.1.77-client.jar"
        );
        assert_eq!(
            r.outputs,
            vec![(
                PathBuf::from("/r/libraries/net/minecraft/client/1.21.1/client-1.21.1-slim.jar"),
                "abcdef".to_owned()
            )]
        );
    }

    #[test]
    fn rejects_unknown_spec_and_bad_ids() {
        let newer = PROFILE.replace("\"spec\": 1", "\"spec\": 2");
        assert_eq!(
            InstallProfile::from_slice(newer.as_bytes()).unwrap_err(),
            ProfileError::UnsupportedSpec(2)
        );
        let bad = PROFILE.replace("\"neoforge-21.1.77\"", "\"../x\"");
        assert!(matches!(
            InstallProfile::from_slice(bad.as_bytes()),
            Err(ProfileError::InvalidVersionId(_))
        ));
    }

    #[test]
    fn recognises_the_mappings_download_task() {
        let p = |args: &[&str]| ResolvedProcessor {
            jar: PathBuf::from("/t.jar"),
            classpath: vec![],
            args: args.iter().map(|a| a.to_string()).collect(),
            outputs: vec![],
        };
        let task = p(&[
            "--task",
            "DOWNLOAD_MOJMAPS",
            "--version",
            "1.21.1",
            "--side",
            "client",
            "--output",
            "/r/m.txt",
        ])
        .mojmaps_task()
        .unwrap();
        assert_eq!(
            task,
            MojmapsTask {
                side: "client".into(),
                version: "1.21.1".into(),
                output: PathBuf::from("/r/m.txt"),
            }
        );
        assert_eq!(
            p(&["--task", "MCP_DATA", "--output", "/x"]).mojmaps_task(),
            None
        );
        // Without an output there is nothing to stand in for.
        assert_eq!(
            p(&[
                "--task",
                "DOWNLOAD_MOJMAPS",
                "--version",
                "1",
                "--side",
                "client"
            ])
            .mojmaps_task(),
            None
        );
        assert_eq!(p(&["--input", "x"]).mojmaps_task(), None);
    }
}

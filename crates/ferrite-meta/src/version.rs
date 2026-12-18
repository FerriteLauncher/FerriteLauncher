use std::collections::BTreeMap;

use ferrite_rules::Rule;
use serde::{Deserialize, Serialize};

use crate::MetaError;

/// A version JSON (`versions/<id>/<id>.json`).
///
/// Unknown fields are ignored. Fields that a child version may omit when
/// it uses `inheritsFrom` are optional.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VersionJson {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inherits_from: Option<String>,
    #[serde(default, rename = "type", skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub main_class: Option<String>,
    /// Pre-1.13 space separated game arguments.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub minecraft_arguments: Option<String>,
    /// 1.13+ structured arguments.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub arguments: Option<Arguments>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asset_index: Option<AssetIndexRef>,
    /// Asset index id; older versions only have this field.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub assets: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub downloads: BTreeMap<String, Download>,
    #[serde(default)]
    pub libraries: Vec<Library>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub java_version: Option<JavaVersion>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub logging: Option<Logging>,
    /// Some third-party versions point at another version's jar.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub jar: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub release_time: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub time: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub minimum_launcher_version: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compliance_level: Option<u32>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Arguments {
    #[serde(default)]
    pub game: Vec<Argument>,
    #[serde(default)]
    pub jvm: Vec<Argument>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Argument {
    Plain(String),
    Conditional {
        #[serde(default)]
        rules: Vec<Rule>,
        value: ArgumentValue,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum ArgumentValue {
    One(String),
    Many(Vec<String>),
}

impl ArgumentValue {
    pub fn values(&self) -> &[String] {
        match self {
            ArgumentValue::One(s) => std::slice::from_ref(s),
            ArgumentValue::Many(v) => v,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AssetIndexRef {
    pub id: String,
    pub sha1: String,
    pub size: u64,
    #[serde(default)]
    pub total_size: u64,
    pub url: String,
}

/// A downloadable file with checksum.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Download {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha1: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<u64>,
    pub url: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Library {
    /// Maven coordinate.
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub downloads: Option<LibraryDownloads>,
    /// Maven repository base URL used when `downloads` is absent
    /// (common in mod loader metadata).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha1: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rules: Option<Vec<Rule>>,
    /// Legacy natives: OS name -> classifier (may contain `${arch}`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub natives: Option<BTreeMap<String, String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub extract: Option<Extract>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct LibraryDownloads {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub artifact: Option<Download>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub classifiers: BTreeMap<String, Download>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Extract {
    #[serde(default)]
    pub exclude: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct JavaVersion {
    #[serde(default = "default_java_component")]
    pub component: String,
    pub major_version: u32,
}

fn default_java_component() -> String {
    "jre-legacy".to_owned()
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Logging {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client: Option<LoggingConfig>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LoggingConfig {
    /// JVM argument template containing `${path}`.
    pub argument: String,
    pub file: LoggingFile,
    #[serde(default, rename = "type")]
    pub kind: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LoggingFile {
    pub id: String,
    pub sha1: String,
    pub size: u64,
    pub url: String,
}

impl VersionJson {
    pub fn from_slice(bytes: &[u8]) -> Result<Self, MetaError> {
        serde_json::from_slice(bytes).map_err(|source| MetaError::Parse {
            what: "version json",
            source,
        })
    }

    /// The asset index id, from `assetIndex.id` or the legacy `assets` field.
    pub fn asset_index_id(&self) -> Option<&str> {
        self.asset_index
            .as_ref()
            .map(|a| a.id.as_str())
            .or(self.assets.as_deref())
    }

    pub fn client_download(&self) -> Option<&Download> {
        self.downloads.get("client")
    }

    /// Mojang's obfuscation mappings for the client (`client_mappings`),
    /// published since 1.14.4.
    pub fn client_mappings_download(&self) -> Option<&Download> {
        self.downloads.get("client_mappings")
    }

    /// Merge this (child) version onto its parent named by `inheritsFrom`.
    ///
    /// Scalar fields of the child win. Child libraries come first so that
    /// mod loaders can override vanilla ones; structured arguments are
    /// appended to the parent's.
    pub fn merge_onto(self, parent: VersionJson) -> Result<VersionJson, MetaError> {
        if let Some(expected) = &self.inherits_from {
            if *expected != parent.id {
                return Err(MetaError::InheritanceMismatch {
                    child: self.id.clone(),
                    expected: expected.clone(),
                    got: parent.id.clone(),
                });
            }
        }
        let child = self;
        let child_has_client = child.downloads.contains_key("client");
        let mut libraries = child.libraries;
        libraries.extend(parent.libraries);

        let arguments = match (parent.arguments, child.arguments) {
            (Some(mut p), Some(c)) => {
                p.game.extend(c.game);
                p.jvm.extend(c.jvm);
                Some(p)
            }
            (p, c) => c.or(p),
        };

        let mut downloads = parent.downloads;
        downloads.extend(child.downloads);

        Ok(VersionJson {
            id: child.id,
            inherits_from: parent.inherits_from,
            kind: child.kind.or(parent.kind),
            main_class: child.main_class.or(parent.main_class),
            minecraft_arguments: child.minecraft_arguments.or(parent.minecraft_arguments),
            arguments,
            asset_index: child.asset_index.or(parent.asset_index),
            assets: child.assets.or(parent.assets),
            downloads,
            libraries,
            java_version: child.java_version.or(parent.java_version),
            logging: child.logging.or(parent.logging),
            // A child without its own jar uses the parent's client jar.
            jar: if child_has_client {
                child.jar
            } else {
                child.jar.or(parent.jar).or(Some(parent.id))
            },
            release_time: child.release_time.or(parent.release_time),
            time: child.time.or(parent.time),
            minimum_launcher_version: child
                .minimum_launcher_version
                .max(parent.minimum_launcher_version),
            compliance_level: child.compliance_level.or(parent.compliance_level),
        })
    }

    /// Id of the version whose client jar should be used.
    pub fn jar_version(&self) -> &str {
        self.jar.as_deref().unwrap_or(&self.id)
    }
}

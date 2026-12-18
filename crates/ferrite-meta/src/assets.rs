use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::MetaError;

/// Contents of `assets/indexes/<id>.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AssetIndex {
    pub objects: BTreeMap<String, AssetObject>,
    /// Pre-1.6 indexes: copy objects into `<game dir>/resources`.
    #[serde(default)]
    pub map_to_resources: bool,
    /// 1.6 - 1.7.2 indexes: copy objects into `assets/virtual/<id>`.
    #[serde(default, rename = "virtual")]
    pub is_virtual: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AssetObject {
    pub hash: String,
    pub size: u64,
}

impl AssetIndex {
    pub fn from_slice(bytes: &[u8]) -> Result<Self, MetaError> {
        serde_json::from_slice(bytes).map_err(|source| MetaError::Parse {
            what: "asset index",
            source,
        })
    }
}

impl AssetObject {
    /// Path relative to the objects directory / assets base URL.
    pub fn relative_path(&self) -> String {
        let prefix = self.hash.get(..2).unwrap_or(&self.hash);
        format!("{prefix}/{}", self.hash)
    }
}

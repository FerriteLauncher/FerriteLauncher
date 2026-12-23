//! Game assets (sounds, languages, textures that are not in the jar).
//!
//! Assets are content-addressed objects described by an asset index.
//! Old versions additionally expect them under their names, either in
//! `assets/virtual/<index>` (1.6 - 1.7.2) or `<game dir>/resources`
//! (before 1.6); [`materialize`] creates those copies.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use ferrite_meta::{AssetIndex, AssetIndexRef, MetaError};
use ferrite_net::download::{DownloadTask, bytes_sha1};
use ferrite_net::{Client, NetError};
use ferrite_paths::{Layout, join_relative};

#[derive(Debug, thiserror::Error)]
pub enum AssetsError {
    #[error(transparent)]
    Net(#[from] NetError),
    #[error(transparent)]
    Meta(#[from] MetaError),
    #[error("asset index {id} checksum mismatch: expected {expected}, got {actual}")]
    Checksum {
        id: String,
        expected: String,
        actual: String,
    },
    #[error("I/O error on {path}")]
    Io {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
}

fn io_err(path: &Path) -> impl FnOnce(io::Error) -> AssetsError + '_ {
    move |source| AssetsError::Io {
        path: path.to_path_buf(),
        source,
    }
}

/// Load the asset index from disk if valid, otherwise download it.
pub fn fetch_index(
    client: &Client,
    layout: &Layout,
    index: &AssetIndexRef,
) -> Result<AssetIndex, AssetsError> {
    let path = layout.asset_index(&index.id);
    if let Ok(bytes) = fs::read(&path) {
        if bytes_sha1(&bytes) == index.sha1.to_ascii_lowercase() {
            return Ok(AssetIndex::from_slice(&bytes)?);
        }
    }
    let bytes = client.get_bytes(&index.url)?;
    let actual = bytes_sha1(&bytes);
    if actual != index.sha1.to_ascii_lowercase() {
        return Err(AssetsError::Checksum {
            id: index.id.clone(),
            expected: index.sha1.clone(),
            actual,
        });
    }
    let parsed = AssetIndex::from_slice(&bytes)?;
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(io_err(parent))?;
    }
    fs::write(&path, &bytes).map_err(io_err(&path))?;
    Ok(parsed)
}

/// Load an asset index that is already on disk (offline use).
pub fn load_local_index(layout: &Layout, id: &str) -> Result<AssetIndex, AssetsError> {
    let path = layout.asset_index(id);
    let bytes = fs::read(&path).map_err(io_err(&path))?;
    Ok(AssetIndex::from_slice(&bytes)?)
}

/// Download tasks for every object of the index.
pub fn plan_downloads(index: &AssetIndex, layout: &Layout, base_url: &str) -> Vec<DownloadTask> {
    index
        .objects
        .values()
        .map(|object| {
            DownloadTask::new(
                join_url(base_url, &object.relative_path()),
                layout.asset_object(&object.hash),
            )
            .sha1(Some(object.hash.clone()))
            .size(Some(object.size))
        })
        .collect()
}

fn join_url(base: &str, path: &str) -> String {
    if base.ends_with('/') {
        format!("{base}{path}")
    } else {
        format!("{base}/{path}")
    }
}

/// Values for the `${assets_root}` and `${game_assets}` placeholders.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AssetLocations {
    pub assets_root: PathBuf,
    /// Directory with name-addressed assets for legacy versions; equals
    /// `assets_root` for modern versions.
    pub game_assets: PathBuf,
}

/// Create the name-addressed copies that legacy versions need and return
/// the asset directories to pass to the game.
pub fn materialize(
    index: &AssetIndex,
    index_id: &str,
    layout: &Layout,
    game_dir: &Path,
) -> Result<AssetLocations, AssetsError> {
    let mut locations = AssetLocations {
        assets_root: layout.assets_dir(),
        game_assets: layout.assets_dir(),
    };
    let target = if index.map_to_resources {
        Some(game_dir.join("resources"))
    } else if index.is_virtual {
        Some(layout.virtual_assets_dir(index_id))
    } else {
        None
    };
    if let Some(target) = target {
        for (name, object) in &index.objects {
            let src = layout.asset_object(&object.hash);
            let dst = join_relative(&target, name);
            let up_to_date = fs::metadata(&dst).is_ok_and(|m| m.len() == object.size);
            if up_to_date {
                continue;
            }
            if let Some(parent) = dst.parent() {
                fs::create_dir_all(parent).map_err(io_err(parent))?;
            }
            let _ = fs::remove_file(&dst);
            if fs::hard_link(&src, &dst).is_err() {
                fs::copy(&src, &dst).map_err(io_err(&dst))?;
            }
        }
        locations.game_assets = target;
    }
    Ok(locations)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use ferrite_net::memory::MemoryTransport;

    use super::*;

    fn index_json(is_virtual: bool, map: bool) -> Vec<u8> {
        let hash = bytes_sha1(b"sound");
        format!(
            r#"{{"virtual":{is_virtual},"map_to_resources":{map},"objects":{{"sounds/a.ogg":{{"hash":"{hash}","size":5}}}}}}"#
        )
        .into_bytes()
    }

    #[test]
    fn fetches_and_caches_index() {
        let t = Arc::new(MemoryTransport::new());
        let body = index_json(false, false);
        t.route("http://i/17.json", 200, body.clone());
        let dir = tempfile::tempdir().unwrap();
        let layout = Layout::new(dir.path());
        let r = AssetIndexRef {
            id: "17".into(),
            sha1: bytes_sha1(&body),
            size: body.len() as u64,
            total_size: 5,
            url: "http://i/17.json".into(),
        };
        let client = Client::new(t.clone());
        let idx = fetch_index(&client, &layout, &r).unwrap();
        assert_eq!(idx.objects.len(), 1);
        fetch_index(&client, &layout, &r).unwrap();
        assert_eq!(t.request_count("http://i/17.json"), 1);

        let tasks = plan_downloads(&idx, &layout, "http://res/");
        let hash = bytes_sha1(b"sound");
        assert_eq!(tasks[0].url, format!("http://res/{}/{hash}", &hash[..2]));
        assert_eq!(tasks[0].dest, layout.asset_object(&hash));
    }

    #[test]
    fn virtual_and_resources_layouts() {
        let dir = tempfile::tempdir().unwrap();
        let layout = Layout::new(dir.path().join("root"));
        let hash = bytes_sha1(b"sound");
        let obj = layout.asset_object(&hash);
        fs::create_dir_all(obj.parent().unwrap()).unwrap();
        fs::write(&obj, b"sound").unwrap();
        let game = dir.path().join("game");

        let modern = AssetIndex::from_slice(&index_json(false, false)).unwrap();
        let loc = materialize(&modern, "17", &layout, &game).unwrap();
        assert_eq!(loc.game_assets, layout.assets_dir());

        let legacy = AssetIndex::from_slice(&index_json(true, false)).unwrap();
        let loc = materialize(&legacy, "legacy", &layout, &game).unwrap();
        assert_eq!(
            fs::read(loc.game_assets.join("sounds/a.ogg")).unwrap(),
            b"sound"
        );

        let pre16 = AssetIndex::from_slice(&index_json(false, true)).unwrap();
        let loc = materialize(&pre16, "pre-1.6", &layout, &game).unwrap();
        assert_eq!(loc.game_assets, game.join("resources"));
        assert!(game.join("resources/sounds/a.ogg").is_file());
    }
}

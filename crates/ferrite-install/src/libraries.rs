//! Turns the `libraries` list of a version into:
//!
//! * the ordered classpath,
//! * the native archives to extract, and
//! * the download tasks needed to have all of them on disk.
//!
//! It also extracts native archives into a directory.

use std::collections::HashSet;
use std::collections::hash_map::{Entry, HashMap};
use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};

use ferrite_meta::maven::Coordinate;
use ferrite_meta::rules::Environment;
use ferrite_meta::{Download, Library};
use ferrite_net::download::DownloadTask;
use ferrite_paths::Layout;

#[derive(Debug, thiserror::Error)]
pub enum LibraryError {
    #[error("library {name:?}")]
    Coordinate {
        name: String,
        #[source]
        source: ferrite_meta::maven::ParseError,
    },
    #[error("failed to extract natives from {archive}: {message}")]
    Extract { archive: PathBuf, message: String },
    #[error("I/O error on {path}")]
    Io {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
}

/// A native archive to unpack before launch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NativeArchive {
    pub path: PathBuf,
    /// Entry name prefixes to skip (usually `META-INF/`).
    pub exclude: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LibraryPlan {
    /// Library jars in classpath order (the client jar is not included).
    pub classpath: Vec<PathBuf>,
    pub natives: Vec<NativeArchive>,
    pub downloads: Vec<DownloadTask>,
    /// Files that are required but have no download URL (for example
    /// files generated locally by a mod loader installer).
    pub local_only: Vec<PathBuf>,
}

/// The version of a library that won, and what its entries gave so far.
struct Chosen {
    version: String,
    artifact: bool,
    natives: bool,
}

/// Resolve which libraries apply to `env` and where they live.
///
/// Libraries are deduplicated by group, artifact and classifier; the first
/// occurrence wins, which lets a child version override its parent.
///
/// Minecraft 1.12 to 1.18.2 lists a library with natives twice under the
/// same name: once for its jar and once more with the natives. A later
/// entry with the version that won therefore still adds what the entries
/// before it did not have.
pub fn plan(
    libraries: &[Library],
    env: &Environment,
    layout: &Layout,
    default_repository: &str,
) -> Result<LibraryPlan, LibraryError> {
    let mut plan = LibraryPlan::default();
    let mut chosen: HashMap<String, Chosen> = HashMap::new();
    let mut seen_paths = HashSet::new();

    for lib in libraries {
        if !ferrite_meta::rules::is_allowed(lib.rules.as_deref().unwrap_or(&[]), env) {
            continue;
        }
        let coord: Coordinate = lib
            .name
            .parse()
            .map_err(|source| LibraryError::Coordinate {
                name: lib.name.clone(),
                source,
            })?;
        let chosen = match chosen.entry(coord.key()) {
            Entry::Occupied(e) if e.get().version != coord.version => continue,
            Entry::Occupied(e) => e.into_mut(),
            Entry::Vacant(e) => e.insert(Chosen {
                version: coord.version.clone(),
                artifact: false,
                natives: false,
            }),
        };
        let repository = lib.url.as_deref().unwrap_or(default_repository);

        // Main artifact: goes on the classpath.
        let artifact = match &lib.downloads {
            Some(d) => d.artifact.clone(),
            // No download info at all: derive from the coordinate, unless
            // this is a natives-only legacy entry.
            None if lib.natives.is_none() => Some(Download {
                path: Some(coord.path()),
                sha1: lib.sha1.clone(),
                size: lib.size,
                url: ferrite_meta::maven::url(repository, &coord.path()),
            }),
            None => None,
        };
        if let Some(artifact) = artifact.filter(|_| !chosen.artifact) {
            chosen.artifact = true;
            let rel = artifact.path.clone().unwrap_or_else(|| coord.path());
            let path = layout.library(&rel);
            if seen_paths.insert(path.clone()) {
                add_file(&mut plan, &artifact, &path);
                plan.classpath.push(path);
            }
        }

        // Legacy natives: a classifier per OS, extracted before launch.
        if let Some(natives) = lib.natives.as_ref().filter(|_| !chosen.natives) {
            if let Some(classifier) = natives.get(env.os.as_str()) {
                chosen.natives = true;
                let classifier = classifier.replace("${arch}", env.arch_bits());
                let download = lib
                    .downloads
                    .as_ref()
                    .and_then(|d| d.classifiers.get(&classifier))
                    .cloned()
                    .unwrap_or_else(|| {
                        let rel = coord.with_classifier(&classifier).path();
                        Download {
                            url: ferrite_meta::maven::url(repository, &rel),
                            path: Some(rel),
                            sha1: None,
                            size: None,
                        }
                    });
                let rel = download
                    .path
                    .clone()
                    .unwrap_or_else(|| coord.with_classifier(&classifier).path());
                let path = layout.library(&rel);
                if seen_paths.insert(path.clone()) {
                    add_file(&mut plan, &download, &path);
                    plan.natives.push(NativeArchive {
                        path,
                        exclude: lib
                            .extract
                            .as_ref()
                            .map(|e| e.exclude.clone())
                            .unwrap_or_default(),
                    });
                }
            }
        }
    }
    Ok(plan)
}

fn add_file(plan: &mut LibraryPlan, download: &Download, path: &Path) {
    if download.url.is_empty() {
        plan.local_only.push(path.to_path_buf());
    } else {
        plan.downloads.push(
            DownloadTask::new(download.url.clone(), path)
                .sha1(download.sha1.clone())
                .size(download.size),
        );
    }
}

/// Clear `dest` and extract every native archive into it.
/// Returns the number of files written.
pub fn extract_natives(archives: &[NativeArchive], dest: &Path) -> Result<usize, LibraryError> {
    let io_err = |path: &Path| {
        let path = path.to_path_buf();
        move |source| LibraryError::Io { path, source }
    };
    if dest.exists() {
        fs::remove_dir_all(dest).map_err(io_err(dest))?;
    }
    fs::create_dir_all(dest).map_err(io_err(dest))?;

    let mut count = 0;
    for archive in archives {
        let extract_err = |message: String| LibraryError::Extract {
            archive: archive.path.clone(),
            message,
        };
        let file = File::open(&archive.path).map_err(io_err(&archive.path))?;
        let mut zip = zip::ZipArchive::new(file).map_err(|e| extract_err(e.to_string()))?;
        for i in 0..zip.len() {
            let mut entry = zip.by_index(i).map_err(|e| extract_err(e.to_string()))?;
            if entry.is_dir() {
                continue;
            }
            let name = entry.name().to_owned();
            if archive
                .exclude
                .iter()
                .any(|prefix| name.starts_with(prefix.as_str()))
            {
                continue;
            }
            // Refuse entries that would escape the destination.
            let Some(relative) = entry.enclosed_name() else {
                continue;
            };
            let out_path = dest.join(relative);
            if let Some(parent) = out_path.parent() {
                fs::create_dir_all(parent).map_err(io_err(parent))?;
            }
            let mut out = File::create(&out_path).map_err(io_err(&out_path))?;
            io::copy(&mut entry, &mut out).map_err(io_err(&out_path))?;
            count += 1;
        }
    }
    Ok(count)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::io::Write;

    use ferrite_meta::rules::OsName;

    use super::*;

    fn env(os: OsName) -> Environment {
        Environment {
            os,
            arch: "x86_64".into(),
            os_version: String::new(),
            features: BTreeMap::new(),
        }
    }

    fn libs(json: &str) -> Vec<Library> {
        serde_json::from_str(json).unwrap()
    }

    const REPO: &str = "https://libraries.minecraft.net/";

    #[test]
    fn modern_artifacts_and_rules() {
        let l = libs(
            r#"[
            {"name":"com.mojang:brigadier:1.3.10","downloads":{"artifact":{"path":"com/mojang/brigadier/1.3.10/brigadier-1.3.10.jar","sha1":"aa","size":1,"url":"https://l/b.jar"}}},
            {"name":"org.lwjgl:lwjgl:3.3.3:natives-linux","rules":[{"action":"allow","os":{"name":"linux"}}],
             "downloads":{"artifact":{"path":"org/lwjgl/lwjgl/3.3.3/lwjgl-3.3.3-natives-linux.jar","sha1":"bb","size":2,"url":"https://l/n.jar"}}}
        ]"#,
        );
        let layout = Layout::new("/r");
        let p = plan(&l, &env(OsName::Linux), &layout, REPO).unwrap();
        assert_eq!(p.classpath.len(), 2);
        assert_eq!(p.downloads.len(), 2);
        assert!(p.natives.is_empty());
        let p = plan(&l, &env(OsName::Windows), &layout, REPO).unwrap();
        assert_eq!(
            p.classpath,
            vec![PathBuf::from(
                "/r/libraries/com/mojang/brigadier/1.3.10/brigadier-1.3.10.jar"
            )]
        );
    }

    #[test]
    fn legacy_natives() {
        let l = libs(
            r#"[{"name":"org.lwjgl.lwjgl:lwjgl-platform:2.9.4",
                "downloads":{"classifiers":{"natives-linux":{"path":"p/linux.jar","sha1":"cc","size":3,"url":"https://l/linux.jar"}}},
                "extract":{"exclude":["META-INF/"]},
                "natives":{"linux":"natives-linux","windows":"natives-windows-${arch}"}}]"#,
        );
        let layout = Layout::new("/r");
        let p = plan(&l, &env(OsName::Linux), &layout, REPO).unwrap();
        assert!(p.classpath.is_empty());
        assert_eq!(p.natives.len(), 1);
        assert_eq!(p.natives[0].exclude, ["META-INF/"]);
        assert_eq!(p.downloads[0].url, "https://l/linux.jar");

        // Classifier not in downloads: derived from the coordinate.
        let p = plan(&l, &env(OsName::Windows), &layout, REPO).unwrap();
        assert_eq!(
            p.downloads[0].url,
            "https://libraries.minecraft.net/org/lwjgl/lwjgl/lwjgl-platform/2.9.4/lwjgl-platform-2.9.4-natives-windows-64.jar"
        );
    }

    /// The two entries of one library in 1.13 to 1.18.2: the jar, then the
    /// jar again with the natives.
    const SPLIT: &str = r#"
        {"name":"org.lwjgl:lwjgl:3.2.2","downloads":{"artifact":{"path":"l/lwjgl.jar","sha1":"aa","size":1,"url":"https://l/lwjgl.jar"}}},
        {"name":"org.lwjgl:lwjgl:3.2.2",
         "downloads":{"artifact":{"path":"l/lwjgl.jar","sha1":"aa","size":1,"url":"https://l/lwjgl.jar"},
                      "classifiers":{"natives-linux":{"path":"l/linux.jar","sha1":"bb","size":2,"url":"https://l/linux.jar"},
                                     "natives-windows":{"path":"l/windows.jar","sha1":"cc","size":3,"url":"https://l/windows.jar"}}},
         "natives":{"linux":"natives-linux","windows":"natives-windows"}}"#;

    #[test]
    fn natives_in_a_second_entry() {
        let entries = libs(&format!("[{SPLIT}]"));
        let mut reversed = entries.clone();
        reversed.reverse();
        for (os, native) in [(OsName::Linux, "linux"), (OsName::Windows, "windows")] {
            for l in [&entries, &reversed] {
                let p = plan(l, &env(os), &Layout::new("/r"), REPO).unwrap();
                assert_eq!(
                    p.classpath,
                    [PathBuf::from("/r/libraries/l/lwjgl.jar")],
                    "the jar is there once"
                );
                assert_eq!(p.natives.len(), 1);
                assert_eq!(
                    p.natives[0].path,
                    PathBuf::from(format!("/r/libraries/l/{native}.jar"))
                );
                assert_eq!(p.downloads.len(), 2);
            }
        }
    }

    /// A child version that brings its own version of the library leaves
    /// out both entries of its parent.
    #[test]
    fn a_child_version_replaces_both_entries() {
        let l = libs(&format!(
            r#"[{{"name":"org.lwjgl:lwjgl:3.3.1","url":"https://m/"}},{SPLIT}]"#
        ));
        let p = plan(&l, &env(OsName::Linux), &Layout::new("/r"), REPO).unwrap();
        assert_eq!(
            p.classpath,
            [PathBuf::from(
                "/r/libraries/org/lwjgl/lwjgl/3.3.1/lwjgl-3.3.1.jar"
            )]
        );
        assert!(p.natives.is_empty());
    }

    #[test]
    fn maven_style_and_dedup() {
        let l = libs(
            r#"[
            {"name":"org.ow2.asm:asm:9.7","url":"https://maven.fabricmc.net/"},
            {"name":"org.ow2.asm:asm:9.6"},
            {"name":"net.minecraftforge:generated:1","downloads":{"artifact":{"path":"gen.jar","url":""}}}
        ]"#,
        );
        let p = plan(&l, &env(OsName::Linux), &Layout::new("/r"), REPO).unwrap();
        assert_eq!(p.classpath.len(), 2);
        assert_eq!(p.downloads.len(), 1);
        assert_eq!(
            p.downloads[0].url,
            "https://maven.fabricmc.net/org/ow2/asm/asm/9.7/asm-9.7.jar"
        );
        assert_eq!(p.local_only, vec![PathBuf::from("/r/libraries/gen.jar")]);
    }

    #[test]
    fn extracts_with_excludes_and_no_escape() {
        let dir = tempfile::tempdir().unwrap();
        let jar = dir.path().join("n.jar");
        {
            let mut zip = zip::ZipWriter::new(File::create(&jar).unwrap());
            let opts = zip::write::SimpleFileOptions::default();
            zip.start_file("liblwjgl.so", opts).unwrap();
            zip.write_all(b"so").unwrap();
            zip.start_file("META-INF/MANIFEST.MF", opts).unwrap();
            zip.write_all(b"m").unwrap();
            zip.start_file("../evil.so", opts).unwrap();
            zip.write_all(b"x").unwrap();
            zip.finish().unwrap();
        }
        let out = dir.path().join("natives");
        fs::create_dir_all(&out).unwrap();
        fs::write(out.join("stale.so"), b"old").unwrap();
        let n = extract_natives(
            &[NativeArchive {
                path: jar,
                exclude: vec!["META-INF/".into()],
            }],
            &out,
        )
        .unwrap();
        assert_eq!(n, 1);
        assert!(out.join("liblwjgl.so").is_file());
        assert!(!out.join("stale.so").exists());
        assert!(!dir.path().join("evil.so").exists());
    }
}

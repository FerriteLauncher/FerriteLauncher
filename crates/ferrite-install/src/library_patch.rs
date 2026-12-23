//! Applies library overrides ([`ferrite_profile::library_override`]) to a version:
//! its `libraries` list, and the JVM arguments that name library files
//! (NeoForge puts its boot libraries on the module path by file path).
//!
//! The result is a new library list in the format of the version JSON,
//! so the usual library planning (downloads, classpath, natives) works on
//! it unchanged. Jars of replaced or added Maven libraries carry no
//! checksum here; the installer asks the repository for one.

use std::collections::BTreeSet;

use ferrite_meta::maven::Coordinate;
use ferrite_meta::{Argument, ArgumentValue, Arguments, Download, Library, LibraryDownloads};
use ferrite_profile::library_override::{
    LibraryChange, LibraryKey, LibraryOverride, LibraryOverrides, LibrarySource,
};

#[derive(Debug, thiserror::Error)]
pub enum PatchError {
    #[error("library {name:?} of the version")]
    Coordinate {
        name: String,
        #[source]
        source: ferrite_meta::maven::ParseError,
    },
}

/// Libraries after the overrides were applied.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Patched {
    pub libraries: Vec<Library>,
    /// Library files (paths relative to the libraries folder) that an
    /// override replaced: `(old, new)`.
    pub moved: Vec<(String, String)>,
    /// Library files that were left out.
    pub removed: Vec<String>,
    /// Indices into `libraries` of jars from a Maven repository that an
    /// override brought in; their checksum is not known yet.
    pub unchecked: Vec<usize>,
    /// Local jars (path relative to the libraries folder, SHA-1) that the
    /// launch needs.
    pub local_files: Vec<(String, String)>,
    /// What changed, one line per library, e.g.
    /// `org.lwjgl:lwjgl 3.3.3 -> 3.3.4`.
    pub changes: Vec<String>,
    /// Overrides that replace or remove a library the version does not
    /// have.
    pub unmatched: Vec<LibraryOverride>,
    /// Added libraries the version already had; they were replaced
    /// instead.
    pub already_present: Vec<LibraryKey>,
}

/// Path of a library's main jar relative to the libraries folder.
pub fn library_path(lib: &Library, coord: &Coordinate) -> String {
    lib.downloads
        .as_ref()
        .and_then(|d| d.artifact.as_ref())
        .and_then(|a| a.path.clone())
        .unwrap_or_else(|| coord.path())
}

/// Whether the library has a main jar (as opposed to an old-style
/// natives-only entry).
fn has_artifact(lib: &Library) -> bool {
    match &lib.downloads {
        Some(d) => d.artifact.is_some(),
        None => lib.natives.is_none(),
    }
}

/// The repository a library came from: its `url`, or its download URL
/// without the artifact path, or `default`.
fn repository_of(lib: &Library, coord: &Coordinate, default: &str) -> String {
    if let Some(url) = &lib.url {
        return url.clone();
    }
    let artifact = lib.downloads.as_ref().and_then(|d| d.artifact.as_ref());
    if let Some(a) = artifact {
        let path = a.path.clone().unwrap_or_else(|| coord.path());
        if let Some(base) = a.url.strip_suffix(&path) {
            if !base.is_empty() {
                return base.to_owned();
            }
        }
    }
    default.to_owned()
}

fn parse(lib: &Library) -> Result<Coordinate, PatchError> {
    lib.name.parse().map_err(|source| PatchError::Coordinate {
        name: lib.name.clone(),
        source,
    })
}

/// The library entry for `key` taken from `source`, keeping the rules
/// (and old-style natives) of `like` when it replaces a library.
fn library_from(
    key: &LibraryKey,
    classifier: Option<&str>,
    source: &LibrarySource,
    like: Option<(&Library, &Coordinate)>,
    default_repository: &str,
) -> Library {
    let coordinate = |version: &str| Coordinate {
        group: key.group.clone(),
        artifact: key.artifact.clone(),
        version: version.to_owned(),
        classifier: classifier.map(str::to_owned),
        extension: like.map_or_else(|| "jar".to_owned(), |(_, c)| c.extension.clone()),
    };
    let rules = like.and_then(|(l, _)| l.rules.clone());
    match source {
        LibrarySource::Maven {
            version,
            repository,
        } => {
            let coord = coordinate(version);
            let repository = repository.clone().unwrap_or_else(|| match like {
                Some((l, c)) => repository_of(l, c, default_repository),
                None => default_repository.to_owned(),
            });
            let artifact = like.is_none_or(|(l, _)| has_artifact(l)).then(|| Download {
                path: Some(coord.path()),
                sha1: None,
                size: None,
                url: ferrite_meta::maven::url(&repository, &coord.path()),
            });
            Library {
                name: coord.to_string(),
                downloads: Some(LibraryDownloads {
                    artifact,
                    classifiers: Default::default(),
                }),
                url: Some(repository),
                sha1: None,
                size: None,
                rules,
                natives: like.and_then(|(l, _)| l.natives.clone()),
                extract: like.and_then(|(l, _)| l.extract.clone()),
            }
        }
        LibrarySource::File { file, sha1 } => Library {
            name: coordinate("local").to_string(),
            downloads: Some(LibraryDownloads {
                artifact: Some(Download {
                    path: Some(file.clone()),
                    sha1: Some(sha1.clone()),
                    size: None,
                    url: String::new(),
                }),
                classifiers: Default::default(),
            }),
            url: None,
            sha1: Some(sha1.clone()),
            size: None,
            rules,
            natives: None,
            extract: None,
        },
    }
}

/// Whether `o` acts on the library `c`. A version replaces every
/// classifier the key covers; a local file stands for one jar, so it
/// replaces only the library whose classifier the key names exactly.
fn acts_on(o: &LibraryOverride, c: &Coordinate) -> bool {
    let classifier = c.classifier.as_deref();
    match &o.change {
        LibraryChange::Replace {
            source: LibrarySource::File { .. },
        }
        | LibraryChange::Add {
            source: LibrarySource::File { .. },
        } => o.library.names_exactly(&c.group, &c.artifact, classifier),
        _ => o.library.matches(&c.group, &c.artifact, classifier),
    }
}

/// Apply `overrides` to `libraries`. Libraries keep their order; a
/// replaced one stays where it was, added ones go to the end.
pub fn patch(
    libraries: &[Library],
    overrides: &LibraryOverrides,
    default_repository: &str,
) -> Result<Patched, PatchError> {
    let mut out = Patched::default();
    let mut used: BTreeSet<LibraryKey> = BTreeSet::new();
    let mut changes = BTreeSet::new();

    for lib in libraries {
        let coord = parse(lib)?;
        // The override naming this exact classifier wins over one for
        // every classifier of the library.
        let candidates: Vec<&LibraryOverride> =
            overrides.iter().filter(|o| acts_on(o, &coord)).collect();
        let found = candidates
            .iter()
            .find(|o| o.library.classifier == coord.classifier)
            .or(candidates.first())
            .copied();
        let Some(o) = found else {
            out.libraries.push(lib.clone());
            continue;
        };
        used.insert(o.library.clone());
        let old_path = library_path(lib, &coord);
        let shown = match &coord.classifier {
            Some(c) => format!("{}:{}:{c}", coord.group, coord.artifact),
            None => format!("{}:{}", coord.group, coord.artifact),
        };
        let source = match &o.change {
            LibraryChange::Remove => {
                out.removed.push(old_path);
                changes.insert(format!("{shown} {} removed", coord.version));
                continue;
            }
            LibraryChange::Add { source } => {
                out.already_present.push(o.library.clone());
                source
            }
            LibraryChange::Replace { source } => source,
        };
        let new = library_from(
            &o.library,
            coord.classifier.as_deref(),
            source,
            Some((lib, &coord)),
            default_repository,
        );
        let new_coord = parse(&new)?;
        let new_path = library_path(&new, &new_coord);
        changes.insert(format!("{shown} {} -> {source}", coord.version));
        if new_path != old_path {
            out.moved.push((old_path, new_path));
        }
        push_patched(&mut out, new, source);
    }

    for o in overrides.iter() {
        if used.contains(&o.library) {
            continue;
        }
        match &o.change {
            LibraryChange::Add { source } => {
                let new = library_from(
                    &o.library,
                    o.library.classifier.as_deref(),
                    source,
                    None,
                    default_repository,
                );
                changes.insert(format!("{} added ({source})", o.library));
                push_patched(&mut out, new, source);
            }
            LibraryChange::Replace { .. } | LibraryChange::Remove => {
                out.unmatched.push(o.clone());
            }
        }
    }
    out.changes = changes.into_iter().collect();
    out.already_present.sort();
    out.already_present.dedup();
    Ok(out)
}

fn push_patched(out: &mut Patched, lib: Library, source: &LibrarySource) {
    match source {
        LibrarySource::Maven { .. } => {
            if lib.downloads.as_ref().is_some_and(|d| d.artifact.is_some()) {
                out.unchecked.push(out.libraries.len());
            }
        }
        LibrarySource::File { file, sha1 } => {
            let entry = (file.clone(), sha1.clone());
            if !out.local_files.contains(&entry) {
                out.local_files.push(entry);
            }
        }
    }
    out.libraries.push(lib);
}

/// The `${library_directory}` form of a library path, as versions write
/// it in their arguments.
fn in_arguments(path: &str) -> String {
    format!("${{library_directory}}/{path}")
}

fn values_mut(arg: &mut Argument) -> Vec<&mut String> {
    match arg {
        Argument::Plain(s) => vec![s],
        Argument::Conditional { value, .. } => match value {
            ArgumentValue::One(s) => vec![s],
            ArgumentValue::Many(v) => v.iter_mut().collect(),
        },
    }
}

/// Point JVM arguments that name a moved library file at its new path.
/// Returns how many arguments changed.
pub fn rewrite_arguments(args: &mut Arguments, moved: &[(String, String)]) -> usize {
    let mut changed = 0;
    for arg in &mut args.jvm {
        for value in values_mut(arg) {
            let mut new = value.clone();
            for (old, to) in moved {
                new = new.replace(&in_arguments(old), &in_arguments(to));
            }
            if new != *value {
                *value = new;
                changed += 1;
            }
        }
    }
    changed
}

/// Library files from `paths` that the JVM arguments name, e.g. because
/// they are on the module path. Removing one of them breaks the launch.
pub fn named_in_arguments<'a>(args: &Arguments, paths: &'a [String]) -> Vec<&'a str> {
    paths
        .iter()
        .filter(|p| {
            let needle = in_arguments(p);
            args.jvm.iter().any(|a| match a {
                Argument::Plain(s) => s.contains(&needle),
                Argument::Conditional { value, .. } => {
                    value.values().iter().any(|v| v.contains(&needle))
                }
            })
        })
        .map(String::as_str)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(s: &str) -> LibraryKey {
        s.parse().unwrap()
    }

    fn libs(json: &str) -> Vec<Library> {
        serde_json::from_str(json).unwrap()
    }

    const MOJANG: &str = "https://libraries.minecraft.net/";

    fn vanilla() -> Vec<Library> {
        libs(
            r#"[
            {"name": "org.lwjgl:lwjgl:3.3.3", "downloads": {"artifact": {
                "path": "org/lwjgl/lwjgl/3.3.3/lwjgl-3.3.3.jar", "sha1": "aa", "size": 1,
                "url": "https://libraries.minecraft.net/org/lwjgl/lwjgl/3.3.3/lwjgl-3.3.3.jar"}}},
            {"name": "org.lwjgl:lwjgl:3.3.3:natives-linux", "downloads": {"artifact": {
                "path": "org/lwjgl/lwjgl/3.3.3/lwjgl-3.3.3-natives-linux.jar", "sha1": "bb", "size": 1,
                "url": "https://libraries.minecraft.net/org/lwjgl/lwjgl/3.3.3/lwjgl-3.3.3-natives-linux.jar"}},
             "rules": [{"action": "allow", "os": {"name": "linux"}}]},
            {"name": "org.ow2.asm:asm:9.6", "url": "https://maven.fabricmc.net/"},
            {"name": "org.slf4j:slf4j-api:2.0.9", "downloads": {"artifact": {
                "path": "org/slf4j/slf4j-api/2.0.9/slf4j-api-2.0.9.jar", "sha1": "cc", "size": 1,
                "url": "https://libraries.minecraft.net/org/slf4j/slf4j-api/2.0.9/slf4j-api-2.0.9.jar"}}}
        ]"#,
        )
    }

    fn overrides(list: Vec<LibraryOverride>) -> LibraryOverrides {
        LibraryOverrides::new(list)
    }

    #[test]
    fn nothing_to_do_keeps_the_list() {
        let p = patch(&vanilla(), &LibraryOverrides::default(), MOJANG).unwrap();
        assert_eq!(p.libraries, vanilla());
        assert!(p.changes.is_empty() && p.moved.is_empty());
    }

    #[test]
    fn a_version_replaces_every_classifier_from_the_same_repository() {
        let p = patch(
            &vanilla(),
            &overrides(vec![LibraryOverride::replace(
                key("org.lwjgl:lwjgl"),
                LibrarySource::maven("3.3.4", None),
            )]),
            "https://unused/",
        )
        .unwrap();
        assert_eq!(p.libraries.len(), 4);
        let main = &p.libraries[0];
        assert_eq!(main.name, "org.lwjgl:lwjgl:3.3.4");
        let a = main.downloads.as_ref().unwrap().artifact.as_ref().unwrap();
        assert_eq!(
            a.url,
            "https://libraries.minecraft.net/org/lwjgl/lwjgl/3.3.4/lwjgl-3.3.4.jar"
        );
        assert_eq!(a.sha1, None);
        let natives = &p.libraries[1];
        assert_eq!(natives.name, "org.lwjgl:lwjgl:3.3.4:natives-linux");
        // Rules stay, so the natives still only apply on Linux.
        assert_eq!(natives.rules, vanilla()[1].rules);
        assert_eq!(p.unchecked, [0, 1]);
        assert_eq!(
            p.moved[0],
            (
                "org/lwjgl/lwjgl/3.3.3/lwjgl-3.3.3.jar".to_owned(),
                "org/lwjgl/lwjgl/3.3.4/lwjgl-3.3.4.jar".to_owned()
            )
        );
        assert_eq!(
            p.changes,
            [
                "org.lwjgl:lwjgl 3.3.3 -> 3.3.4",
                "org.lwjgl:lwjgl:natives-linux 3.3.3 -> 3.3.4"
            ]
        );
    }

    #[test]
    fn repositories_and_classifiers() {
        let p = patch(
            &vanilla(),
            &overrides(vec![
                // From the loader's own repository (`url`).
                LibraryOverride::replace(key("org.ow2.asm:asm"), LibrarySource::maven("9.8", None)),
                // Only the natives, from another repository.
                LibraryOverride::replace(
                    key("org.lwjgl:lwjgl:natives-linux"),
                    LibrarySource::maven("3.3.5", Some("https://repo1.maven.org/maven2".into())),
                ),
            ]),
            MOJANG,
        )
        .unwrap();
        assert_eq!(p.libraries[0], vanilla()[0]);
        assert_eq!(
            p.libraries[1]
                .downloads
                .as_ref()
                .unwrap()
                .artifact
                .as_ref()
                .unwrap()
                .url,
            "https://repo1.maven.org/maven2/org/lwjgl/lwjgl/3.3.5/lwjgl-3.3.5-natives-linux.jar"
        );
        assert_eq!(
            p.libraries[2]
                .downloads
                .as_ref()
                .unwrap()
                .artifact
                .as_ref()
                .unwrap()
                .url,
            "https://maven.fabricmc.net/org/ow2/asm/asm/9.8/asm-9.8.jar"
        );
    }

    #[test]
    fn remove_add_and_local_files() {
        let sha1 = "0123456789abcdef0123456789abcdef01234567".to_owned();
        let p = patch(
            &vanilla(),
            &overrides(vec![
                LibraryOverride::remove(key("org.slf4j:slf4j-api")),
                LibraryOverride::add(key("org.example:extra"), LibrarySource::maven("1.0", None)),
                // A file names exactly one jar: the natives stay.
                LibraryOverride::replace(
                    key("org.lwjgl:lwjgl"),
                    LibrarySource::File {
                        file: "ferrite-local/0123/lwjgl-patched.jar".into(),
                        sha1: sha1.clone(),
                    },
                ),
                LibraryOverride::remove(key("org.nothing:here")),
            ]),
            MOJANG,
        )
        .unwrap();
        let names: Vec<&str> = p.libraries.iter().map(|l| l.name.as_str()).collect();
        assert_eq!(
            names,
            [
                "org.lwjgl:lwjgl:local",
                "org.lwjgl:lwjgl:3.3.3:natives-linux",
                "org.ow2.asm:asm:9.6",
                "org.example:extra:1.0"
            ]
        );
        let local = p.libraries[0]
            .downloads
            .as_ref()
            .unwrap()
            .artifact
            .as_ref()
            .unwrap();
        assert_eq!(local.url, "");
        assert_eq!(
            local.path.as_deref(),
            Some("ferrite-local/0123/lwjgl-patched.jar")
        );
        assert_eq!(
            p.local_files,
            [("ferrite-local/0123/lwjgl-patched.jar".to_owned(), sha1)]
        );
        assert_eq!(p.removed, ["org/slf4j/slf4j-api/2.0.9/slf4j-api-2.0.9.jar"]);
        assert_eq!(p.unchecked, [3]);
        assert_eq!(
            p.libraries[3]
                .downloads
                .as_ref()
                .unwrap()
                .artifact
                .as_ref()
                .unwrap()
                .url,
            "https://libraries.minecraft.net/org/example/extra/1.0/extra-1.0.jar"
        );
        assert_eq!(
            p.unmatched,
            [LibraryOverride::remove(key("org.nothing:here"))]
        );
        assert!(
            p.changes
                .contains(&"org.slf4j:slf4j-api 2.0.9 removed".to_owned())
        );
        assert!(
            p.changes
                .contains(&"org.example:extra added (1.0)".to_owned())
        );
    }

    #[test]
    fn adding_a_library_the_version_has_replaces_it() {
        let p = patch(
            &vanilla(),
            &overrides(vec![LibraryOverride::add(
                key("org.slf4j:slf4j-api"),
                LibrarySource::maven("2.0.16", None),
            )]),
            MOJANG,
        )
        .unwrap();
        assert_eq!(p.libraries.len(), 4);
        assert_eq!(p.libraries[3].name, "org.slf4j:slf4j-api:2.0.16");
        assert_eq!(p.already_present, [key("org.slf4j:slf4j-api")]);
    }

    #[test]
    fn an_override_for_one_classifier_wins() {
        let p = patch(
            &vanilla(),
            &overrides(vec![
                LibraryOverride::replace(
                    key("org.lwjgl:lwjgl"),
                    LibrarySource::maven("3.3.4", None),
                ),
                LibraryOverride::replace(
                    key("org.lwjgl:lwjgl:natives-linux"),
                    LibrarySource::maven("3.3.5", None),
                ),
            ]),
            MOJANG,
        )
        .unwrap();
        assert_eq!(p.libraries[0].name, "org.lwjgl:lwjgl:3.3.4");
        assert_eq!(p.libraries[1].name, "org.lwjgl:lwjgl:3.3.5:natives-linux");
        assert!(p.unmatched.is_empty());
    }

    #[test]
    fn old_style_natives_keep_their_layout() {
        let legacy = libs(
            r#"[{"name": "org.lwjgl.lwjgl:lwjgl-platform:2.9.4",
                 "natives": {"linux": "natives-linux"}, "extract": {"exclude": ["META-INF/"]},
                 "downloads": {"classifiers": {"natives-linux": {
                    "path": "org/lwjgl/lwjgl/lwjgl-platform/2.9.4/lwjgl-platform-2.9.4-natives-linux.jar",
                    "sha1": "dd", "size": 1,
                    "url": "https://libraries.minecraft.net/org/lwjgl/lwjgl/lwjgl-platform/2.9.4/lwjgl-platform-2.9.4-natives-linux.jar"}}}}]"#,
        );
        let p = patch(
            &legacy,
            &overrides(vec![LibraryOverride::replace(
                key("org.lwjgl.lwjgl:lwjgl-platform"),
                LibrarySource::maven("2.9.5", None),
            )]),
            MOJANG,
        )
        .unwrap();
        let lib = &p.libraries[0];
        // No main jar is invented for a natives-only entry.
        assert!(lib.downloads.as_ref().unwrap().artifact.is_none());
        assert_eq!(lib.natives, legacy[0].natives);
        assert_eq!(lib.extract, legacy[0].extract);
        assert_eq!(lib.url.as_deref(), Some(MOJANG));
        assert!(p.unchecked.is_empty());
    }

    #[test]
    fn module_path_arguments_follow_moved_files() {
        let mut args: Arguments = serde_json::from_str(
            r#"{"game": [], "jvm": [
                "-DignoreList=client-extra,${version_name}.jar",
                "-p",
                "${library_directory}/cpw/mods/bootstraplauncher/2.0.2/bootstraplauncher-2.0.2.jar${classpath_separator}${library_directory}/org/ow2/asm/asm/9.10.1/asm-9.10.1.jar",
                {"rules": [], "value": ["-Dx=${library_directory}/org/ow2/asm/asm/9.10.1/asm-9.10.1.jar"]}
            ]}"#,
        )
        .unwrap();
        let moved = vec![(
            "org/ow2/asm/asm/9.10.1/asm-9.10.1.jar".to_owned(),
            "org/ow2/asm/asm/9.11/asm-9.11.jar".to_owned(),
        )];
        assert_eq!(rewrite_arguments(&mut args, &moved), 2);
        let text = serde_json::to_string(&args).unwrap();
        assert!(!text.contains("9.10.1"), "{text}");
        assert!(text.contains("${library_directory}/org/ow2/asm/asm/9.11/asm-9.11.jar"));
        let removed = vec![
            "cpw/mods/bootstraplauncher/2.0.2/bootstraplauncher-2.0.2.jar".to_owned(),
            "org/slf4j/slf4j-api/2.0.9/slf4j-api-2.0.9.jar".to_owned(),
        ];
        assert_eq!(
            named_in_arguments(&args, &removed),
            ["cpw/mods/bootstraplauncher/2.0.2/bootstraplauncher-2.0.2.jar"]
        );
    }
}

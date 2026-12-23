//! A quick look inside a pack's zip, to warn about files that will not
//! work as the kind of pack they are added as.

use std::fs::File;
use std::path::Path;

use crate::model::PackKind;

/// Most entry names looked at.
const MAX_ENTRIES: usize = 100_000;

/// Why the zip at `path` may not work as a pack of `kind`, or `None` when
/// it looks right. Only the zip's list of names is read.
///
/// Minecraft wants `pack.mcmeta` at the top of a resource pack; Iris and
/// Oculus want a `shaders/` folder at the top of a shader pack. A zip that
/// has them one folder down was usually zipped from the outside.
pub fn check_contents(path: &Path, kind: PackKind) -> Option<String> {
    let file = File::open(path).ok()?;
    let zip = match zip::ZipArchive::new(file) {
        Ok(z) => z,
        Err(e) => return Some(format!("it could not be read as a zip file ({e})")),
    };
    let names: Vec<String> = zip
        .file_names()
        .take(MAX_ENTRIES)
        .map(|n| n.replace('\\', "/"))
        .collect();
    let has = |p: &dyn Fn(&str) -> bool| names.iter().any(|n| p(n));
    let at_top_meta = has(&|n| n == "pack.mcmeta");
    let at_top_shaders = has(&|n| n.starts_with("shaders/"));
    let nested = |want: &str| {
        names.iter().any(|n| {
            n.split_once('/').is_some_and(|(top, rest)| {
                !top.is_empty() && (rest == want || rest.starts_with(want))
            })
        })
    };
    match kind {
        PackKind::ResourcePack if at_top_meta => None,
        PackKind::Shader if at_top_shaders => None,
        PackKind::ResourcePack if at_top_shaders => Some(
            "it looks like a shader pack (it has a shaders folder but no pack.mcmeta); \
             add it as a shader instead"
                .to_owned(),
        ),
        PackKind::Shader if at_top_meta => Some(
            "it looks like a resource pack (it has pack.mcmeta but no shaders folder); \
             add it as a resource pack instead"
                .to_owned(),
        ),
        PackKind::ResourcePack if nested("pack.mcmeta") => Some(
            "its pack.mcmeta is inside a folder of the zip; Minecraft only finds it at the \
             top, so zip the files inside that folder instead"
                .to_owned(),
        ),
        PackKind::Shader if nested("shaders/") => Some(
            "its shaders folder is inside another folder of the zip; Iris only finds it at \
             the top, so zip the files inside that folder instead"
                .to_owned(),
        ),
        PackKind::ResourcePack => {
            Some("it has no pack.mcmeta, so Minecraft will not list it".to_owned())
        }
        PackKind::Shader => Some("it has no shaders folder, so Iris will not list it".to_owned()),
    }
}

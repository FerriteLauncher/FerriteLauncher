use std::io::Write as _;

use serde_json::json;

use super::*;
use crate::jars::tests::{Env, jar};

/// A zip with these files; what is in one hardly matters.
fn zip(files: &[&str]) -> Vec<u8> {
    let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    for name in files {
        zip.start_file::<_, ()>(*name, Default::default()).unwrap();
        let text = match *name {
            "manifest.json" => json!({
                "manifestType": "minecraftModpack", "manifestVersion": 1, "name": "Pack",
                "version": "3", "minecraft": {"version": "1.20.1",
                    "modLoaders": [{"id": "forge-47.2.0", "primary": true}]},
                "files": [], "overrides": "overrides",
            }),
            "modrinth.index.json" => json!({
                "formatVersion": 1, "game": "minecraft", "versionId": "2", "name": "Pack",
                "files": [], "dependencies": {"minecraft": "1.21.1", "fabric-loader": "0.16.0"},
            }),
            name => json!(name),
        };
        zip.write_all(text.to_string().as_bytes()).unwrap();
    }
    zip.finish().unwrap().into_inner()
}

impl Env {
    fn offer_files(&self, paths: &[PathBuf]) -> OfferedFiles {
        self.launcher.offer_files(&self.profile, paths).unwrap()
    }

    fn only(&self, name: &str, files: &[&str]) -> OfferedFile {
        let offer = self.offer_files(&[self.file(name, &zip(files))]);
        assert!(offer.jars.is_none(), "{name}: taken for a mod");
        assert_eq!(offer.files.len(), 1);
        offer.files.into_iter().next().unwrap()
    }

    /// Do what is suggested with all.
    fn add_all(&self, offer: OfferedFiles) -> AddedFiles {
        let suggested = |f: OfferedFile| {
            let way = f.ways[0];
            (f, way)
        };
        let files: Vec<_> = offer.files.into_iter().map(suggested).collect();
        self.launcher.add_files(&self.profile, &files, &|_| true)
    }

    fn game_dir(&self) -> PathBuf {
        self.launcher.game_dir_of(&self.profile).unwrap()
    }
}

const RESOURCES: FileWay = FileWay::Pack(PackKind::ResourcePack);
const SHADERS: FileWay = FileWay::Pack(PackKind::Shader);

#[test]
fn what_a_file_is_follows_from_what_is_in_it() {
    let e = Env::new();
    let sure: [(&str, &[&str], FileWay); 9] = [
        ("a.zip", &["pack.mcmeta", "assets/a.png"], RESOURCES),
        ("b.zip", &["pack.mcmeta", "new/assets/a.png"], RESOURCES),
        // Zipped with its folder, by a Mac.
        (
            "c.zip",
            &["C/pack.mcmeta", "C/assets/a", "__MACOSX/C/x"],
            RESOURCES,
        ),
        ("d.jar", &["pack.mcmeta", "assets/a.png"], RESOURCES),
        ("e.zip", &["shaders/final.fsh"], SHADERS),
        (
            "f.zip",
            &["F/shaders/final.fsh", "pack.mcmeta/x"],
            FileWay::Leave,
        ),
        ("g.zip", &["G/shaders/final.fsh", "read me.txt"], SHADERS),
        ("h.zip", &["level.dat", "region/r.0.0.mca"], FileWay::World),
        (
            "i.zip",
            &["maps/One/level.dat", "maps/hello.txt"],
            FileWay::World,
        ),
    ];
    for (name, files, way) in sure {
        let file = e.only(name, files);
        assert_eq!(file.ways[0], way, "{name}");
        assert_eq!(file.is_plain(), way != FileWay::Leave, "{name}");
    }

    let told = |name: &str, files: &[&str]| {
        let mut file = e.only(name, files);
        assert_eq!(file.ways[0], FileWay::Leave, "{name}");
        file.news.remove(0)
    };
    assert_eq!(
        told("a.zip", &["pack.mcmeta", "data/x"]),
        FileNews::DataPack
    );
    assert_eq!(told("a.zip", &["level.dat", "db/1.ldb"]), FileNews::Bedrock);
    assert_eq!(told("a.mcpack", &["manifest.json"]), FileNews::Bedrock);
    assert_eq!(told("a.zip", &["one.jar", "two.jar"]), FileNews::Unknown);
    let rar = e.offer_files(&[e.file("a.zip", b"Rar!\x1a\x07 and more")]);
    assert_eq!(rar.files[0].news, [FileNews::OtherArchive]);
    let broken = e.offer_files(&[e.file("a.zip", b"PK")]);
    assert!(matches!(
        broken.files[0].news[..],
        [FileNews::Unreadable(_)]
    ));
    let text = e.offer_files(&[e.file("a.txt", b"text")]);
    assert_eq!(text.files[0].news, [FileNews::Unknown]);
}

#[test]
fn what_could_be_two_things_is_asked() {
    use FileKind::{DataPack, ResourcePack, ShaderPack, World};
    let e = Env::new();
    let cases: [(&[&str], &[FileKind], &[FileWay]); 4] = [
        (&["pack.mcmeta"], &[ResourcePack, DataPack], &[RESOURCES]),
        (
            &["pack.mcmeta", "assets/a", "data/a"],
            &[ResourcePack, DataPack],
            &[RESOURCES],
        ),
        (
            &["pack.mcmeta", "assets/a", "shaders/a"],
            &[ShaderPack, ResourcePack],
            &[SHADERS, RESOURCES],
        ),
        (
            &["pack.mcmeta", "assets/a", "level.dat"],
            &[World, ResourcePack],
            &[FileWay::World, RESOURCES],
        ),
    ];
    for (files, kinds, ways) in cases {
        let file = e.only("a.zip", files);
        assert_eq!(file.news, [FileNews::Several(kinds.to_vec())]);
        assert_eq!(file.ways[0], FileWay::Leave, "put somewhere on a guess");
        assert_eq!(file.ways[1..], *ways);
    }
    let file = e.only("a.zip", &["pack.mcmeta", "assets/a", "shaders/a"]);
    let done = e
        .launcher
        .add_files(&e.profile, &[(file, SHADERS)], &|_| true);
    assert_eq!(
        done.added,
        [AddedFile::Pack(PackKind::Shader, "a.zip".into())]
    );
}

#[test]
fn several_kinds_at_once_each_find_their_place() {
    let e = Env::new();
    let folder = e.dir.path().join("downloads/Look");
    fs::create_dir_all(folder.join("assets")).unwrap();
    fs::write(folder.join("pack.mcmeta"), "x").unwrap();
    fs::write(folder.join("assets/a.png"), "x").unwrap();
    let paths = [
        e.file("mod.jar", &jar("m", "1", json!({}))),
        // Some old mods are zips.
        e.file("other.zip", &jar("o", "1", json!({}))),
        // Told to be no mod where the mods are.
        e.file("plugin.jar", &zip(&["plugin.yml"])),
        folder,
        e.file("Light.zip", &zip(&["shaders/final.fsh"])),
        e.file("Map.zip", &zip(&["Island/level.dat", "Island/region/a"])),
    ];
    let offer = e.offer_files(&paths);
    assert_eq!(offer.jars.as_ref().unwrap().jars.len(), 3);
    assert_eq!(offer.files.len(), 3);
    let done = e.add_all(offer);
    assert!(done.failed.is_empty(), "{:?}", done.failed);
    let [
        AddedFile::Pack(PackKind::ResourcePack, look),
        AddedFile::Pack(PackKind::Shader, light),
        AddedFile::World(island),
    ] = &done.added[..]
    else {
        panic!("{:?}", done.added)
    };
    assert_eq!((&look[..], &light[..]), ("Look.zip", "Light.zip"));
    assert_eq!(island.folder, "Island");
    let game = e.game_dir();
    assert!(game.join("saves/Island/region/a").exists());
    let options = fs::read_to_string(game.join("options.txt")).unwrap();
    assert!(options.contains("file/Look.zip"), "it is not on: {options}");

    // Again: the packs are there, and the world becomes another one.
    let offer = e.offer_files(&paths[4..]);
    assert!(offer.files[0].is_there());
    assert_eq!(offer.files[1].news, [FileNews::WorldBeside]);
    e.add_all(offer);
    assert!(game.join("saves/Island (1)").exists());
    let worlds = e.offer_files(&[game.join("saves")]).files;
    assert_eq!(worlds.len(), 2);
    assert!(worlds.iter().all(OfferedFile::is_there));
}

#[test]
fn a_pack_with_the_name_of_another_gets_a_new_one() {
    let e = Env::new();
    let one = e.offer_files(&[e.file("A.zip", &zip(&["pack.mcmeta", "assets/1"]))]);
    e.add_all(one);
    let two = e.offer_files(&[e.file("A.zip", &zip(&["pack.mcmeta", "assets/2"]))]);
    let news = FileNews::PackRenamed("A (2).zip".into());
    assert_eq!(two.files[0].news, [news]);
    assert_eq!(two.files[0].news_for(FileWay::Leave).count(), 0);
    let done = e.add_all(two);
    let name = "A (2).zip".to_owned();
    assert_eq!(done.added, [AddedFile::Pack(PackKind::ResourcePack, name)]);
}

#[test]
fn a_world_of_a_newer_game_is_asked_about() {
    let e = Env::new();
    let versions = [
        ("1.21.4", "1.21.1", true),
        ("26.1", "1.21.1", true),
        ("1.21.1", "1.21.1", false),
        ("1.8.9", "1.21.1", false),
        ("24w14a", "1.21.1", false),
    ];
    for (world, ours, asks) in versions {
        let newer = is_release(world) && is_release(ours) && is_newer(world, ours);
        assert_eq!(newer, asks, "{world} in {ours}");
    }
    let two = e.offer_files(&[e.file("a.zip", &zip(&["a/level.dat", "b/level.dat"]))]);
    let one_of = FileNews::OneOf(2, "a.zip".into());
    assert!(two.files.iter().all(|f| f.news == [one_of.clone()]));
    let names: Vec<_> = two.files.iter().map(|f| &f.title[..]).collect();
    assert_eq!(names, ["a", "b"]);
}

#[test]
fn a_modpack_is_never_added_without_asking() {
    let mut e = Env::new();
    let modrinth = e.only("a.mrpack", &["modrinth.index.json", "overrides/x"]);
    let all = [FileWay::NewProfile, FileWay::Modpack, FileWay::Leave];
    assert_eq!(
        (&modrinth.title[..], modrinth.ways.clone()),
        ("Pack", all.into())
    );
    assert_eq!(modrinth.version.as_deref(), Some("2"));
    assert!(!modrinth.is_plain() && modrinth.news.is_empty());
    // For another game. What it brings does not make it something else.
    let files = [
        "manifest.json",
        "overrides/saves/a/level.dat",
        "pack.mcmeta",
    ];
    let other = e.only("b.zip", &files);
    assert_eq!(other.ways, [FileWay::NewProfile, FileWay::Leave]);
    let text = other.news[0].message();
    assert!(text.contains("Minecraft 1.20.1 with Forge"), "{text}");
    assert!(text.contains("Minecraft 1.21.1 with Fabric"), "{text}");

    // Without a loader there is no place for mods.
    e.profile.loader = None;
    let modrinth = e.only("a.mrpack", &["modrinth.index.json"]);
    assert_eq!(modrinth.ways, [FileWay::NewProfile, FileWay::Leave]);
    let mods = e.offer_files(&[e.file("m.jar", &jar("m", "1", json!({})))]);
    assert!(mods.jars.is_none());
    assert_eq!(mods.files[0].news, [FileNews::NoLoader]);
}

#[test]
fn a_copy_that_is_ended_ends_all() {
    let e = Env::new();
    let paths = [
        e.file("a.zip", &zip(&["a/level.dat"])),
        e.file("b.zip", &zip(&["b/level.dat"])),
    ];
    let files = e.offer_files(&paths).files;
    let files: Vec<_> = files.into_iter().map(|f| (f, FileWay::World)).collect();
    let done = e.launcher.add_files(&e.profile, &files, &|_| false);
    assert!(done.added.is_empty());
    let [(title, error)] = &done.failed[..] else {
        panic!("{:?}", done.failed)
    };
    assert!(title == "a" && is_cancelled(error));
    let saves = fs::read_dir(e.game_dir().join("saves")).unwrap();
    assert_eq!(saves.count(), 0);
}

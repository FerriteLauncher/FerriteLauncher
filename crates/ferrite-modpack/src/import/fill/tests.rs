use std::time::Duration;

use super::*;
use crate::import::{read_record, write_record};
use crate::{FileOrigin, PackFormat, PackInfo, PackRecord};

struct Env {
    dir: tempfile::TempDir,
    downloads: Downloads,
}

fn blocked(path: &str, sha1: Option<&[u8]>, size: Option<u64>) -> BlockedFile {
    BlockedFile {
        path: PackPath::parse(path).unwrap(),
        title: None,
        sha1: sha1.map(ferrite_net::download::bytes_sha1),
        size,
        page_url: None,
        origin: FileOrigin::Modrinth,
    }
}

/// A file as CurseForge describes nearly all of them.
fn known(path: &str, body: &[u8]) -> BlockedFile {
    blocked(path, Some(body), Some(body.len() as u64))
}

impl Env {
    fn new(missing: Vec<BlockedFile>) -> Self {
        let env = Env {
            dir: tempfile::tempdir().unwrap(),
            downloads: Downloads::default(),
        };
        fs::create_dir_all(env.dir()).unwrap();
        env.add_pack("game", missing);
        env
    }

    fn add_pack(&self, name: &str, missing: Vec<BlockedFile>) -> PathBuf {
        let game = self.dir.path().join(name);
        fs::create_dir_all(&game).unwrap();
        let info = PackInfo {
            format: PackFormat::CurseForge,
            name: "Pack".into(),
            version: None,
            author: None,
            summary: None,
            minecraft: "1.21.1".into(),
            loader: None,
        };
        let mut record = PackRecord::new(&info, None);
        record.blocked = missing;
        write_record(&game, &record).unwrap();
        game
    }

    fn game(&self) -> PathBuf {
        self.dir.path().join("game")
    }

    fn dir(&self) -> PathBuf {
        self.dir.path().join("Downloads")
    }

    fn put(&self, name: &str, body: &[u8]) {
        fs::write(self.dir().join(name), body).unwrap();
    }

    /// As the watch does every few seconds.
    fn tick(&mut self) -> FillReport {
        assert!(self.downloads.look(&[self.dir()]).is_empty());
        self.downloads
            .fill(&self.game(), Filling::ByItself)
            .unwrap()
    }

    /// The names and contents in the Downloads folder.
    fn listing(&self) -> Vec<(String, Vec<u8>)> {
        let mut all: Vec<_> = fs::read_dir(self.dir())
            .unwrap()
            .flatten()
            .map(|e| {
                (
                    e.file_name().into_string().unwrap(),
                    fs::read(e.path()).unwrap(),
                )
            })
            .collect();
        all.sort();
        all
    }
}

fn names(list: &[(PackPath, PathBuf)]) -> Vec<&str> {
    list.iter().map(|(p, _)| p.as_str()).collect()
}

#[test]
fn a_file_is_taken_when_its_download_is_finished() {
    let mut env = Env::new(vec![
        known("mods/a.jar", b"mod a, all of it"),
        known("mods/b.jar", b"mod b"),
    ]);
    assert_eq!(env.tick().missing.len(), 2);

    // Firefox: an empty file with the name, and the data beside it.
    env.put("a.jar", b"");
    env.put("a.Xy12.jar.part", b"mod a, al");
    for _ in 0..2 {
        let r = env.tick();
        assert!(r.placed.is_empty() && r.mismatched.is_empty(), "{r:?}");
    }
    fs::rename(env.dir().join("a.Xy12.jar.part"), env.dir().join("a.jar")).unwrap();
    env.put("a.jar", b"mod a, all of it");
    let r = env.tick();
    assert_eq!(names(&r.placed), ["mods/a.jar"]);
    assert_eq!(r.missing.len(), 1);

    // Chrome: a name of its own until the end, and a number after it.
    env.put("Unconfirmed 1.crdownload", b"mod");
    assert!(env.tick().placed.is_empty());
    fs::remove_file(env.dir().join("Unconfirmed 1.crdownload")).unwrap();
    env.put("b (1).jar", b"mod b");
    let before = env.listing();
    let r = env.tick();
    assert_eq!(names(&r.placed), ["mods/b.jar"]);
    assert!(r.missing.is_empty());
    assert_eq!(fs::read(env.game().join("mods/b.jar")).unwrap(), b"mod b");
    assert_eq!(env.listing(), before, "the downloads stay as they are");

    let record = read_record(&env.game()).unwrap().unwrap();
    assert!(record.blocked.is_empty());
    assert_eq!(record.files.len(), 2);
    assert_eq!(env.tick(), FillReport::default());
}

#[test]
fn a_file_of_the_final_size_from_the_start_is_not_taken_early() {
    // As download managers do that reserve the space first.
    let mut env = Env::new(vec![known("mods/a.jar", b"0123456789")]);
    env.put("a.jar", b"01234\0\0\0\0\0");
    let r = env.tick();
    assert!(r.placed.is_empty() && r.mismatched.is_empty(), "{r:?}");
    // The same time as before: the clock of the file system is coarse.
    let time = fs::metadata(env.dir().join("a.jar"))
        .unwrap()
        .modified()
        .unwrap();
    env.put("a.jar", b"0123456789");
    let file = fs::File::options()
        .write(true)
        .open(env.dir().join("a.jar"))
        .unwrap();
    file.set_modified(time).unwrap();
    drop(file);
    assert_eq!(names(&env.tick().placed), ["mods/a.jar"]);
}

#[test]
fn another_file_with_the_name_is_told_once_it_is_finished() {
    let mut env = Env::new(vec![known("mods/a.jar", b"version 1")]);
    env.put("A.jar", b"version 2");
    assert!(env.tick().mismatched.is_empty(), "it may still be arriving");
    let r = env.tick();
    assert_eq!(r.mismatched.len(), 1);
    assert_eq!(r.missing.len(), 1);
    // It is not read again as long as it stays as it is.
    let seen = &env.downloads.files[&env.dir().join("A.jar")];
    assert!(seen.settled && seen.sha1.is_some());
    // The right one beside it is all that counts.
    env.put("a (1).jar", b"version 1");
    let r = env.tick();
    assert_eq!(names(&r.placed), ["mods/a.jar"]);
    assert!(r.mismatched.is_empty());
}

#[test]
fn without_a_sha1_the_name_and_the_size_must_be_right_and_stay() {
    let mut env = Env::new(vec![
        blocked("mods/a.jar", None, Some(5)),
        blocked("mods/b.jar", None, None),
    ]);
    env.put("a (1).jar", b"mod a");
    env.put("a.jar", b"mod");
    env.put("b.jar", b"mod b");
    assert!(env.tick().placed.is_empty());
    assert_eq!(names(&env.tick().mismatched), ["mods/a.jar"]);
    env.put("a.jar", b"mod a");
    assert!(env.tick().placed.is_empty(), "it may still be arriving");
    let r = env.tick();
    assert_eq!(names(&r.placed), ["mods/a.jar"]);
    // Nothing tells whether this is the right file, so it takes a user.
    assert_eq!(r.missing[0].path.as_str(), "mods/b.jar");
    assert!(env.tick().placed.is_empty());
    let r = fill_blocked(&env.game(), &[env.dir()]).unwrap();
    assert_eq!(names(&r.placed), ["mods/b.jar"]);
}

#[test]
fn a_file_in_the_place_is_kept_unless_asked() {
    let mut env = Env::new(vec![known("mods/a.jar", b"mod a")]);
    let place = env.game().join("mods/a.jar");
    fs::create_dir_all(place.parent().unwrap()).unwrap();
    fs::write(&place, b"mine!").unwrap();
    env.put("a.jar", b"mod a");
    let r = env.tick();
    assert_eq!(names(&r.occupied), ["mods/a.jar"]);
    assert_eq!(r.missing.len(), 1);
    assert_eq!(fs::read(&place).unwrap(), b"mine!");
    let r = fill_blocked(&env.game(), &[env.dir()]).unwrap();
    assert_eq!(names(&r.placed), ["mods/a.jar"]);
    assert_eq!(fs::read(&place).unwrap(), b"mod a");
}

#[test]
fn a_file_the_user_put_in_its_place_is_not_missing() {
    let mut env = Env::new(vec![known("mods/a.jar", b"mod a")]);
    fs::create_dir_all(env.game().join("mods")).unwrap();
    fs::write(env.game().join("mods/a.jar"), b"mod a").unwrap();
    let r = env.tick();
    assert_eq!(r.already_there.len(), 1);
    assert!(r.missing.is_empty() && r.placed.is_empty());
    let record = read_record(&env.game()).unwrap().unwrap();
    assert!(record.blocked.is_empty());
}

#[test]
fn one_download_serves_every_place_that_misses_it() {
    let mut env = Env::new(vec![
        known("mods/a.jar", b"mod a"),
        known("mods/sub/a.jar", b"mod a"),
    ]);
    let other = env.add_pack("other", vec![known("mods/a-1.0.jar", b"mod a")]);
    env.put("a.jar", b"mod a");
    assert_eq!(env.tick().placed.len(), 2);
    let r = env.downloads.fill(&other, Filling::ByItself).unwrap();
    assert_eq!(names(&r.placed), ["mods/a-1.0.jar"]);
}

#[test]
fn a_file_that_cannot_be_copied_does_not_stop_the_others() {
    let mut env = Env::new(vec![
        known("mods/a.jar", b"mod a"),
        known("resourcepacks/b.zip", b"pack b"),
    ]);
    // No folder can be made there.
    fs::write(env.game().join("mods"), b"").unwrap();
    env.put("a.jar", b"mod a");
    env.put("b.zip", b"pack b");
    let r = env.tick();
    assert_eq!(names(&r.placed), ["resourcepacks/b.zip"]);
    assert_eq!(r.failed.len(), 1);
    assert_eq!(r.missing.len(), 1);
    let record = read_record(&env.game()).unwrap().unwrap();
    assert_eq!(record.blocked, r.missing);
}

#[test]
fn a_folder_that_cannot_be_read_does_not_hide_the_others() {
    let mut env = Env::new(vec![known("mods/a.jar", b"mod a")]);
    env.put("a.jar", b"mod a");
    let gone = env.dir.path().join("gone");
    let unreadable = env.downloads.look(&[gone.clone(), env.dir()]);
    assert_eq!(unreadable.len(), 1);
    assert_eq!(unreadable[0].0, gone);
    let r = env.downloads.fill(&env.game(), Filling::ByItself).unwrap();
    assert_eq!(r.placed.len(), 1);
    assert!(fill_blocked(&env.game(), &[gone]).is_err());
}

#[test]
fn a_large_folder_is_only_listed() {
    let mut env = Env::new(vec![known("mods/a.jar", b"mod a")]);
    for i in 0..300 {
        env.put(&format!("photo {i}.png"), format!("photo {i}").as_bytes());
    }
    env.tick();
    env.tick();
    let read = env.downloads.files.values().filter(|s| s.sha1.is_some());
    assert_eq!(read.count(), 0, "no other size is ever read");
    let old = SystemTime::now() - Duration::from_secs(3600);
    env.put("a.jar", b"mod a");
    let file = fs::File::options()
        .write(true)
        .open(env.dir().join("a.jar"))
        .unwrap();
    // Some browsers give a download the date it has on the server.
    file.set_modified(old).unwrap();
    drop(file);
    assert_eq!(env.tick().placed.len(), 1);
}

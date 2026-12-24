use std::time::SystemTime;

use tempfile::TempDir;

use super::*;

fn entry(part: Part, root: &Path, path: &str, text: &str) -> Entry {
    let from = root.join(path);
    fs::create_dir_all(from.parent().unwrap()).unwrap();
    fs::write(&from, text).unwrap();
    Entry {
        part,
        to: path.into(),
        is_dir: false,
        size: text.len() as u64,
        modified: None,
        from,
    }
}

fn dirs() -> (TempDir, PathBuf, PathBuf) {
    let dir = TempDir::new().unwrap();
    let (from, to) = (dir.path().join("from"), dir.path().join("to"));
    fs::create_dir(&from).unwrap();
    fs::create_dir(&to).unwrap();
    (dir, from, to)
}

fn folder(path: &str) -> Entry {
    Entry {
        part: Part::Worlds,
        from: PathBuf::new(),
        to: path.into(),
        is_dir: true,
        size: 0,
        modified: None,
    }
}

#[test]
fn copies_with_times_and_checksums() {
    let (_dir, from, to) = dirs();
    let time = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000_000);
    let jar = entry(Part::Mods, &from, "mods/a.jar", "sodium jar");
    File::options()
        .write(true)
        .open(&jar.from)
        .unwrap()
        .set_times(FileTimes::new().set_modified(time))
        .unwrap();
    let nested = entry(Part::Mods, &from, "mods/sub/b.jar", "b");
    let world = entry(Part::Worlds, &from, "saves/w/level.dat", "");
    let all = [
        folder("mods/sub"),
        folder("saves/w/empty"),
        jar,
        nested,
        world,
    ];
    let steps = std::sync::Mutex::new(Vec::new());
    let copied = copy(
        &all.iter().collect::<Vec<_>>(),
        &to,
        &CancelToken::new(),
        &|p| steps.lock().unwrap().push(p),
    )
    .unwrap();
    assert_eq!((copied.files, copied.bytes), (3, 11));
    assert_eq!(fs::read(to.join("mods/a.jar")).unwrap(), b"sodium jar");
    assert!(to.join("saves/w/empty").is_dir());
    let modified = fs::metadata(to.join("mods/a.jar"))
        .unwrap()
        .modified()
        .unwrap();
    assert_eq!(modified, time);
    assert_eq!(copied.hashes.len(), 1);
    let hashes = &copied.hashes[Path::new("mods/a.jar")];
    assert_eq!(hashes.sha1, "b9742036ed8a6811f53b899e19fc630a395b7e4c");
    assert_eq!(hashes.sha512.len(), 128);
    let last = *steps.lock().unwrap().last().unwrap();
    assert_eq!((last.files, last.total_files), (3, 3));
    assert_eq!((last.bytes, last.total_bytes), (11, 11));
}

#[test]
fn a_file_that_is_gone() {
    let (_dir, from, to) = dirs();
    let other = entry(Part::Other, &from, "cache/x", "x");
    let world = entry(Part::Worlds, &from, "saves/w/level.dat", "x");
    let folders = [folder("cache"), folder("saves/w")];
    fs::remove_file(&other.from).unwrap();
    let run = |entries: &[&Entry]| copy(entries, &to, &CancelToken::new(), &|_| {});
    let copied = run(&[&folders[0], &folders[1], &other, &world]).unwrap();
    assert_eq!(copied.files, 1);
    assert_eq!(copied.unreadable.len(), 1);
    // A world without one of its files is a broken one.
    fs::remove_file(&world.from).unwrap();
    assert!(matches!(
        run(&[&folders[1], &world]),
        Err(CopyError::Read { .. })
    ));
}

#[test]
fn a_world_that_is_played_meanwhile() {
    let (_dir, from, to) = dirs();
    let world = entry(Part::Worlds, &from, "saves/w/level.dat", "x");
    let last = entry(Part::Worlds, &from, "saves/w/z", "x");
    let folder = folder("saves/w");
    let entries = [&folder, &world, &last];
    // It changes once, after it was copied.
    let once = std::sync::Once::new();
    let change = |p: Progress| {
        if p.files == 1 {
            once.call_once(|| fs::write(&world.from, "changed").unwrap());
        }
    };
    copy(&entries, &to, &CancelToken::new(), &change).unwrap();
    assert_eq!(fs::read(to.join("saves/w/level.dat")).unwrap(), b"changed");

    // It never comes to rest.
    let looks = std::cell::Cell::new(0);
    let changing = |_: &Path| {
        looks.set(looks.get() + 1);
        Some(State {
            size: looks.get(),
            modified: None,
        })
    };
    let run =
        |entries: &[&Entry]| copy_and_look(entries, &to, &CancelToken::new(), &|_| {}, &changing);
    assert!(matches!(run(&entries), Err(CopyError::Changing { .. })));
    // For other files, what they last were is good enough.
    let cache = entry(Part::Other, &from, "cache.bin", "x");
    assert_eq!(run(&[&cache]).unwrap().files, 1);
}

#[test]
fn stops_when_told_and_when_the_disk_is_full() {
    let (_dir, from, to) = dirs();
    let mut file = entry(Part::Other, &from, "x", "x");
    let cancel = CancelToken::new();
    cancel.cancel();
    let result = copy(&[&file], &to, &cancel, &|_| {});
    assert!(matches!(result, Err(CopyError::Cancelled)));

    file.size = 1 << 60;
    let result = copy(&[&file], &to, &CancelToken::new(), &|_| {});
    let error = result.unwrap_err().to_string();
    assert!(error.contains("not enough space"), "{error}");
}

#[test]
fn staging_goes_away() {
    let dir = TempDir::new().unwrap();
    let instances = dir.path().join("instances");
    let names = || {
        fs::read_dir(&instances)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect::<Vec<_>>()
    };
    let staging = Staging::new(&instances).unwrap();
    fs::write(staging.game_dir().join("x"), "x").unwrap();
    // What is in use stays.
    let second = Staging::new(&instances).unwrap();
    assert_eq!(names().len(), 2);
    drop(second);
    assert_eq!(names().len(), 1);
    drop(staging);
    assert!(names().is_empty());

    // Left by a Ferrite that was ended.
    let left = instances.join(format!("{IMPORT_DIR_PREFIX}1-1"));
    fs::create_dir_all(left.join(GAME_FOLDER)).unwrap();
    remove_left_over(&instances);
    assert_eq!(names().len(), 1, "too new to be sure");
    fs::write(left.join(LOCK_FILE), "").unwrap();
    fs::create_dir(instances.join("mine")).unwrap();
    remove_left_over(&instances);
    assert_eq!(names(), ["mine"]);
}

#[test]
fn sizes() {
    assert_eq!(size(0), "0 KiB");
    assert_eq!(size(1), "1 KiB");
    assert_eq!(size(5 << 20), "5.0 MiB");
    assert_eq!(size(500 << 20), "500 MiB");
    assert_eq!(size(3 << 29), "1.5 GiB");
}

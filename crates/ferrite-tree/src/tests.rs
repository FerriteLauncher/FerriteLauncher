use std::cell::Cell;

use super::*;

fn zip_of(path: &Path, files: &[(&str, &str)]) {
    let mut zip = zip::ZipWriter::new(File::create(path).unwrap());
    for (name, text) in files {
        let options = SimpleFileOptions::default();
        zip.start_file(*name, options).unwrap();
        zip.write_all(text.as_bytes()).unwrap();
    }
    zip.finish().unwrap();
}

fn go_on(_: Progress) -> bool {
    true
}

fn text(path: &Path) -> String {
    fs::read_to_string(path).unwrap()
}

#[test]
fn a_folder_and_a_zip_of_it_are_the_same() {
    let dir = tempfile::tempdir().unwrap();
    let (folder, zip) = (dir.path().join("folder"), dir.path().join("a.zip"));
    fs::create_dir_all(folder.join("in/deep")).unwrap();
    fs::create_dir(folder.join("empty")).unwrap();
    fs::write(folder.join("in/one.txt"), "one").unwrap();
    fs::write(folder.join("in/deep/two.txt"), "two!").unwrap();
    Tree::read(&folder).unwrap().zip_to(&zip, &go_on).unwrap();
    for from in [&folder, &zip] {
        let tree = Tree::read(from).unwrap();
        assert_eq!(tree.is_zip(), from == &zip);
        let mut files: Vec<_> = tree.files().collect();
        files.sort_unstable();
        assert_eq!(files, ["in/deep/two.txt", "in/one.txt"]);
        assert_eq!(tree.bytes(), 7);
        assert!(tree.has_file("in/one.txt") && !tree.has_file("in"));
        assert!(tree.has_folder("in/deep") && !tree.has_folder("in/de"));
        assert_eq!(tree.read_file("in/one.txt", 3).unwrap(), b"one");
        let longer = tree.read_file("in/one.txt", 2);
        assert!(matches!(longer, Err(TreeError::Longer(_))));

        let sub = tree.sub("in").unwrap();
        assert!(sub.has_file("deep/two.txt"));
        let to = dir.path().join(format!("to-{}", tree.is_zip()));
        let seen = Cell::new(Progress::default());
        let note = |p| {
            seen.set(p);
            true
        };
        sub.copy_to(&to, &["deep/two.txt"], &note).unwrap();
        assert_eq!(text(&to.join("one.txt")), "one");
        assert_eq!(text(&to.join("deep/two.txt")), "two!");
        let done = seen.get();
        assert_eq!((done.files, done.bytes), (2, 7));
        assert_eq!((done.total_files, done.total_bytes), (2, 7));

        // Nothing that is there is written over.
        let again = sub.copy_to(&to, &[], &go_on);
        assert!(matches!(again, Err(TreeError::Write { .. })));
    }
    // An empty folder is kept, though not in a zip.
    let to = dir.path().join("whole");
    let tree = Tree::read(&folder).unwrap();
    tree.copy_to(&to, &[], &go_on).unwrap();
    assert!(to.join("empty").is_dir());
}

#[test]
fn only_what_is_wanted_is_copied() {
    let dir = tempfile::tempdir().unwrap();
    let zip = dir.path().join("a.zip");
    zip_of(&zip, &[("a", "1"), ("b", "22")]);
    let tree = Tree::read(&zip).unwrap().only(|name| name != "b");
    assert_eq!(tree.bytes(), 1);
    let to = dir.path().join("to");
    let stopped = tree.copy_to(&to, &[], &|p| p.files == 0 && p.bytes == 0);
    assert!(matches!(stopped, Err(TreeError::Cancelled)));
}

#[test]
fn a_look_at_a_folder_goes_only_so_deep() {
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir_all(dir.path().join("a/b/c")).unwrap();
    fs::write(dir.path().join("a/b/file"), "x").unwrap();
    fs::write(dir.path().join("a/b/c/deep"), "x").unwrap();
    let tree = Tree::look(dir.path(), 2).unwrap();
    assert_eq!(tree.files().collect::<Vec<_>>(), ["a/b/file"]);
    // What is taken from it is whole again.
    assert!(tree.sub("a").unwrap().has_file("b/c/deep"));
}

#[test]
fn a_zip_cannot_write_elsewhere() {
    let dir = tempfile::tempdir().unwrap();
    let zip = dir.path().join("a.zip");
    for name in ["../out", "a/../../out", "/out", "a//b", r"..\out", "./a"] {
        zip_of(&zip, &[("fine", "x"), (name, "x")]);
        let to = dir.path().join("to");
        let tree = Tree::read(&zip).unwrap();
        let copied = tree.copy_to(&to, &[], &go_on);
        assert!(matches!(copied, Err(TreeError::UnsafeName(_))), "{name}");
        assert!(!to.exists(), "{name}: something was written");
        assert!(!dir.path().join("out").exists());
    }
    assert!(is_safe("a/what?.txt", false) && !is_safe("a/what?.txt", true));
    assert!(!is_safe("C:/a", true) && !is_safe("a/nul.txt", true));
    let names = ["con", "COM1.txt", "lpt9", "a.", "a ", "a:b", ""];
    assert!(names.iter().all(|n| !is_windows_name(n)));
    let names = ["console", "com", "com10", "a.b", "日本語", "New World (1)"];
    assert!(names.iter().all(|n| is_windows_name(n)));
}

#[test]
fn links_are_not_followed() {
    let dir = tempfile::tempdir().unwrap();
    let zip = dir.path().join("a.zip");
    let mut writer = zip::ZipWriter::new(File::create(&zip).unwrap());
    let options = SimpleFileOptions::default();
    writer.add_symlink("link", "/etc/passwd", options).unwrap();
    writer.finish().unwrap();
    let to = dir.path().join("to");
    let copied = Tree::read(&zip).unwrap().copy_to(&to, &[], &go_on);
    assert!(matches!(copied, Err(TreeError::Link(_))));
    #[cfg(unix)]
    {
        let folder = dir.path().join("folder");
        fs::create_dir(&folder).unwrap();
        std::os::unix::fs::symlink("/etc", folder.join("etc")).unwrap();
        let tree = Tree::read(&folder).unwrap();
        assert_eq!(tree.files().count(), 0);
        let copied = tree.copy_to(&to, &[], &go_on);
        assert!(matches!(copied, Err(TreeError::Link(_))));
    }
}

#[test]
fn a_file_that_is_longer_than_it_says_ends_the_copy() {
    let dir = tempfile::tempdir().unwrap();
    let zip = dir.path().join("a.zip");
    zip_of(&zip, &[("big", &"x".repeat(5000))]);
    // The size is told twice: before the file and in the list at the end.
    let mut bytes = fs::read(&zip).unwrap();
    let (real, less) = (5000u32.to_le_bytes(), 10u32.to_le_bytes());
    for i in 0..bytes.len() - 4 {
        if bytes[i..i + 4] == real {
            bytes[i..i + 4].copy_from_slice(&less);
        }
    }
    fs::write(&zip, bytes).unwrap();
    let tree = Tree::read(&zip).unwrap();
    assert_eq!(tree.bytes(), 10);
    let to = dir.path().join("to");
    let copied = tree.copy_to(&to, &[], &go_on);
    assert!(copied.is_err());
    assert_eq!(fs::metadata(to.join("big")).unwrap().len(), 0);
}

#[test]
fn what_is_no_zip_is_an_error() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("a.zip");
    fs::write(&file, "text").unwrap();
    assert!(matches!(Tree::read(&file), Err(TreeError::Zip { .. })));
    let gone = Tree::read(&dir.path().join("b.zip"));
    assert!(matches!(gone, Err(TreeError::Read { .. })));
}

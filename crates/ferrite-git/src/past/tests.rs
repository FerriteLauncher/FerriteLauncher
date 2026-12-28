use super::*;
use crate::tests::{Fixture, fixture};

fn write(repo: &Repo, path: &str, text: &str) {
    let path = repo.work_tree().join(path);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

fn read(repo: &Repo, path: &str) -> Option<String> {
    fs::read_to_string(repo.work_tree().join(path)).ok()
}

fn remove(repo: &Repo, path: &str) {
    let path = repo.work_tree().join(path);
    match path.is_dir() {
        true => fs::remove_dir_all(path).unwrap(),
        false => fs::remove_file(path).unwrap(),
    }
}

fn commit(repo: &Repo, message: &str) -> String {
    repo.commit_all(message).unwrap().expect("a commit").hash
}

/// `+a` comes, `-a` goes, `~a` changes.
fn short(changes: &[Change]) -> Vec<String> {
    let sign = |c: &Change| match (&c.old, &c.new) {
        (None, _) => '+',
        (_, None) => '-',
        _ => '~',
    };
    changes
        .iter()
        .map(|c| format!("{}{}", sign(c), c.path.text()))
        .collect()
}

/// A repository with a first commit of `files`.
fn started(files: &[(&str, &str)]) -> Option<(Fixture, String)> {
    let f = fixture()?;
    f.repo.init().unwrap();
    for (path, text) in files {
        write(&f.repo, path, text);
    }
    let first = commit(&f.repo, "first");
    Some((f, first))
}

#[test]
fn the_log_tells_what_each_commit_changed() {
    let Some(f) = fixture() else { return };
    f.repo.init().unwrap();
    assert_eq!(f.repo.log("HEAD", 0, 10).unwrap(), []);
    // The person's settings change nothing about it.
    fs::write(
        f.root.join("empty-gitconfig"),
        "[log]\n\tshowRoot = false\n\tshowSignature = true\n[diff]\n\trenames = copies\n[color]\n\tui = always\n",
    )
    .unwrap();
    write(&f.repo, "mods/a.jar", "one\ntwo\nthree\n");
    write(&f.repo, "saves/ワールド 1/level.dat", "1");
    commit(&f.repo, "first\n\nwith more text");
    remove(&f.repo, "mods/a.jar");
    write(&f.repo, "mods/b.jar", "one\ntwo\nthree\n");
    write(&f.repo, "saves/ワールド 1/level.dat", "2");
    let second = commit(&f.repo, "second: :100644 \"quoted\"");
    let empty = f
        .repo
        .command()
        .args(["-c", "user.name=a", "-c", "user.email=b", "commit", "-q"])
        .args(["--allow-empty", "--allow-empty-message", "-m", ""])
        .status();
    assert!(empty.unwrap().success());

    let log = f.repo.log("HEAD", 0, 10).unwrap();
    let subjects: Vec<&str> = log.iter().map(|e| e.commit.subject.as_str()).collect();
    assert_eq!(subjects, ["", "second: :100644 \"quoted\"", "first"]);
    assert_eq!(short(&log[0].changes), [""; 0]);
    assert_eq!(
        short(&log[1].changes),
        ["-mods/a.jar", "+mods/b.jar", "~saves/ワールド 1/level.dat"]
    );
    assert_eq!(
        short(&log[2].changes),
        ["+.gitignore", "+mods/a.jar", "+saves/ワールド 1/level.dat"]
    );
    assert_eq!(log[1].commit.hash, second);
    assert!(log[1].commit.time > 1_700_000_000);
    assert_eq!(log[1].commit.date.len(), "2026-12-24 20:15".len());
    assert_eq!(f.repo.find_commit(&second).unwrap().unwrap(), log[1].commit);

    assert_eq!(f.repo.log("HEAD", 0, usize::MAX).unwrap(), log);
    let part = f.repo.log("HEAD", 1, 1).unwrap();
    assert_eq!(part, &log[1..2]);
    assert_eq!(f.repo.log(&second, 0, 1).unwrap(), part);
    assert_eq!(f.repo.log("HEAD", 3, 10).unwrap(), []);
}

#[test]
fn a_commit_is_found_by_the_start_of_its_hash() {
    let Some((f, first)) = started(&[("a", "1")]) else {
        return;
    };
    write(&f.repo, "a", "2");
    commit(&f.repo, "second");
    let find = |text: &str| f.repo.find_commit(text).unwrap().map(|c| c.subject);
    assert_eq!(find(&first[..8]).as_deref(), Some("first"));
    assert_eq!(find("HEAD").as_deref(), Some("second"));
    assert_eq!(find("HEAD~1").as_deref(), Some("first"));
    for none in ["", "nothing", "--all", "HEAD~9", "HEAD:a"] {
        assert_eq!(find(none), None, "{none:?}");
    }
}

#[test]
fn files_of_a_commit_can_be_read() {
    let Some((f, first)) = started(&[("mods/a.jar", "1"), ("mods/sub/b.jar", "2"), ("x", "3")])
    else {
        return;
    };
    remove(&f.repo, "mods");
    commit(&f.repo, "without");
    let at = |path| f.repo.file_at(&first, path).unwrap();
    assert_eq!(at("x").as_deref(), Some(&b"3"[..]));
    assert_eq!(at("mods/a.jar").as_deref(), Some(&b"1"[..]));
    assert_eq!(at("mods"), None);
    assert_eq!(at("y"), None);
}

#[test]
fn the_way_back_counts_what_is_not_committed() {
    let Some((f, first)) = started(&[("a", "1"), ("b", "1"), ("c", "1"), ("d", "1")]) else {
        return;
    };
    write(&f.repo, "a", "2");
    remove(&f.repo, "b");
    write(&f.repo, "e", "1");
    commit(&f.repo, "second");
    // Not committed: a file that changes, one that comes, one that goes.
    write(&f.repo, "c", "2");
    write(&f.repo, "f", "1");
    write(&f.repo, "logs/latest.log", "left out");
    remove(&f.repo, "d");
    let index = fs::read(f.repo.git_dir().join("index")).unwrap();

    let way = f.repo.way_back(&first).unwrap();
    assert_eq!(short(&way.changes), ["~a", "+b", "~c", "+d", "-e", "-f"]);
    assert_eq!(way.blocked, []);
    assert_eq!(f.repo.changes().unwrap().len(), 3, "nothing was recorded");
    assert!(!index.is_empty());

    // The same once it is committed.
    commit(&f.repo, "third");
    let recorded = f.repo.changes_to(&first).unwrap();
    assert_eq!(short(&recorded.changes), short(&way.changes));
}

#[test]
fn files_come_back_as_they_were_and_can_go_forward_again() {
    let Some((f, first)) = started(&[
        ("options.txt", "fov:70"),
        ("mods/a-1.jar", "a1"),
        ("config/deep/er/a.toml", "x"),
        ("saves/w/level.dat", "1"),
    ]) else {
        return;
    };
    write(&f.repo, "options.txt", "fov:90");
    remove(&f.repo, "mods/a-1.jar");
    remove(&f.repo, "config");
    write(&f.repo, "mods/a-2.jar", "a2");
    write(&f.repo, "saves/w/level.dat", "2");
    write(&f.repo, "logs/latest.log", "log");
    let second = commit(&f.repo, "second");

    // Only what was asked for.
    let mut way = f.repo.changes_to(&first).unwrap();
    way.changes.retain(|c| !c.path.text().starts_with("saves/"));
    f.repo.put_back(&way.changes).unwrap();
    assert_eq!(read(&f.repo, "options.txt").as_deref(), Some("fov:70"));
    assert_eq!(read(&f.repo, "mods/a-1.jar").as_deref(), Some("a1"));
    assert_eq!(read(&f.repo, "mods/a-2.jar"), None);
    assert_eq!(read(&f.repo, "config/deep/er/a.toml").as_deref(), Some("x"));
    assert_eq!(read(&f.repo, "saves/w/level.dat").as_deref(), Some("2"));
    assert_eq!(read(&f.repo, "logs/latest.log").as_deref(), Some("log"));
    assert!(!f.repo.git_dir().join("ferrite-index").exists());

    // It becomes a new commit; the earlier ones stay.
    commit(&f.repo, "back");
    assert_eq!(f.repo.commit_count().unwrap(), 3);
    let way = f.repo.changes_to(&second).unwrap();
    f.repo.put_back(&way.changes).unwrap();
    commit(&f.repo, "forward");
    assert_eq!(short(&f.repo.changes_to(&second).unwrap().changes), [""; 0]);
    assert_eq!(read(&f.repo, "mods/a-2.jar").as_deref(), Some("a2"));
    assert_eq!(read(&f.repo, "config/deep/er/a.toml"), None);
}

#[test]
fn a_file_the_history_leaves_out_is_never_replaced() {
    let Some((f, first)) = started(&[
        ("secret.toml", "then"),
        ("dir/a", "then"),
        ("dir/b", "then"),
        ("plain", "then"),
        ("x/y", "then"),
    ]) else {
        return;
    };
    for path in ["secret.toml", "dir", "plain", "x"] {
        remove(&f.repo, path);
    }
    write(&f.repo, ".gitignore", "secret.toml\n/dir/a\n/x\n*.log\n");
    commit(&f.repo, "left out");
    write(&f.repo, "secret.toml", "now");
    write(&f.repo, "dir/a", "now");
    // Something else in the place of a file, and of a directory.
    write(&f.repo, "plain/some.log", "now");
    write(&f.repo, "x", "now");

    for way in [f.repo.way_back(&first), f.repo.changes_to(&first)] {
        let way = way.unwrap();
        assert_eq!(short(&way.changes), ["~.gitignore", "+dir/b"]);
        let blocked: Vec<_> = way.blocked.iter().map(|p| p.text()).collect();
        assert_eq!(blocked, ["dir/a", "plain", "secret.toml", "x/y"]);
        f.repo.put_back(&way.changes[1..]).unwrap();
        remove(&f.repo, "dir/b");
        f.repo.commit_all("again").unwrap();
    }
    let names = |dir| -> Vec<String> {
        let files = f.repo.left_out(dir).unwrap();
        files.iter().map(|p| p.text().into_owned()).collect()
    };
    assert_eq!(names("dir"), ["dir/a"]);
    assert_eq!(names("d*"), [""; 0], "it is a name");
    for path in ["secret.toml", "dir/a", "plain/some.log", "x"] {
        assert_eq!(read(&f.repo, path).as_deref(), Some("now"), "{path}");
    }
}

#[test]
fn a_directory_becomes_a_file_again_and_the_other_way_round() {
    let Some((f, first)) = started(&[("a", "file"), ("b/c", "in b")]) else {
        return;
    };
    remove(&f.repo, "a");
    remove(&f.repo, "b");
    write(&f.repo, "a/x", "in a");
    write(&f.repo, "b", "file");
    assert_eq!(f.repo.way_back(&first).unwrap().blocked, []);
    commit(&f.repo, "second");
    let way = f.repo.changes_to(&first).unwrap();
    assert_eq!(way.blocked, []);
    f.repo.put_back(&way.changes).unwrap();
    assert_eq!(read(&f.repo, "a").as_deref(), Some("file"));
    assert_eq!(read(&f.repo, "b/c").as_deref(), Some("in b"));
}

#[test]
fn another_repository_in_the_folder_is_left_alone() {
    let Some((f, first)) = started(&[("a", "1")]) else {
        return;
    };
    let inner = f.repo.work_tree().join("packs/mine");
    fs::create_dir_all(&inner).unwrap();
    let git = |args: &[&str]| {
        let st = ferrite_process::command::command("git")
            .args(["-c", "user.name=a", "-c", "user.email=b"])
            .args(args)
            .current_dir(&inner)
            .status();
        assert!(st.unwrap().success());
    };
    git(&["init", "--quiet"]);
    fs::write(inner.join("pack.png"), "mine").unwrap();
    git(&["add", "."]);
    git(&["commit", "--quiet", "-m", "mine"]);
    write(&f.repo, "a", "2");
    assert_eq!(short(&f.repo.way_back(&first).unwrap().changes), ["~a"]);
    // As a Ferrite before December 28, 2026 did it: the repository is in the
    // commit as a link.
    f.repo.run(["add", "--all"]).unwrap();
    let as_someone = ["-c", "user.name=a", "-c", "user.email=b"];
    let mut cmd = f.repo.git_command(as_someone);
    cmd.args(["commit", "--quiet", "-m", "second"]);
    run(cmd, &f.repo.git.program, "commit").unwrap();
    let second = f.repo.head().unwrap().unwrap().hash;
    let way = f.repo.changes_to(&first).unwrap();
    assert_eq!(
        (short(&way.changes), way.blocked),
        (vec!["~a".into()], vec![])
    );
    f.repo.put_back(&way.changes).unwrap();
    assert_eq!(
        read(&f.repo, "packs/mine/pack.png").as_deref(),
        Some("mine")
    );

    fs::remove_dir_all(&inner).unwrap();
    commit(&f.repo, "third");
    let way = f.repo.changes_to(&second).unwrap();
    assert_eq!(short(&way.changes), ["~a"]);
    assert_eq!(way.blocked, [RepoPath::new("packs/mine")]);
}

#[test]
fn a_file_changed_meanwhile_stops_it_before_anything_changes() {
    let Some((f, first)) = started(&[("a", "1"), ("b", "1")]) else {
        return;
    };
    write(&f.repo, "a", "2");
    write(&f.repo, "b", "2");
    commit(&f.repo, "second");
    let way = f.repo.changes_to(&first).unwrap();
    write(&f.repo, "b", "three");
    assert!(f.repo.put_back(&way.changes).is_err());
    assert_eq!(read(&f.repo, "a").as_deref(), Some("2"));
    assert_eq!(read(&f.repo, "b").as_deref(), Some("three"));
}

#[test]
fn when_it_fails_half_way_the_files_are_as_before() {
    let Some((f, first)) = started(&[
        ("a", "1"),
        ("b.bad", "1"),
        ("c", "1"),
        ("gone", "1"),
        (".gitattributes", "*.bad filter=broken\n"),
    ]) else {
        return;
    };
    for path in ["a", "b.bad", "c"] {
        write(&f.repo, path, "2");
    }
    remove(&f.repo, "gone");
    write(&f.repo, "new", "2");
    commit(&f.repo, "second");
    // Git cannot write this file, after it wrote others.
    let config = |key: &str, value: &str| {
        let st = f.repo.command().args(["config", key, value]).status();
        assert!(st.unwrap().success());
    };
    config("filter.broken.required", "true");
    config("filter.broken.smudge", "false");
    let way = f.repo.changes_to(&first).unwrap();
    assert!(f.repo.put_back(&way.changes).is_err());
    config("filter.broken.required", "false");
    config("filter.broken.smudge", "cat");
    for path in ["a", "c", "new"] {
        assert_eq!(read(&f.repo, path).as_deref(), Some("2"), "{path}");
    }
    assert_eq!(read(&f.repo, "gone"), None);
    // Nothing is lost: what git could not write is in the last commit.
    f.repo.put_back(&way.changes).ok();
    let st = f
        .repo
        .command()
        .args(["checkout-index", "-a", "-f"])
        .status();
    assert!(st.unwrap().success());
}

#[cfg(unix)]
#[test]
fn links_are_put_back_as_links_and_never_followed() {
    let Some((f, first)) = started(&[("mods/a.jar", "1")]) else {
        return;
    };
    let elsewhere = f.root.join("elsewhere");
    fs::create_dir(&elsewhere).unwrap();
    fs::write(elsewhere.join("a.jar"), "not ours").unwrap();
    remove(&f.repo, "mods");
    std::os::unix::fs::symlink(&elsewhere, f.repo.work_tree().join("mods")).unwrap();
    let second = commit(&f.repo, "a link");

    let way = f.repo.changes_to(&first).unwrap();
    assert_eq!(
        (short(&way.changes), way.blocked.len()),
        (vec!["-mods".into(), "+mods/a.jar".into()], 0)
    );
    f.repo.put_back(&way.changes).unwrap();
    commit(&f.repo, "back");
    assert_eq!(read(&f.repo, "mods/a.jar").as_deref(), Some("1"));
    assert_eq!(
        fs::read_to_string(elsewhere.join("a.jar")).unwrap(),
        "not ours"
    );

    let way = f.repo.changes_to(&second).unwrap();
    f.repo.put_back(&way.changes).unwrap();
    let link = fs::symlink_metadata(f.repo.work_tree().join("mods")).unwrap();
    assert!(link.is_symlink());
}

// The file system of macOS takes no such name.
#[cfg(target_os = "linux")]
#[test]
fn a_name_that_is_not_unicode_comes_back() {
    use std::os::unix::ffi::OsStrExt as _;
    let Some((f, _)) = started(&[("a", "1")]) else {
        return;
    };
    let odd = f
        .repo
        .work_tree()
        .join(std::ffi::OsStr::from_bytes(b"odd\xff\n\tname"));
    fs::write(&odd, "1").unwrap();
    let with = commit(&f.repo, "with");
    fs::remove_file(&odd).unwrap();
    commit(&f.repo, "without");
    let way = f.repo.changes_to(&with).unwrap();
    f.repo.put_back(&way.changes).unwrap();
    assert_eq!(fs::read_to_string(&odd).unwrap(), "1");
}

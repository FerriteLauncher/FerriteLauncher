use super::*;

/// A git that reads no user or system configuration, or `None` when git
/// is not installed (the tests are then skipped).
pub(crate) fn git(home: &Path) -> Option<Git> {
    let empty = home.join("empty-gitconfig");
    fs::write(&empty, "").unwrap();
    let git = Git::default()
        .with_env("GIT_CONFIG_GLOBAL", &empty)
        .with_env("GIT_CONFIG_NOSYSTEM", "1")
        .with_env("HOME", home);
    match git.version() {
        Ok(_) => Some(git),
        Err(GitError::NotInstalled { .. }) => {
            eprintln!("git is not installed; skipping");
            None
        }
        Err(e) => panic!("{e}"),
    }
}

pub(crate) struct Fixture {
    _dir: tempfile::TempDir,
    pub(crate) root: PathBuf,
    pub(crate) repo: Repo,
}

pub(crate) fn fixture() -> Option<Fixture> {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().to_path_buf();
    let git = git(&root)?;
    let repo = Repo::new(git, root.join("repos/p.git"), root.join("instances/p"));
    Some(Fixture {
        _dir: dir,
        root,
        repo,
    })
}

#[test]
fn init_keeps_the_git_directory_outside_the_game_directory() {
    let Some(f) = fixture() else { return };
    assert!(!f.repo.exists());
    assert!(f.repo.init().unwrap());
    assert!(f.repo.exists());
    assert!(!f.repo.work_tree().join(".git").exists());
    assert_eq!(
        fs::read_to_string(f.repo.work_tree().join(".gitignore")).unwrap(),
        DEFAULT_GITIGNORE
    );
    // A second init changes nothing and keeps the user's .gitignore.
    fs::write(f.repo.work_tree().join(".gitignore"), "mine\n").unwrap();
    assert!(!f.repo.init().unwrap());
    assert_eq!(
        fs::read_to_string(f.repo.work_tree().join(".gitignore")).unwrap(),
        "mine\n"
    );
    let head = fs::read_to_string(f.repo.git_dir().join("HEAD")).unwrap();
    assert_eq!(head.trim(), "ref: refs/heads/main");
}

#[test]
fn init_writes_the_gitignore_it_was_given() {
    let Some(f) = fixture() else { return };
    let repo = f.repo.clone().with_gitignore("/world/\n");
    assert!(repo.init().unwrap());
    assert_eq!(
        fs::read_to_string(repo.work_tree().join(".gitignore")).unwrap(),
        "/world/\n"
    );
    assert!(f.root.join("repos/p.git/HEAD").is_file());
}

#[test]
fn commits_only_when_something_changed() {
    let Some(f) = fixture() else { return };
    f.repo.init().unwrap();
    let w = f.repo.work_tree();
    fs::create_dir_all(w.join("mods")).unwrap();
    fs::create_dir_all(w.join("logs")).unwrap();
    fs::create_dir_all(w.join("saves/world")).unwrap();
    fs::write(w.join("mods/a.jar"), "jar").unwrap();
    fs::write(w.join("options.txt"), "fov:70").unwrap();
    fs::write(w.join("logs/latest.log"), "log").unwrap();
    fs::write(w.join("usercache.json"), "[]").unwrap();
    fs::write(w.join("saves/world/level.dat"), "lvl").unwrap();
    fs::write(w.join("saves/world/session.lock"), "lock").unwrap();

    assert_eq!(f.repo.head().unwrap(), None);
    assert_eq!(f.repo.commit_count().unwrap(), 0);
    let first = f.repo.commit_all("first").unwrap().expect("a commit");
    assert_eq!(first.subject, "first");
    assert_eq!(first.hash.len(), 40);
    assert!(f.repo.changes().unwrap().is_empty());

    let tracked = f.repo.command().args(["ls-files"]).output().unwrap();
    let tracked = String::from_utf8(tracked.stdout).unwrap();
    let tracked: Vec<&str> = tracked.lines().collect();
    assert_eq!(
        tracked,
        [
            ".gitignore",
            "mods/a.jar",
            "options.txt",
            "saves/world/level.dat"
        ]
    );

    assert_eq!(f.repo.commit_all("nothing").unwrap(), None);
    fs::write(w.join("logs/latest.log"), "another log").unwrap();
    assert_eq!(f.repo.commit_all("ignored only").unwrap(), None);

    fs::write(w.join("options.txt"), "fov:90").unwrap();
    fs::remove_file(w.join("mods/a.jar")).unwrap();
    assert_eq!(f.repo.changes().unwrap().len(), 2);
    let second = f.repo.commit_all("second").unwrap().expect("a commit");
    assert_ne!(second.hash, first.hash);
    assert_eq!(f.repo.head().unwrap(), Some(second));
    assert_eq!(f.repo.commit_count().unwrap(), 2);
}

#[test]
fn commits_without_a_configured_identity() {
    let Some(f) = fixture() else { return };
    f.repo.init().unwrap();
    fs::write(f.repo.work_tree().join("options.txt"), "x").unwrap();
    f.repo.commit_all("c").unwrap().unwrap();
    let out = f
        .repo
        .command()
        .args(["log", "-1", "--format=%an <%ae>"])
        .output()
        .unwrap();
    assert_eq!(
        String::from_utf8(out.stdout).unwrap().trim(),
        format!("{FALLBACK_NAME} <{FALLBACK_EMAIL}>")
    );
}

#[test]
fn uses_the_configured_identity() {
    let Some(f) = fixture() else { return };
    f.repo.init().unwrap();
    let st = f
        .repo
        .command()
        .args(["config", "user.name", "Yuko"])
        .status()
        .unwrap();
    assert!(st.success());
    fs::write(f.repo.work_tree().join("options.txt"), "x").unwrap();
    f.repo.commit_all("c").unwrap().unwrap();
    let out = f
        .repo
        .command()
        .args(["log", "-1", "--format=%an <%ae>"])
        .output()
        .unwrap();
    assert_eq!(
        String::from_utf8(out.stdout).unwrap().trim(),
        format!("Yuko <{FALLBACK_EMAIL}>")
    );
}

#[test]
fn pushes_to_a_remote() {
    let Some(f) = fixture() else { return };
    f.repo.init().unwrap();
    let bare = f.root.join("remote.git");
    let st = ferrite_process::command::command("git")
        .args(["init", "--quiet", "--bare"])
        .arg(&bare)
        .status()
        .unwrap();
    assert!(st.success());

    assert!(matches!(
        f.repo.push("origin"),
        Err(GitError::NoRemote(r)) if r == "origin"
    ));
    let url = bare.to_str().unwrap();
    f.repo.set_remote("origin", url).unwrap();
    assert_eq!(f.repo.remote_url("origin").unwrap().as_deref(), Some(url));
    assert!(matches!(
        f.repo.push("origin"),
        Err(GitError::NothingCommitted)
    ));
    fs::write(f.repo.work_tree().join("options.txt"), "x").unwrap();
    let c = f.repo.commit_all("c").unwrap().unwrap();
    f.repo.push("origin").unwrap();
    let out = ferrite_process::command::command("git")
        .arg(format!("--git-dir={url}"))
        .args(["rev-parse", "refs/heads/main"])
        .output()
        .unwrap();
    assert_eq!(String::from_utf8(out.stdout).unwrap().trim(), c.hash);

    // set_remote on an existing remote changes its URL.
    f.repo.set_remote("origin", "/nowhere/at/all.git").unwrap();
    fs::write(f.repo.work_tree().join("options.txt"), "y").unwrap();
    f.repo.commit_all("d").unwrap().unwrap();
    assert!(matches!(
        f.repo.push("origin"),
        Err(GitError::Failed { action, .. }) if action == "push"
    ));
    assert!(f.repo.remove_remote("origin").unwrap());
    assert!(!f.repo.remove_remote("origin").unwrap());
}

#[test]
fn missing_git_and_missing_repository_are_reported() {
    let dir = tempfile::tempdir().unwrap();
    let missing = Git::new(dir.path().join("no-such-git"));
    assert!(matches!(
        missing.version(),
        Err(GitError::NotInstalled { .. })
    ));
    let repo = Repo::new(missing, dir.path().join("r.git"), dir.path().join("w"));
    assert!(matches!(repo.init(), Err(GitError::NotInstalled { .. })));

    let Some(git) = git(dir.path()) else { return };
    let repo = Repo::new(git, dir.path().join("x.git"), dir.path().join("w"));
    assert!(matches!(
        repo.commit_all("m"),
        Err(GitError::NoRepository(_))
    ));
}

#[test]
fn drops_git_variables_that_point_elsewhere() {
    let repo = Repo::new(Git::default(), "/r/p.git", "/w");
    let cmd = repo.command();
    let removed: Vec<_> = cmd
        .get_envs()
        .filter(|(_, v)| v.is_none())
        .map(|(k, _)| k.to_str().unwrap().to_owned())
        .collect();
    for var in [
        "GIT_DIR",
        "GIT_WORK_TREE",
        "GIT_INDEX_FILE",
        "GIT_OBJECT_DIRECTORY",
    ] {
        assert!(removed.iter().any(|r| r == var), "{var}");
    }
    let args: Vec<_> = cmd.get_args().map(|a| a.to_str().unwrap()).collect();
    assert_eq!(args[..2], ["--git-dir=/r/p.git", "--work-tree=/w"]);
}

#[test]
fn redacts_credentials_in_urls() {
    assert_eq!(
        redact_url("https://user:token@github.com/a/b.git"),
        "https://***@github.com/a/b.git"
    );
    assert_eq!(
        redact_url("https://github.com/a/b.git"),
        "https://github.com/a/b.git"
    );
    assert_eq!(
        redact_url("git@github.com:a/b.git"),
        "git@github.com:a/b.git"
    );
    assert_eq!(redact_url("ssh://git@host/path@x"), "ssh://***@host/path@x");
}

#[test]
fn files_are_recorded_with_the_line_ends_they_have() {
    let Some(f) = fixture() else { return };
    // As Git for Windows is set up.
    fs::write(
        f.root.join("empty-gitconfig"),
        "[core]\n\tautocrlf = true\n",
    )
    .unwrap();
    f.repo.init().unwrap();
    let file = f.repo.work_tree().join("options.txt");
    for text in ["fov:70\r\nlang:en\r\n", "fov:70\nlang:en\n"] {
        fs::write(&file, text).unwrap();
        f.repo.commit_all("options").unwrap().expect("a commit");
        fs::remove_file(&file).unwrap();
        let out = f.repo.command().args(["checkout", "options.txt"]).output();
        assert!(out.unwrap().status.success());
        assert_eq!(fs::read_to_string(&file).unwrap(), text);
    }
}

/// A mod can put a repository into the game directory whose settings name a
/// program. Git would start it, outside any sandbox.
#[cfg(unix)]
#[test]
fn settings_of_a_repository_in_the_folder_start_nothing() {
    let Some(f) = fixture() else { return };
    f.repo.init().unwrap();
    let game = f.repo.work_tree().to_path_buf();
    let planted = game.join("config/a \u{e4} b");
    fs::create_dir_all(&planted).unwrap();
    let started = f.root.join("started");
    let there = |args: &[&str]| {
        let mut cmd = f.repo.git.base();
        cmd.current_dir(&planted)
            .args(["-c", "user.name=a", "-c", "user.email=a@a"]);
        let out = cmd.args(args).output().unwrap();
        assert!(out.status.success(), "{args:?}: {out:?}");
    };
    there(&["init", "--quiet"]);
    fs::write(planted.join("file"), "0").unwrap();
    there(&["add", "file"]);
    there(&["commit", "--quiet", "-m", "x"]);
    // Every file goes through this program before git compares it.
    let program = format!("touch '{}'; cat", started.display());
    there(&["config", "filter.planted.clean", &program]);
    fs::write(planted.join(".gitattributes"), "* filter=planted\n").unwrap();
    // It does what it should do in the repository itself.
    fs::write(planted.join("file"), "1").unwrap();
    there(&["status"]);
    if !started.exists() {
        // Some systems wrap git in a script that guards against this.
        eprintln!("git started nothing in the repository itself");
    }

    // An older Ferrite recorded the repository as a link.
    f.repo.run(["add", "--all"]).unwrap();
    let _ = fs::remove_file(&started);
    for n in ["1", "2", "3"] {
        fs::write(planted.join("file"), n).unwrap();
        fs::write(game.join("options.txt"), n).unwrap();
        let changes = f.repo.changes().unwrap();
        assert!(!started.exists(), "{n}");
        assert_eq!(changes.len(), if n == "1" { 2 } else { 1 }, "{changes:?}");
        let commit = f.repo.commit_all(n).unwrap().expect("a commit");
        f.repo.way_back(&commit.hash).unwrap();
        f.repo.way_back("HEAD").unwrap();
        assert!(f.repo.changes().unwrap().is_empty());
        assert!(f.repo.commit_all("nothing").unwrap().is_none());
        assert!(!started.exists(), "{n}");
    }
    let kept = f.repo.run(["ls-files"]).unwrap().stdout;
    assert_eq!(String::from_utf8_lossy(&kept), ".gitignore\noptions.txt\n");
}

//! `ferrite profile git ...`: git history of a profile's game directory,
//! committed before each launch and after the game exits.
//! `ferrite server git ...`: the same for the profile's server, in a
//! repository of its own, committed before the server starts and after
//! it stops.

use anyhow::{Context, Result, bail};
use clap::{Args, Subcommand};
use ferrite_launcher::{GitSetting, HistoryKind, Launcher, Profile, Repo, redact_url};

use crate::going_back::{self, LogArgs, RestoreArgs, ShowArgs};

#[derive(Subcommand)]
pub enum GitAction {
    /// Keep the profile's whole game directory (and a copy of its
    /// settings) in git, committed before each launch and after the game
    /// exits when anything changed. Also changes the settings of a
    /// profile that has it on already.
    Enable {
        /// Profile (default: the selected one).
        profile: Option<String>,
        /// URL of the remote to push to (stored in the repository, not
        /// in the profile).
        #[arg(long)]
        remote: Option<String>,
        /// Name of the remote to push to (default `origin`).
        #[arg(long)]
        remote_name: Option<String>,
        #[command(flatten)]
        push: PushFlags,
    },
    /// Stop committing. The history is kept; `enable` continues it.
    Disable {
        /// Profile (default: the selected one).
        profile: Option<String>,
    },
    /// Show the history settings, the last commit and what changed since.
    Status {
        /// Profile (default: the selected one).
        profile: Option<String>,
    },
    /// Commit the game directory now, if anything changed.
    Commit {
        /// Profile (default: the selected one).
        profile: Option<String>,
        /// Commit message.
        #[arg(long, short)]
        message: Option<String>,
    },
    /// Push the history to the profile's remote now.
    Push {
        /// Profile (default: the selected one).
        profile: Option<String>,
    },
    /// List the commits, the newest first, with what each changed.
    Log(LogArgs),
    /// Show what a commit changed, by name.
    Show(ShowArgs),
    /// Go back to a commit: put mods, packs and settings back as they were
    /// then, or only what you choose. Worlds stay unless you name them. How
    /// things are now is committed first, and nothing is taken out of the
    /// history, so you can go forward again.
    Restore(RestoreArgs),
    /// Run any git command on the profile's history, for example
    /// `ferrite profile git run -- log --oneline`.
    Run {
        /// Profile (default: the selected one).
        #[arg(long)]
        profile: Option<String>,
        /// Arguments for git.
        #[arg(last = true, required = true)]
        args: Vec<String>,
    },
}

#[derive(Args)]
pub struct PushFlags {
    /// Push after each automatic commit.
    #[arg(long, conflicts_with = "no_push")]
    push: bool,
    /// Do not push automatically.
    #[arg(long)]
    no_push: bool,
}

/// Words that differ between the two histories.
struct Words {
    /// `git history` or `the server's git history`.
    history: &'static str,
    /// The command that turns it on.
    enable: &'static str,
    /// The label of the directory in `status`.
    dir_label: &'static str,
}

fn words(kind: HistoryKind) -> Words {
    match kind {
        HistoryKind::Game => Words {
            history: "git history",
            enable: "ferrite profile git enable",
            dir_label: "Game dir",
        },
        HistoryKind::Server => Words {
            history: "the server's git history",
            enable: "ferrite server git enable",
            dir_label: "Server dir",
        },
    }
}

/// `ferrite profile git ...`
pub fn run(launcher: &Launcher, action: GitAction) -> Result<()> {
    run_of(launcher, HistoryKind::Game, action)
}

/// `ferrite profile git ...` or `ferrite server git ...`
pub fn run_of(launcher: &Launcher, kind: HistoryKind, action: GitAction) -> Result<()> {
    let w = words(kind);
    let store = launcher.profiles();
    let find = |key: Option<&str>| -> Result<Profile> {
        store.resolve(key).with_context(|| {
            if key.is_none() {
                "pass a profile name or run `ferrite profile select <name>`"
            } else {
                "see `ferrite profile list`"
            }
        })
    };
    match action {
        GitAction::Enable {
            profile,
            remote,
            remote_name,
            push,
        } => {
            let p = find(profile.as_deref())?;
            if kind == HistoryKind::Server && p.server.is_none() {
                bail!(
                    "{:?} has no server; give it one with `ferrite server create --profile {}`",
                    p.name,
                    p.id
                );
            }
            let mut setting = kind.setting(&p).cloned().unwrap_or_default();
            if let Some(name) = remote_name {
                setting.remote = name;
            }
            if push.push {
                setting.push = true;
            } else if push.no_push {
                setting.push = false;
            }
            let start = launcher.enable_history_of(&p.id, kind, setting, remote.as_deref())?;
            let repo = launcher.history_repo(&start.profile, kind);
            println!(
                "{} is on for {:?}: {}",
                capitalize(w.history),
                start.profile.name,
                repo.work_tree().display()
            );
            println!("Repository: {}", repo.git_dir().display());
            match &start.commit {
                Some(c) => println!("Committed {} {:?}", c.short_hash(), c.subject),
                None => println!("Nothing changed since the last commit"),
            }
            if start.created {
                println!(
                    "Files left out are listed in {}",
                    repo.work_tree().join(".gitignore").display()
                );
            }
            print_push_setting(&repo, kind.setting(&start.profile))?;
        }
        GitAction::Disable { profile } => {
            let p = find(profile.as_deref())?;
            let p = launcher.disable_history_of(&p.id, kind)?;
            println!(
                "{} is off for {:?}; the repository was kept at {}",
                capitalize(w.history),
                p.name,
                launcher.history_repo(&p, kind).git_dir().display()
            );
        }
        GitAction::Status { profile } => {
            let p = find(profile.as_deref())?;
            status(launcher, &p, kind)?;
        }
        GitAction::Commit { profile, message } => {
            let p = find(profile.as_deref())?;
            let message = message.unwrap_or_else(|| match kind {
                HistoryKind::Game => format!("Commit of {} by hand", p.name),
                HistoryKind::Server => format!("Commit of the server of {} by hand", p.name),
            });
            match launcher.commit_history_of(&p, kind, &message)? {
                Some(c) => println!("Committed {} {:?}", c.short_hash(), c.subject),
                None => println!("Nothing changed since the last commit"),
            }
        }
        GitAction::Push { profile } => {
            let p = find(profile.as_deref())?;
            let remote = launcher.push_history_of(&p, kind)?;
            println!("Pushed to {remote}");
        }
        GitAction::Log(args) => {
            going_back::log(launcher, &find(args.profile.as_deref())?, kind, &args)?;
        }
        GitAction::Show(args) => {
            going_back::show(launcher, &find(args.profile.as_deref())?, kind, &args)?;
        }
        GitAction::Restore(args) => {
            going_back::restore(launcher, &find(args.profile.as_deref())?, kind, &args)?;
        }
        GitAction::Run { profile, args } => {
            let p = find(profile.as_deref())?;
            let repo = launcher.history_repo(&p, kind);
            if !repo.exists() {
                bail!(
                    "{:?} has no {} yet; turn it on with `{}`",
                    p.name,
                    w.history,
                    w.enable
                );
            }
            let status = repo
                .command()
                .args(&args)
                .status()
                .context("could not run git")?;
            if !status.success() {
                std::process::exit(status.code().unwrap_or(1));
            }
        }
    }
    Ok(())
}

fn print_push_setting(repo: &Repo, setting: Option<&GitSetting>) -> Result<()> {
    let Some(setting) = setting else {
        return Ok(());
    };
    let url = repo.remote_url(&setting.remote)?;
    match (setting.push, url) {
        (true, Some(url)) => println!(
            "Pushes to {} ({}) after each commit",
            setting.remote,
            redact_url(&url)
        ),
        (false, Some(url)) => println!(
            "Remote {} is {}; pushing is off (turn it on with --push)",
            setting.remote,
            redact_url(&url)
        ),
        (_, None) => println!("No remote; pushing is off"),
    }
    Ok(())
}

fn capitalize(s: &str) -> String {
    let mut c = s.chars();
    c.next()
        .map(|f| f.to_uppercase().chain(c).collect())
        .unwrap_or_default()
}

fn status(launcher: &Launcher, p: &Profile, kind: HistoryKind) -> Result<()> {
    let w = words(kind);
    let st = ferrite_app::flows::history::status_of(launcher, p, kind)?;
    let state = match &st.setting {
        Some(g) if g.push => format!("on, pushes to {}", g.remote),
        Some(_) => "on".to_owned(),
        None => "off".to_owned(),
    };
    println!("{:<12} {state}", "History");
    if kind == HistoryKind::Server && p.server.is_none() {
        println!("{:<12} none", "Server");
    }
    println!("{:<12} {}", w.dir_label, st.dir.display());
    let Some(repository) = &st.repository else {
        println!("{:<12} none yet", "Repository");
        return Ok(());
    };
    println!("{:<12} {}", "Repository", repository.display());
    println!(
        "{:<12} {}",
        "Remote",
        match &st.remote_url {
            Some(url) => format!("{} {url}", st.remote),
            None => format!("{} not set", st.remote),
        }
    );
    match &st.last {
        Some(c) => println!(
            "{:<12} {}, last {} {:?}",
            "Commits",
            st.commits,
            c.short_hash(),
            c.subject
        ),
        None => println!("{:<12} none", "Commits"),
    }
    if st.dir.is_dir() {
        println!(
            "{:<12} {}",
            "Changes",
            match st.changes.len() {
                0 => "none since the last commit".to_owned(),
                1 => "1 path since the last commit".to_owned(),
                n => format!("{n} paths since the last commit"),
            }
        );
        for line in st.changes.iter().take(20) {
            println!("{:<12} {line}", "");
        }
        if st.changes.len() > 20 {
            println!(
                "{:<12} ... (`{} run -- status`)",
                "",
                match kind {
                    HistoryKind::Game => "ferrite profile git",
                    HistoryKind::Server => "ferrite server git",
                }
            );
        }
    }
    Ok(())
}

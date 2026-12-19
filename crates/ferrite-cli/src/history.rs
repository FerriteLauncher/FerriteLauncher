//! `ferrite profile git ...`: git history of a profile's game directory,
//! committed before each launch and after the game exits.

use anyhow::{Context, Result, bail};
use clap::{Args, Subcommand};
use ferrite_launcher::{GitSetting, Launcher, Profile, Repo, redact_url};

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

pub fn run(launcher: &Launcher, action: GitAction) -> Result<()> {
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
            let mut setting = p.git.clone().unwrap_or_default();
            if let Some(name) = remote_name {
                setting.remote = name;
            }
            if push.push {
                setting.push = true;
            } else if push.no_push {
                setting.push = false;
            }
            let start = launcher.enable_history(&p.id, setting, remote.as_deref())?;
            let repo = launcher.profile_repo(&start.profile);
            println!(
                "Git history is on for {:?}: {}",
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
            print_push_setting(&repo, start.profile.git.as_ref())?;
        }
        GitAction::Disable { profile } => {
            let p = find(profile.as_deref())?;
            let p = launcher.disable_history(&p.id)?;
            println!(
                "Git history is off for {:?}; the repository was kept at {}",
                p.name,
                launcher.profile_repo(&p).git_dir().display()
            );
        }
        GitAction::Status { profile } => {
            let p = find(profile.as_deref())?;
            status(launcher, &p)?;
        }
        GitAction::Commit { profile, message } => {
            let p = find(profile.as_deref())?;
            let message = message.unwrap_or_else(|| format!("Commit of {} by hand", p.name));
            match launcher.commit_history(&p, &message)? {
                Some(c) => println!("Committed {} {:?}", c.short_hash(), c.subject),
                None => println!("Nothing changed since the last commit"),
            }
        }
        GitAction::Push { profile } => {
            let p = find(profile.as_deref())?;
            let remote = launcher.push_history(&p)?;
            println!("Pushed to {remote}");
        }
        GitAction::Run { profile, args } => {
            let p = find(profile.as_deref())?;
            let repo = launcher.profile_repo(&p);
            if !repo.exists() {
                bail!(
                    "{:?} has no git history yet; turn it on with `ferrite profile git enable`",
                    p.name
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

fn status(launcher: &Launcher, p: &Profile) -> Result<()> {
    let repo = launcher.profile_repo(p);
    let state = match &p.git {
        Some(g) if g.push => format!("on, pushes to {}", g.remote),
        Some(_) => "on".to_owned(),
        None => "off".to_owned(),
    };
    println!("{:<12} {state}", "History");
    println!("{:<12} {}", "Game dir", repo.work_tree().display());
    if !repo.exists() {
        println!("{:<12} none yet", "Repository");
        return Ok(());
    }
    println!("{:<12} {}", "Repository", repo.git_dir().display());
    let remote = p.git.clone().unwrap_or_default().remote;
    println!(
        "{:<12} {}",
        "Remote",
        match repo.remote_url(&remote)? {
            Some(url) => format!("{remote} {}", redact_url(&url)),
            None => format!("{remote} not set"),
        }
    );
    match repo.head()? {
        Some(c) => println!(
            "{:<12} {}, last {} {:?}",
            "Commits",
            repo.commit_count()?,
            c.short_hash(),
            c.subject
        ),
        None => println!("{:<12} none", "Commits"),
    }
    if repo.work_tree().is_dir() {
        let changes = repo.changes()?;
        println!(
            "{:<12} {}",
            "Changes",
            match changes.len() {
                0 => "none since the last commit".to_owned(),
                1 => "1 path since the last commit".to_owned(),
                n => format!("{n} paths since the last commit"),
            }
        );
        for line in changes.iter().take(20) {
            println!("{:<12} {line}", "");
        }
        if changes.len() > 20 {
            println!("{:<12} ... (`ferrite profile git run -- status`)", "");
        }
    }
    Ok(())
}

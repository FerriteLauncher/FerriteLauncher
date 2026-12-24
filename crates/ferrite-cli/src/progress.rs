//! Plain-text progress output on stderr.

use std::io::{IsTerminal, Write};
use std::sync::Mutex;

use ferrite_install::{InstallEvent, Stage};
use ferrite_launcher::{CopyProgress, HistoryEvent, LaunchEvent};
use ferrite_loaders::LoaderEvent;
use ferrite_loaders::installer::LoaderInstallEvent;
use ferrite_loaders::processors::ProcessorEvent;
use ferrite_net::download::Progress;

pub struct Printer {
    tty: bool,
    /// Last printed percentage per line, to avoid flooding non-terminals.
    last: Mutex<Option<(String, u64)>>,
}

impl Printer {
    pub fn new() -> Self {
        Self {
            tty: std::io::stderr().is_terminal(),
            last: Mutex::new(None),
        }
    }

    pub fn launch(&self, e: &LaunchEvent) {
        match e {
            LaunchEvent::Install(e) => self.install(e),
            LaunchEvent::Loader(e) => self.loader(e),
            LaunchEvent::CheckingJava => {
                self.end_line();
                eprintln!("Checking Java...");
            }
            LaunchEvent::RuntimeDownload(component, p) => {
                self.progress(&format!("Java runtime {component}"), p)
            }
            LaunchEvent::JavaSelected(j) => {
                self.end_line();
                eprintln!("Using Java {} at {}", j.version, j.executable.display());
            }
            LaunchEvent::Sandboxed(summary) => {
                self.end_line();
                eprintln!("Sandbox: {summary}");
            }
            LaunchEvent::Launching(cmd) => {
                self.end_line();
                eprintln!("Launching: {}", cmd.join(" "));
            }
            LaunchEvent::DependencyOverrides(list) => {
                self.end_line();
                eprintln!("Dependency overrides: {}", list.join(", "));
            }
            LaunchEvent::History(e) => {
                self.end_line();
                match e {
                    HistoryEvent::Committed(c) => {
                        eprintln!("History: committed {} {:?}", c.short_hash(), c.subject)
                    }
                    HistoryEvent::Unchanged => eprintln!("History: nothing changed"),
                    HistoryEvent::Pushed(remote) => eprintln!("History: pushed to {remote}"),
                }
            }
            LaunchEvent::Warning(w) => {
                self.end_line();
                eprintln!("warning: {w}");
            }
        }
    }

    pub fn install(&self, e: &InstallEvent) {
        match e {
            InstallEvent::StageStarted(stage) => {
                self.end_line();
                eprintln!("{}...", capitalize(stage.label()));
            }
            InstallEvent::Progress(stage, p) => self.progress(stage_name(*stage), p),
            InstallEvent::StageFinished(_) => {}
            InstallEvent::Warning(w) => {
                self.end_line();
                eprintln!("warning: {w}");
            }
            InstallEvent::LibrariesChanged(changes) => {
                self.end_line();
                eprintln!("Library overrides:");
                for c in changes {
                    eprintln!("  {c}");
                }
            }
        }
    }

    pub fn loader(&self, e: &LoaderEvent) {
        match e {
            LoaderEvent::Selected {
                kind,
                version,
                minecraft,
            } => {
                self.end_line();
                eprintln!("Installing {kind} {version} for Minecraft {minecraft}...");
            }
            LoaderEvent::InstallerDownload(p) => self.progress("installer", p),
            LoaderEvent::Installer(LoaderInstallEvent::Extracted(n)) if *n > 0 => {
                self.end_line();
                eprintln!("  extracted {n} file(s) bundled in the installer");
            }
            LoaderEvent::Installer(LoaderInstallEvent::Extracted(_)) => {}
            LoaderEvent::Installer(LoaderInstallEvent::AlreadyInstalled) => {
                self.end_line();
                eprintln!("  already installed");
            }
            LoaderEvent::Installer(LoaderInstallEvent::Download(p)) => {
                self.progress("installer libraries", p)
            }
            LoaderEvent::Installer(LoaderInstallEvent::Processor(p)) => match p {
                ProcessorEvent::Started {
                    index,
                    total,
                    main_class,
                } => {
                    self.end_line();
                    eprintln!("  installer step {}/{total}: {main_class}", index + 1);
                }
                ProcessorEvent::Skipped { index, total } => {
                    self.end_line();
                    eprintln!("  installer step {}/{total}: already done", index + 1);
                }
                // Processor output is noisy; it is included in errors.
                ProcessorEvent::Output(_) | ProcessorEvent::Finished { .. } => {}
            },
            LoaderEvent::Warning(w) => {
                self.end_line();
                eprintln!("warning: {w}");
            }
        }
    }

    /// Progress of a plain download run.
    pub fn download(&self, what: &str, p: &Progress) {
        self.progress(what, p);
    }

    /// Progress of copying files on this computer.
    pub fn copying(&self, p: &CopyProgress) {
        self.counted(
            "files",
            "copied",
            (p.files, p.total_files),
            (p.bytes, p.total_bytes),
        );
    }

    fn progress(&self, what: &str, p: &Progress) {
        self.counted(
            what,
            "downloaded",
            (p.finished_files as u64, p.total_files as u64),
            (p.downloaded_bytes, p.total_bytes),
        );
    }

    /// `files` and `bytes` are how many are done, and how many there are.
    fn counted(&self, what: &str, done: &str, files: (u64, u64), bytes: (u64, u64)) {
        if files.1 == 0 {
            return;
        }
        let percent = files.0 * 100 / files.1;
        let mut last = self.last.lock().unwrap();
        let line = format!(
            "  {what}: {}/{} files, {:.1}/{:.1} MiB {done}",
            files.0,
            files.1,
            bytes.0 as f64 / 1048576.0,
            bytes.1 as f64 / 1048576.0,
        );
        if self.tty {
            eprint!("\r{line}\x1b[K");
            let _ = std::io::stderr().flush();
            *last = Some((what.to_owned(), percent));
        } else {
            let step = percent / 25;
            let changed = match &*last {
                Some((w, prev)) => w != what || prev / 25 != step,
                None => true,
            };
            if changed || files.0 == files.1 {
                if last
                    .as_ref()
                    .is_some_and(|(w, prev)| w == what && *prev == 100)
                {
                    return;
                }
                eprintln!("{line}");
                *last = Some((what.to_owned(), percent));
            }
        }
    }

    fn end_line(&self) {
        let mut last = self.last.lock().unwrap();
        if self.tty && last.is_some() {
            eprintln!();
        }
        *last = None;
    }

    pub fn finish(&self) {
        self.end_line();
    }
}

fn stage_name(stage: Stage) -> &'static str {
    match stage {
        Stage::Libraries => "client and libraries",
        Stage::Assets => "assets",
        other => other.label(),
    }
}

fn capitalize(s: &str) -> String {
    let mut c = s.chars();
    match c.next() {
        Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
        None => String::new(),
    }
}

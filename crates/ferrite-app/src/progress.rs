//! One progress value for a job, folded from the launcher's events.
//!
//! Installs report per stage, loader installers per step, runtime and
//! modpack downloads per file. A front end wants one line ("Downloading
//! assets, 64%") and a fraction for a bar; [`JobProgress`] keeps the
//! newest of each, and [`note`] picks the events worth a line of their
//! own (Java chosen, sandbox, warnings).

use ferrite_install::{InstallEvent, Stage};
use ferrite_launcher::{CopyProgress, HistoryEvent, LaunchEvent};
use ferrite_loaders::LoaderEvent;
use ferrite_loaders::installer::LoaderInstallEvent;
use ferrite_loaders::processors::ProcessorEvent;
use ferrite_net::download::Progress;

/// Where a job stands.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct JobProgress {
    /// What is happening, e.g. "Downloading assets".
    pub stage: String,
    /// Steps (files, installer steps) done out of `total`; `total` is 0
    /// when the amount is not known.
    pub done: u64,
    pub total: u64,
    pub bytes_done: u64,
    pub bytes_total: u64,
}

impl JobProgress {
    /// Progress in `0.0..=1.0`, `None` when the amount is not known.
    pub fn fraction(&self) -> Option<f32> {
        if self.bytes_total > 0 {
            return Some((self.bytes_done as f64 / self.bytes_total as f64).min(1.0) as f32);
        }
        (self.total > 0).then(|| (self.done as f64 / self.total as f64).min(1.0) as f32)
    }

    /// Start a new stage with an unknown amount.
    pub fn stage(&mut self, stage: impl Into<String>) {
        *self = JobProgress {
            stage: stage.into(),
            ..Default::default()
        };
    }

    /// The newest numbers of a download.
    pub fn download(&mut self, stage: impl Into<String>, p: &Progress) {
        self.stage = stage.into();
        self.done = p.finished_files as u64;
        self.total = p.total_files as u64;
        self.bytes_done = p.downloaded_bytes;
        self.bytes_total = p.total_bytes;
    }

    /// The newest numbers of copying files on this computer.
    pub fn copying(&mut self, stage: impl Into<String>, p: &CopyProgress) {
        self.stage = stage.into();
        self.done = p.files;
        self.total = p.total_files;
        self.bytes_done = p.bytes;
        self.bytes_total = p.total_bytes;
    }

    /// Fold one launcher event in.
    pub fn apply(&mut self, e: &LaunchEvent) {
        match e {
            LaunchEvent::Install(e) => self.apply_install(e),
            LaunchEvent::Loader(e) => self.apply_loader(e),
            LaunchEvent::CheckingJava => self.stage("Checking Java"),
            LaunchEvent::RuntimeDownload(component, p) => {
                self.download(format!("Downloading Java runtime ({component})"), p)
            }
            LaunchEvent::JavaSelected(_) => self.stage("Java selected"),
            LaunchEvent::Sandboxed(_) => self.stage("Preparing the sandbox"),
            LaunchEvent::Launching(_) => self.stage("Starting the game"),
            LaunchEvent::DependencyOverrides(_) => self.stage("Writing dependency overrides"),
            LaunchEvent::History(_) => self.stage("Saving the git history"),
            LaunchEvent::Warning(_) => {}
        }
    }

    pub fn apply_install(&mut self, e: &InstallEvent) {
        match e {
            InstallEvent::StageStarted(stage) => self.stage(stage_title(*stage)),
            InstallEvent::Progress(stage, p) => self.download(stage_title(*stage), p),
            InstallEvent::StageFinished(_)
            | InstallEvent::Warning(_)
            | InstallEvent::LibrariesChanged(_) => {}
        }
    }

    pub fn apply_loader(&mut self, e: &LoaderEvent) {
        match e {
            LoaderEvent::Selected { kind, version, .. } => {
                self.stage(format!("Installing {kind} {version}"))
            }
            LoaderEvent::InstallerDownload(p) => {
                self.download("Downloading the loader installer", p)
            }
            LoaderEvent::Installer(LoaderInstallEvent::Download(p)) => {
                self.download("Downloading loader libraries", p)
            }
            LoaderEvent::Installer(LoaderInstallEvent::Processor(
                ProcessorEvent::Started { index, total, .. }
                | ProcessorEvent::Skipped { index, total },
            )) => {
                self.stage = "Running the loader installer".into();
                self.done = *index as u64 + 1;
                self.total = *total as u64;
                self.bytes_done = 0;
                self.bytes_total = 0;
            }
            LoaderEvent::Installer(_) | LoaderEvent::Warning(_) => {}
        }
    }
}

fn stage_title(stage: Stage) -> String {
    let label = match stage {
        Stage::Manifest => "the version list",
        Stage::Version => "version metadata",
        Stage::Libraries => "the game and libraries",
        Stage::Assets => "assets",
        Stage::Natives => "natives",
    };
    format!("Downloading {label}")
}

/// How much a [`note`] matters.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoteLevel {
    Info,
    Warning,
}

/// An event worth a line of its own in a job's log, worded for people.
pub fn note(e: &LaunchEvent) -> Option<(NoteLevel, String)> {
    use NoteLevel::*;
    Some(match e {
        LaunchEvent::Install(InstallEvent::Warning(w)) => (Warning, w.clone()),
        LaunchEvent::Install(InstallEvent::LibrariesChanged(c)) => {
            (Info, format!("Library overrides: {}", c.join("; ")))
        }
        LaunchEvent::Loader(LoaderEvent::Warning(w)) => (Warning, w.clone()),
        LaunchEvent::Loader(LoaderEvent::Selected {
            kind,
            version,
            minecraft,
        }) => (
            Info,
            format!("Installing {kind} {version} for Minecraft {minecraft}"),
        ),
        LaunchEvent::JavaSelected(j) => (
            Info,
            format!("Using Java {} at {}", j.version, j.executable.display()),
        ),
        LaunchEvent::Sandboxed(s) => (Info, format!("Sandbox: {s}")),
        LaunchEvent::DependencyOverrides(list) => {
            (Info, format!("Dependency overrides: {}", list.join(", ")))
        }
        LaunchEvent::History(HistoryEvent::Committed(c)) => (
            Info,
            format!("History: committed {} {:?}", c.short_hash(), c.subject),
        ),
        LaunchEvent::History(HistoryEvent::Unchanged) => (Info, "History: nothing changed".into()),
        LaunchEvent::History(HistoryEvent::Pushed(remote)) => {
            (Info, format!("History: pushed to {remote}"))
        }
        LaunchEvent::Warning(w) => (Warning, w.clone()),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(done: usize, total: usize, bytes: u64, of: u64) -> Progress {
        Progress {
            total_files: total,
            finished_files: done,
            skipped_files: 0,
            total_bytes: of,
            downloaded_bytes: bytes,
        }
    }

    #[test]
    fn install_events_fold_into_one_line() {
        let mut j = JobProgress::default();
        j.apply(&LaunchEvent::Install(InstallEvent::StageStarted(
            Stage::Assets,
        )));
        assert_eq!(j.stage, "Downloading assets");
        assert_eq!(j.fraction(), None);
        j.apply(&LaunchEvent::Install(InstallEvent::Progress(
            Stage::Assets,
            p(5, 10, 50, 200),
        )));
        assert_eq!(j.fraction(), Some(0.25));
        j.apply(&LaunchEvent::Install(InstallEvent::Progress(
            Stage::Assets,
            p(10, 10, 0, 0),
        )));
        assert_eq!(j.fraction(), Some(1.0));
    }

    #[test]
    fn the_java_check_is_not_shown_as_the_natives() {
        let mut j = JobProgress::default();
        j.apply(&LaunchEvent::Install(InstallEvent::StageStarted(
            Stage::Natives,
        )));
        j.apply(&LaunchEvent::Install(InstallEvent::StageFinished(
            Stage::Natives,
        )));
        j.apply(&LaunchEvent::CheckingJava);
        assert_eq!(j.stage, "Checking Java");
        assert_eq!(j.fraction(), None);
        // A runtime just downloaded is run once too.
        j.apply(&LaunchEvent::RuntimeDownload(
            "java-runtime-delta".into(),
            p(3, 3, 30, 30),
        ));
        assert_eq!(j.fraction(), Some(1.0));
        j.apply(&LaunchEvent::CheckingJava);
        assert_eq!(j.stage, "Checking Java");
        assert_eq!(j.fraction(), None);
    }

    #[test]
    fn warnings_do_not_reset_the_progress() {
        let mut j = JobProgress::default();
        j.download("x", &p(1, 4, 0, 0));
        j.apply(&LaunchEvent::Warning("w".into()));
        assert_eq!(j.fraction(), Some(0.25));
        assert_eq!(
            note(&LaunchEvent::Warning("w".into())),
            Some((NoteLevel::Warning, "w".into()))
        );
    }

    #[test]
    fn processor_steps_count() {
        let mut j = JobProgress::default();
        j.apply(&LaunchEvent::Loader(LoaderEvent::Installer(
            LoaderInstallEvent::Processor(ProcessorEvent::Started {
                index: 1,
                total: 4,
                main_class: "x".into(),
            }),
        )));
        assert_eq!((j.done, j.total), (2, 4));
    }
}

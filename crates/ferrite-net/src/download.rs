//! Parallel, checksum-verified downloads.
//!
//! A [`Downloader`] takes a list of [`DownloadTask`]s, skips files that are
//! already present and valid, downloads the rest with a fixed number of
//! worker threads, verifies SHA-1 / size, and moves each file into place
//! atomically. Progress is reported through a callback and the whole run
//! can be cancelled with a [`CancelToken`].

use std::collections::HashSet;
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::time::Duration;

use crate::Client;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DownloadTask {
    pub url: String,
    pub dest: PathBuf,
    /// Expected lowercase hex SHA-1, if known.
    pub sha1: Option<String>,
    /// Expected size in bytes, if known.
    pub size: Option<u64>,
    /// Set the executable bit after download (Unix only).
    pub executable: bool,
}

impl DownloadTask {
    pub fn new(url: impl Into<String>, dest: impl Into<PathBuf>) -> Self {
        Self {
            url: url.into(),
            dest: dest.into(),
            sha1: None,
            size: None,
            executable: false,
        }
    }

    pub fn sha1(mut self, sha1: Option<impl Into<String>>) -> Self {
        self.sha1 = sha1.map(|s| s.into().to_ascii_lowercase());
        self
    }

    pub fn size(mut self, size: Option<u64>) -> Self {
        self.size = size;
        self
    }

    pub fn executable(mut self, executable: bool) -> Self {
        self.executable = executable;
        self
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Progress {
    pub total_files: usize,
    /// Files finished, including skipped and failed ones.
    pub finished_files: usize,
    pub skipped_files: usize,
    /// Sum of the known sizes of the files that need downloading.
    pub total_bytes: u64,
    pub downloaded_bytes: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Report {
    pub downloaded: usize,
    pub skipped: usize,
    pub bytes: u64,
}

#[derive(Debug, thiserror::Error)]
pub enum DownloadError {
    #[error("download cancelled")]
    Cancelled,
    #[error("{} download(s) failed; first: {}", .0.len(), .0.first().map(|f| f.to_string()).unwrap_or_default())]
    Failed(Vec<Failure>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Failure {
    pub url: String,
    pub dest: PathBuf,
    pub message: String,
}

impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{} -> {}: {}",
            self.url,
            self.dest.display(),
            self.message
        )
    }
}

/// Shared cancellation flag.
#[derive(Debug, Clone, Default)]
pub struct CancelToken(Arc<AtomicBool>);

impl CancelToken {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn cancel(&self) {
        self.0.store(true, Ordering::SeqCst);
    }
    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::SeqCst)
    }
}

/// Lowercase hex SHA-1 of a file.
pub fn file_sha1(path: &Path) -> io::Result<String> {
    let mut file = File::open(path)?;
    let mut hasher = sha1_smol::Sha1::new();
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hasher.digest().to_string())
}

/// Lowercase hex SHA-1 of a byte slice.
pub fn bytes_sha1(bytes: &[u8]) -> String {
    sha1_smol::Sha1::from(bytes).digest().to_string()
}

/// Whether `task.dest` exists and matches the expected checksum / size.
/// Without a checksum or size, existence is enough.
pub fn is_up_to_date(task: &DownloadTask) -> bool {
    has_expected_size(task)
        && task
            .sha1
            .as_ref()
            .is_none_or(|expected| file_sha1(&task.dest).is_ok_and(|h| h == *expected))
}

/// Whether `task.dest` is a file of the expected size (of any size when
/// none is known). Its content is not read.
fn has_expected_size(task: &DownloadTask) -> bool {
    let Ok(meta) = fs::metadata(&task.dest) else {
        return false;
    };
    meta.is_file() && task.size.is_none_or(|size| meta.len() == size)
}

pub struct Downloader {
    client: Client,
    concurrency: usize,
    retries: u32,
    retry_delay: Duration,
    verify_existing: bool,
}

impl Downloader {
    pub fn new(client: Client) -> Self {
        Self {
            client,
            concurrency: 8,
            retries: 3,
            retry_delay: Duration::from_millis(500),
            verify_existing: true,
        }
    }

    pub fn concurrency(mut self, n: usize) -> Self {
        self.concurrency = n.max(1);
        self
    }

    pub fn retries(mut self, n: u32) -> Self {
        self.retries = n;
        self
    }

    pub fn retry_delay(mut self, d: Duration) -> Self {
        self.retry_delay = d;
        self
    }

    /// Whether the checksums of files that are already there are compared
    /// (the default). Without it, a file of the expected size is taken as
    /// it is. What is downloaded is verified either way.
    pub fn verify_existing(mut self, verify: bool) -> Self {
        self.verify_existing = verify;
        self
    }

    fn can_skip(&self, task: &DownloadTask) -> bool {
        if self.verify_existing {
            is_up_to_date(task)
        } else {
            has_expected_size(task)
        }
    }

    /// Download every task. Duplicate destinations are downloaded once.
    pub fn run(
        &self,
        tasks: Vec<DownloadTask>,
        cancel: &CancelToken,
        on_progress: &(dyn Fn(&Progress) + Sync),
    ) -> Result<Report, DownloadError> {
        let mut seen = HashSet::new();
        let tasks: Vec<DownloadTask> = tasks
            .into_iter()
            .filter(|t| seen.insert(t.dest.clone()))
            .collect();

        let total_files = tasks.len();
        // Checking existing files is I/O bound too, so it is done by the
        // same workers; sizes of skipped files are subtracted afterwards.
        let total_bytes = AtomicU64::new(tasks.iter().filter_map(|t| t.size).sum());
        let finished = AtomicUsize::new(0);
        let skipped = AtomicUsize::new(0);
        let downloaded_files = AtomicUsize::new(0);
        let downloaded_bytes = AtomicU64::new(0);
        let next = AtomicUsize::new(0);
        let failures = Mutex::new(Vec::new());
        let progress_lock = Mutex::new(());

        let report_progress = || {
            let _guard = progress_lock.lock().unwrap();
            on_progress(&Progress {
                total_files,
                finished_files: finished.load(Ordering::SeqCst),
                skipped_files: skipped.load(Ordering::SeqCst),
                total_bytes: total_bytes.load(Ordering::SeqCst),
                downloaded_bytes: downloaded_bytes.load(Ordering::SeqCst),
            });
        };

        report_progress();

        let workers = self.concurrency.min(total_files.max(1));
        std::thread::scope(|scope| {
            for _ in 0..workers {
                scope.spawn(|| {
                    loop {
                        if cancel.is_cancelled() {
                            return;
                        }
                        let i = next.fetch_add(1, Ordering::SeqCst);
                        let Some(task) = tasks.get(i) else { return };

                        if self.can_skip(task) {
                            if let Some(size) = task.size {
                                total_bytes.fetch_sub(size, Ordering::SeqCst);
                            }
                            skipped.fetch_add(1, Ordering::SeqCst);
                        } else {
                            match self.download_with_retries(task, cancel, &|n| {
                                let before = downloaded_bytes.fetch_add(n, Ordering::SeqCst);
                                // Throttle: report roughly every 512 KiB.
                                if (before + n) / (512 * 1024) != before / (512 * 1024) {
                                    report_progress();
                                }
                            }) {
                                Ok(()) => {
                                    downloaded_files.fetch_add(1, Ordering::SeqCst);
                                }
                                Err(message) => failures.lock().unwrap().push(Failure {
                                    url: task.url.clone(),
                                    dest: task.dest.clone(),
                                    message,
                                }),
                            }
                        }
                        finished.fetch_add(1, Ordering::SeqCst);
                        report_progress();
                    }
                });
            }
        });

        if cancel.is_cancelled() {
            return Err(DownloadError::Cancelled);
        }
        let failures = failures.into_inner().unwrap();
        if !failures.is_empty() {
            return Err(DownloadError::Failed(failures));
        }
        Ok(Report {
            downloaded: downloaded_files.into_inner(),
            skipped: skipped.into_inner(),
            bytes: downloaded_bytes.into_inner(),
        })
    }

    fn download_with_retries(
        &self,
        task: &DownloadTask,
        cancel: &CancelToken,
        on_bytes: &dyn Fn(u64),
    ) -> Result<(), String> {
        let mut last_error = String::new();
        for attempt in 0..=self.retries {
            if cancel.is_cancelled() {
                return Err("cancelled".into());
            }
            if attempt > 0 {
                std::thread::sleep(self.retry_delay * attempt);
            }
            match self.download_once(task, cancel, on_bytes) {
                Ok(()) => return Ok(()),
                Err(e) => last_error = e,
            }
        }
        Err(last_error)
    }

    fn download_once(
        &self,
        task: &DownloadTask,
        cancel: &CancelToken,
        on_bytes: &dyn Fn(u64),
    ) -> Result<(), String> {
        if let Some(parent) = task.dest.parent() {
            fs::create_dir_all(parent).map_err(|e| format!("create {}: {e}", parent.display()))?;
        }
        let part = part_path(&task.dest);
        let result = (|| {
            let mut body = self.client.open(&task.url).map_err(|e| e.to_string())?;
            let mut file =
                File::create(&part).map_err(|e| format!("create {}: {e}", part.display()))?;
            let mut hasher = sha1_smol::Sha1::new();
            let mut written: u64 = 0;
            let mut buf = vec![0u8; 64 * 1024];
            loop {
                if cancel.is_cancelled() {
                    return Err("cancelled".to_owned());
                }
                let n = body.read(&mut buf).map_err(|e| format!("read: {e}"))?;
                if n == 0 {
                    break;
                }
                file.write_all(&buf[..n])
                    .map_err(|e| format!("write: {e}"))?;
                hasher.update(&buf[..n]);
                written += n as u64;
                on_bytes(n as u64);
            }
            file.flush().map_err(|e| format!("write: {e}"))?;
            drop(file);

            if let Some(size) = task.size {
                if written != size {
                    return Err(format!("size mismatch: expected {size}, got {written}"));
                }
            }
            if let Some(expected) = &task.sha1 {
                let actual = hasher.digest().to_string();
                if actual != *expected {
                    return Err(format!("sha1 mismatch: expected {expected}, got {actual}"));
                }
            }
            if task.executable {
                set_executable(&part).map_err(|e| format!("chmod: {e}"))?;
            }
            fs::rename(&part, &task.dest).map_err(|e| format!("rename: {e}"))?;
            Ok(())
        })();
        if result.is_err() {
            let _ = fs::remove_file(&part);
        }
        result
    }
}

fn part_path(dest: &Path) -> PathBuf {
    let mut name = dest.file_name().unwrap_or_default().to_os_string();
    name.push(".ferrite-part");
    dest.with_file_name(name)
}

#[cfg(unix)]
fn set_executable(path: &Path) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let mut perms = fs::metadata(path)?.permissions();
    perms.set_mode(perms.mode() | 0o755);
    fs::set_permissions(path, perms)
}

#[cfg(not(unix))]
fn set_executable(_path: &Path) -> io::Result<()> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use crate::memory::MemoryTransport;

    use super::*;

    fn setup() -> (Arc<MemoryTransport>, Downloader, tempfile::TempDir) {
        let t = Arc::new(MemoryTransport::new());
        let d = Downloader::new(Client::new(t.clone()))
            .concurrency(4)
            .retry_delay(Duration::ZERO);
        (t, d, tempfile::tempdir().unwrap())
    }

    #[test]
    fn downloads_and_verifies() {
        let (t, d, dir) = setup();
        t.route("u/a", 200, b"hello".to_vec());
        let task = DownloadTask::new("u/a", dir.path().join("x/a.txt"))
            .sha1(Some(bytes_sha1(b"hello")))
            .size(Some(5));
        let report = d
            .run(
                vec![task.clone(), task.clone()],
                &CancelToken::new(),
                &|_| {},
            )
            .unwrap();
        assert_eq!(report.downloaded, 1);
        assert_eq!(fs::read(&task.dest).unwrap(), b"hello");

        // Second run skips the valid file without a request.
        let report = d.run(vec![task], &CancelToken::new(), &|_| {}).unwrap();
        assert_eq!(report.skipped, 1);
        assert_eq!(t.request_count("u/a"), 1);
    }

    #[test]
    fn existing_files_are_taken_by_size_without_verifying() {
        let (t, d, dir) = setup();
        t.route("u/a", 200, b"hello".to_vec());
        let task = DownloadTask::new("u/a", dir.path().join("a.txt"))
            .sha1(Some(bytes_sha1(b"hello")))
            .size(Some(5));
        let run = |d: &Downloader| {
            d.run(vec![task.clone()], &CancelToken::new(), &|_| {})
                .unwrap()
        };
        let d = d.verify_existing(false);

        // Same size, other content: taken as it is.
        fs::write(&task.dest, b"jello").unwrap();
        assert_eq!(run(&d).skipped, 1);
        assert_eq!(fs::read(&task.dest).unwrap(), b"jello");
        // Another size, or no file: downloaded.
        fs::write(&task.dest, b"hell").unwrap();
        assert_eq!(run(&d).downloaded, 1);
        fs::remove_file(&task.dest).unwrap();
        assert_eq!(run(&d).downloaded, 1);
        assert_eq!(fs::read(&task.dest).unwrap(), b"hello");

        fs::write(&task.dest, b"jello").unwrap();
        assert_eq!(run(&d.verify_existing(true)).downloaded, 1);
        assert_eq!(fs::read(&task.dest).unwrap(), b"hello");
    }

    #[test]
    fn downloads_are_verified_without_verifying_existing_files() {
        let (t, d, dir) = setup();
        t.route("u/a", 200, b"jello".to_vec());
        let task = DownloadTask::new("u/a", dir.path().join("a.txt"))
            .sha1(Some(bytes_sha1(b"hello")))
            .size(Some(5));
        let result = d
            .verify_existing(false)
            .run(vec![task.clone()], &CancelToken::new(), &|_| {});
        assert!(matches!(result, Err(DownloadError::Failed(_))));
        assert!(!task.dest.exists());
    }

    #[test]
    fn checksum_mismatch_fails_and_leaves_no_file() {
        let (t, d, dir) = setup();
        t.route("u/b", 200, b"evil".to_vec());
        let task = DownloadTask::new("u/b", dir.path().join("b")).sha1(Some(bytes_sha1(b"good")));
        let err = d
            .run(vec![task.clone()], &CancelToken::new(), &|_| {})
            .unwrap_err();
        assert!(matches!(err, DownloadError::Failed(ref f) if f.len() == 1));
        assert!(!task.dest.exists());
        assert!(!part_path(&task.dest).exists());
        // 1 attempt + 3 retries.
        assert_eq!(t.request_count("u/b"), 4);
    }

    #[test]
    fn retries_transient_errors() {
        let (t, d, dir) = setup();
        t.route_sequence("u/c", vec![(503, vec![]), (200, b"ok".to_vec())]);
        let task = DownloadTask::new("u/c", dir.path().join("c"));
        d.run(vec![task.clone()], &CancelToken::new(), &|_| {})
            .unwrap();
        assert_eq!(fs::read(&task.dest).unwrap(), b"ok");
    }

    #[test]
    fn redownloads_corrupt_file() {
        let (t, d, dir) = setup();
        t.route("u/d", 200, b"right".to_vec());
        let dest = dir.path().join("d");
        fs::write(&dest, b"wrong").unwrap();
        let task = DownloadTask::new("u/d", &dest).sha1(Some(bytes_sha1(b"right")));
        let r = d.run(vec![task], &CancelToken::new(), &|_| {}).unwrap();
        assert_eq!(r.downloaded, 1);
        assert_eq!(fs::read(&dest).unwrap(), b"right");
    }

    #[test]
    fn cancelled_before_start() {
        let (t, d, dir) = setup();
        t.route("u/e", 200, b"x".to_vec());
        let cancel = CancelToken::new();
        cancel.cancel();
        let err = d
            .run(
                vec![DownloadTask::new("u/e", dir.path().join("e"))],
                &cancel,
                &|_| {},
            )
            .unwrap_err();
        assert!(matches!(err, DownloadError::Cancelled));
    }

    #[test]
    fn progress_reaches_total() {
        let (t, d, dir) = setup();
        let mut tasks = Vec::new();
        for i in 0..20 {
            let url = format!("u/{i}");
            t.route(&url, 200, vec![b'a'; 10]);
            tasks.push(DownloadTask::new(url, dir.path().join(i.to_string())).size(Some(10)));
        }
        let last = Mutex::new(Progress::default());
        d.run(tasks, &CancelToken::new(), &|p| {
            *last.lock().unwrap() = p.clone()
        })
        .unwrap();
        let last = last.into_inner().unwrap();
        assert_eq!(last.finished_files, 20);
        assert_eq!(last.total_bytes, 200);
        assert_eq!(last.downloaded_bytes, 200);
    }
}

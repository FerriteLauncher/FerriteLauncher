//! Remembering what Javas said about themselves, so that a Java is only
//! run again once it changed.

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::UNIX_EPOCH;

use serde::{Deserialize, Serialize};

use crate::flight::{Flights, Turn};
use crate::{JavaError, JavaInstall, Probed, candidates, parse_major, run_probe};

/// Changed when the file's layout does; other files are ignored.
const FORMAT: u32 = 1;

/// Files of a Java that an update replaces, relative to its home. Those
/// that a Java does not have are left out of [`Known::files`].
const TELLING_FILES: &[&str] = &[
    "lib/modules",
    "lib/server/libjvm.so",
    "lib/server/libjvm.dylib",
    "bin/server/jvm.dll",
    // Java 8, as a JRE and inside a JDK.
    "lib/rt.jar",
    "jre/lib/rt.jar",
];

/// [`crate::probe`] and [`crate::discover`] with a file that keeps the
/// results.
///
/// A result is used for as long as the Java looks the same: the same file
/// behind the path, and the same size and modification time of the
/// executable and of the Java's largest files, and the same `release`
/// file, which names the version. Failures are not kept, and neither are
/// programs outside the Java they start (such as `javapath\java.exe` or
/// version managers' scripts), because they can start another one without
/// changing themselves.
///
/// A file that is missing, damaged or cannot be written only means that
/// Javas are run again.
///
/// Within one process, a Java that is being run already is not started a
/// second time: whoever asks about it waits for the same answer.
#[derive(Debug, Clone)]
pub struct JavaMemory {
    file: PathBuf,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct Store {
    format: u32,
    /// By the path of the executable.
    javas: BTreeMap<String, Known>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Known {
    look: Look,
    version: String,
    arch: Option<String>,
    vendor: Option<String>,
}

/// What a Java looks like from outside, without running it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Look {
    /// The executable with links followed.
    real_path: PathBuf,
    /// Size and modification time (nanoseconds since 1970).
    executable: (u64, u64),
    files: BTreeMap<String, (u64, u64)>,
    release: Option<String>,
}

/// The outcome of running a Java that looked like this.
#[derive(Clone)]
struct Answer {
    look: Option<Look>,
    result: Result<JavaInstall, Arc<JavaError>>,
}

/// Shared by every [`JavaMemory`] of this process.
static RUNNING: Flights<Answer> = Flights::new();

/// Held while the file is read, changed and written.
static SAVING: Mutex<()> = Mutex::new(());

type Prober<'a> = &'a dyn Fn(&Path) -> Result<Probed, JavaError>;

impl JavaMemory {
    /// Keep results in `file`; its directory is created when needed.
    pub fn new(file: impl Into<PathBuf>) -> Self {
        Self { file: file.into() }
    }

    /// Like [`crate::probe`], without running a Java that is known and
    /// unchanged.
    pub fn probe(&self, executable: &Path) -> Result<JavaInstall, JavaError> {
        self.probe_with(executable, &run_probe)
    }

    /// Like [`crate::discover`], running only the Javas that are new or
    /// changed.
    pub fn discover(&self, extra_parents: &[PathBuf]) -> Vec<JavaInstall> {
        self.discover_with(&candidates(extra_parents), &run_probe)
    }

    fn probe_with(&self, executable: &Path, prober: Prober) -> Result<JavaInstall, JavaError> {
        loop {
            let look = Look::of(executable);
            if let Some(install) = self.known(executable, look.as_ref()) {
                return Ok(install);
            }
            match RUNNING.join(executable) {
                Turn::Mine(pilot) => {
                    // Its last run may have ended since the look above.
                    if let Some(install) = self.known(executable, look.as_ref()) {
                        return Ok(install);
                    }
                    let result = prober(executable).map(|probed| {
                        self.learn(executable, look.as_ref(), &probed);
                        probed.install
                    });
                    pilot.land(Answer {
                        look,
                        result: result
                            .as_ref()
                            .map(Clone::clone)
                            .map_err(|e| Arc::new(e.copy())),
                    });
                    return result;
                }
                // Good for this caller if it is about the same Java;
                // otherwise that changed meanwhile.
                Turn::Theirs(Some(answer)) if answer.look == look => {
                    return answer.result.map_err(|e| e.copy());
                }
                Turn::Theirs(_) => {}
            }
        }
    }

    fn discover_with(&self, executables: &[PathBuf], prober: Prober) -> Vec<JavaInstall> {
        executables
            .iter()
            .filter_map(|exe| self.probe_with(exe, prober).ok())
            .collect()
    }

    /// What is remembered about a Java that still has this `look`.
    fn known(&self, executable: &Path, look: Option<&Look>) -> Option<JavaInstall> {
        let mut store = self.load();
        // Paths that are not Unicode are never remembered.
        let known = store.javas.remove(executable.to_str()?)?;
        (Some(&known.look) == look)
            .then(|| known.install(executable))
            .flatten()
    }

    /// Remember what a Java said, if that can be relied on later. Saved
    /// one by one, so that a launch can use what a scan found so far.
    fn learn(&self, executable: &Path, look: Option<&Look>, probed: &Probed) {
        let (Some(key), Some(look)) = (executable.to_str(), look) else {
            return;
        };
        // Looked at again, in case it was being updated meanwhile.
        let reliable = probed.home.as_deref().is_some_and(|home| look.is_in(home))
            && Look::of(executable).as_ref() == Some(look);
        let _saving = SAVING.lock().unwrap_or_else(PoisonError::into_inner);
        let mut store = self.load();
        if reliable {
            let known = Known {
                look: look.clone(),
                version: probed.install.version.clone(),
                arch: probed.install.arch.clone(),
                vendor: probed.install.vendor.clone(),
            };
            store.javas.insert(key.to_owned(), known);
        } else if store.javas.remove(key).is_none() {
            return;
        }
        self.save(store);
    }

    fn load(&self) -> Store {
        fs::read(&self.file)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<Store>(&bytes).ok())
            .filter(|store| store.format == FORMAT)
            .unwrap_or_default()
    }

    /// Two processes saving at once lose one's results, which are then
    /// asked for again.
    fn save(&self, mut store: Store) {
        store.format = FORMAT;
        store.javas.retain(|path, _| Path::new(path).is_file());
        let _ = self.write(&store);
    }

    fn write(&self, store: &Store) -> io::Result<()> {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        if let Some(parent) = self.file.parent() {
            fs::create_dir_all(parent)?;
        }
        let tmp = self.file.with_extension(format!(
            "{}-{}.ferrite-part",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::write(&tmp, serde_json::to_vec_pretty(store)?)
            .and_then(|()| fs::rename(&tmp, &self.file))
            .inspect_err(|_| {
                let _ = fs::remove_file(&tmp);
            })
    }
}

impl Known {
    fn install(&self, executable: &Path) -> Option<JavaInstall> {
        Some(JavaInstall {
            executable: executable.to_path_buf(),
            major: parse_major(&self.version)?,
            version: self.version.clone(),
            arch: self.arch.clone(),
            vendor: self.vendor.clone(),
        })
    }
}

impl Look {
    fn of(executable: &Path) -> Option<Look> {
        let real_path = fs::canonicalize(executable).ok()?;
        real_path.to_str()?;
        let stamp = |path: &Path| {
            let meta = fs::metadata(path).ok().filter(|m| m.is_file())?;
            let modified = meta.modified().ok()?.duration_since(UNIX_EPOCH).ok()?;
            Some((meta.len(), modified.as_nanos() as u64))
        };
        let home = home_of(&real_path)?;
        Some(Look {
            executable: stamp(&real_path)?,
            files: TELLING_FILES
                .iter()
                .filter_map(|name| Some(((*name).to_owned(), stamp(&home.join(name))?)))
                .collect(),
            release: fs::read_to_string(home.join("release")).ok(),
            real_path,
        })
    }

    /// Whether the executable belongs to the Java at `java_home`, as that
    /// Java names its own home.
    fn is_in(&self, java_home: &Path) -> bool {
        let (Some(home), Ok(java_home)) = (home_of(&self.real_path), fs::canonicalize(java_home))
        else {
            return false;
        };
        // The JDK 8 names the JRE inside it.
        java_home == home || java_home == home.join("jre")
    }
}

/// `<home>/bin/java` -> `<home>`.
fn home_of(executable: &Path) -> Option<&Path> {
    executable.parent()?.parent()
}

#[cfg(test)]
mod tests {
    use std::cell::{Cell, RefCell};

    use super::*;
    use crate::exe_name;

    struct Fixture {
        dir: tempfile::TempDir,
        memory: JavaMemory,
        /// What the fake Java answers; `None` fails.
        version: RefCell<Option<&'static str>>,
        home: RefCell<PathBuf>,
        runs: Cell<u32>,
    }

    impl Fixture {
        fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            let memory = JavaMemory::new(dir.path().join("cache").join("java.json"));
            let home = dir.path().join("jdk");
            let fixture = Self {
                dir,
                memory,
                version: RefCell::new(Some("21.0.3")),
                home: RefCell::new(home.clone()),
                runs: Cell::new(0),
            };
            fixture.java_at(&home);
            fixture
        }

        fn java_at(&self, home: &Path) -> PathBuf {
            fs::create_dir_all(home.join("bin")).unwrap();
            fs::create_dir_all(home.join("lib")).unwrap();
            fs::write(home.join("bin").join(exe_name()), "java").unwrap();
            fs::write(home.join("lib").join("modules"), "modules").unwrap();
            fs::write(home.join("release"), "JAVA_VERSION=\"21.0.3\"").unwrap();
            home.join("bin").join(exe_name())
        }

        fn exe(&self) -> PathBuf {
            self.home.borrow().join("bin").join(exe_name())
        }

        fn prober(&self) -> impl Fn(&Path) -> Result<Probed, JavaError> + '_ {
            |exe| {
                self.runs.set(self.runs.get() + 1);
                let failed = || JavaError::Spawn {
                    path: exe.to_path_buf(),
                    source: io::Error::other("does not start"),
                };
                let version = self.version.borrow().ok_or_else(failed)?;
                Ok(Probed {
                    install: JavaInstall {
                        executable: exe.to_path_buf(),
                        version: version.to_owned(),
                        major: parse_major(version).unwrap(),
                        arch: Some("amd64".into()),
                        vendor: Some("Vendor".into()),
                    },
                    home: Some(self.home.borrow().clone()),
                })
            }
        }

        /// Probe `exe`; the version, and whether the Java was run.
        fn probe(&self, exe: &Path) -> (String, bool) {
            let before = self.runs.get();
            let install = self.memory.probe_with(exe, &self.prober()).unwrap();
            assert_eq!(install.executable, exe);
            (install.version, self.runs.get() > before)
        }
    }

    fn ran(version: &str) -> (String, bool) {
        (version.to_owned(), true)
    }

    fn remembered(version: &str) -> (String, bool) {
        (version.to_owned(), false)
    }

    #[test]
    fn an_unchanged_java_is_run_once() {
        let f = Fixture::new();
        let first = f.memory.probe_with(&f.exe(), &f.prober()).unwrap();
        // As another start of Ferrite would.
        let later = JavaMemory::new(&f.memory.file);
        assert_eq!(later.probe_with(&f.exe(), &f.prober()).unwrap(), first);
        assert_eq!(later.discover_with(&[f.exe()], &f.prober()), [first]);
        assert_eq!(f.runs.get(), 1);
        // Nothing but the results is left behind.
        assert_eq!(fs::read_dir(f.dir.path().join("cache")).unwrap().count(), 1);
    }

    #[test]
    fn a_java_updated_in_place_is_run_again() {
        let f = Fixture::new();
        for name in ["release", "lib/modules", "bin/java"] {
            assert_eq!(f.probe(&f.exe()).0, f.version.borrow().unwrap());
            assert!(!f.probe(&f.exe()).1);
            let path = if name == "bin/java" {
                f.exe()
            } else {
                f.home.borrow().join(name)
            };
            fs::write(path, format!("a newer {name}")).unwrap();
            *f.version.borrow_mut() = Some("21.0.4");
            assert_eq!(f.probe(&f.exe()), ran("21.0.4"), "{name}");
        }
        assert_eq!(f.probe(&f.exe()), remembered("21.0.4"));
    }

    #[test]
    fn a_new_version_is_seen_when_sizes_and_times_stay() {
        let f = Fixture::new();
        f.probe(&f.exe());
        let release = f.home.borrow().join("release");
        let modified = fs::metadata(&release).unwrap().modified().unwrap();
        fs::write(&release, "JAVA_VERSION=\"21.0.4\"").unwrap();
        let file = fs::File::options().write(true).open(&release).unwrap();
        file.set_modified(modified).unwrap();
        *f.version.borrow_mut() = Some("21.0.4");
        assert_eq!(f.probe(&f.exe()), ran("21.0.4"));
    }

    #[test]
    fn a_removed_java_is_forgotten() {
        let f = Fixture::new();
        f.probe(&f.exe());
        let old = f.exe();
        fs::remove_dir_all(&*f.home.borrow()).unwrap();
        *f.version.borrow_mut() = None;
        assert!(f.memory.probe_with(&old, &f.prober()).is_err());
        assert!(f.memory.discover_with(&[old], &f.prober()).is_empty());

        *f.version.borrow_mut() = Some("17.0.2");
        let other = f.dir.path().join("other");
        f.java_at(&other);
        *f.home.borrow_mut() = other;
        f.probe(&f.exe());
        let kept: Vec<String> = f.memory.load().javas.into_keys().collect();
        assert_eq!(kept, [f.exe().to_str().unwrap()]);
    }

    #[test]
    fn failures_are_not_remembered() {
        let f = Fixture::new();
        *f.version.borrow_mut() = None;
        assert!(f.memory.probe_with(&f.exe(), &f.prober()).is_err());
        *f.version.borrow_mut() = Some("21.0.3");
        assert_eq!(f.probe(&f.exe()), ran("21.0.3"));
    }

    #[test]
    fn a_program_that_starts_a_java_elsewhere_is_always_run() {
        let f = Fixture::new();
        let stub = f.java_at(&f.dir.path().join("javapath"));
        assert_eq!(f.probe(&stub), ran("21.0.3"));
        *f.version.borrow_mut() = Some("25.0.1");
        assert_eq!(f.probe(&stub), ran("25.0.1"));
    }

    #[test]
    fn the_jre_inside_a_jdk_8_is_its_home() {
        let f = Fixture::new();
        *f.version.borrow_mut() = Some("1.8.0_412");
        let exe = f.exe();
        let jre = f.home.borrow().join("jre");
        fs::create_dir_all(&jre).unwrap();
        *f.home.borrow_mut() = jre;
        assert_eq!(f.probe(&exe), ran("1.8.0_412"));
        assert_eq!(f.probe(&exe), remembered("1.8.0_412"));
    }

    #[test]
    fn a_damaged_file_is_replaced() {
        let f = Fixture::new();
        fs::create_dir_all(f.memory.file.parent().unwrap()).unwrap();
        for damaged in [
            "",
            "{\"format\":1,\"javas\":{",
            "[]",
            "{\"format\":99,\"javas\":{}}",
        ] {
            fs::write(&f.memory.file, damaged).unwrap();
            assert_eq!(f.probe(&f.exe()), ran("21.0.3"), "{damaged:?}");
            assert_eq!(f.probe(&f.exe()), remembered("21.0.3"), "{damaged:?}");
        }
    }

    #[test]
    fn a_file_that_cannot_be_written_stops_nothing() {
        let f = Fixture::new();
        // A file where the directory should be.
        fs::write(f.dir.path().join("cache"), "").unwrap();
        assert_eq!(f.probe(&f.exe()), ran("21.0.3"));
        assert_eq!(f.probe(&f.exe()), ran("21.0.3"));
        // A directory where the file should be.
        let memory = JavaMemory::new(f.dir.path().join("jdk"));
        assert!(memory.probe_with(&f.exe(), &f.prober()).is_ok());
        assert_eq!(fs::read_dir(f.dir.path()).unwrap().count(), 2);
    }

    #[cfg(unix)]
    #[test]
    fn a_link_to_another_java_is_noticed() {
        let f = Fixture::new();
        let link = f.dir.path().join("java");
        std::os::unix::fs::symlink(f.exe(), &link).unwrap();
        assert_eq!(f.probe(&link), ran("21.0.3"));
        assert_eq!(f.probe(&link), remembered("21.0.3"));

        let other = f.dir.path().join("other");
        let exe = f.java_at(&other);
        *f.home.borrow_mut() = other;
        *f.version.borrow_mut() = Some("25.0.1");
        fs::remove_file(&link).unwrap();
        std::os::unix::fs::symlink(exe, &link).unwrap();
        assert_eq!(f.probe(&link), ran("25.0.1"));
    }

    /// Ask about one Java from two threads, the second while the first
    /// runs it. Returns both answers and the number of runs.
    fn ask_twice_at_once(
        exe: &Path,
        memory: &JavaMemory,
        answer: impl Fn() -> Result<Probed, JavaError> + Sync,
    ) -> ([Result<JavaInstall, JavaError>; 2], usize) {
        let runs = std::sync::atomic::AtomicUsize::new(0);
        let (started, wait) = std::sync::mpsc::channel();
        let started = Mutex::new(started);
        let prober = |_: &Path| {
            runs.fetch_add(1, Ordering::SeqCst);
            started.lock().unwrap().send(()).unwrap();
            // Long enough for the other thread to ask.
            std::thread::sleep(std::time::Duration::from_millis(300));
            answer()
        };
        let answers = std::thread::scope(|s| {
            let first = s.spawn(|| memory.probe_with(exe, &prober));
            wait.recv().unwrap();
            let second = memory.probe_with(exe, &prober);
            [first.join().unwrap(), second]
        });
        (answers, runs.into_inner())
    }

    fn answer(exe: &Path, home: &Path) -> Probed {
        Probed {
            install: JavaInstall {
                executable: exe.to_path_buf(),
                version: "21.0.3".into(),
                major: 21,
                arch: None,
                vendor: None,
            },
            home: Some(home.to_path_buf()),
        }
    }

    #[test]
    fn two_askers_at_once_run_a_java_once() {
        let f = Fixture::new();
        let (exe, home) = (f.exe(), f.home.borrow().clone());
        let (answers, runs) = ask_twice_at_once(&exe, &f.memory, || Ok(answer(&exe, &home)));
        assert_eq!(runs, 1);
        assert_eq!(answers.map(|a| a.unwrap().version), ["21.0.3"; 2]);

        // Also one that is not remembered.
        let stub = f.java_at(&f.dir.path().join("javapath"));
        let (answers, runs) = ask_twice_at_once(&stub, &f.memory, || Ok(answer(&stub, &home)));
        assert_eq!(runs, 1);
        assert!(answers.iter().all(Result::is_ok));

        // And one that does not start.
        let broken = f.java_at(&f.dir.path().join("broken"));
        let (answers, runs) = ask_twice_at_once(&broken, &f.memory, || {
            Err(JavaError::Spawn {
                path: broken.clone(),
                source: io::Error::from(io::ErrorKind::PermissionDenied),
            })
        });
        assert_eq!(runs, 1);
        let [first, second] = answers.map(|a| a.unwrap_err().to_string());
        assert_eq!(first, second);
    }

    #[test]
    fn an_answer_about_the_java_before_an_update_is_not_used() {
        let f = Fixture::new();
        let (exe, home) = (f.exe(), f.home.borrow().clone());
        let running = std::sync::Barrier::new(2);
        let old = |_: &Path| {
            running.wait();
            std::thread::sleep(std::time::Duration::from_millis(300));
            Ok(answer(&exe, &home))
        };
        let new = |_: &Path| {
            let mut new = answer(&exe, &home);
            new.install.version = "21.0.4".into();
            Ok(new)
        };
        std::thread::scope(|s| {
            let scan = s.spawn(|| f_probe(&f.memory.file, &exe, &old));
            running.wait();
            fs::write(home.join("release"), "JAVA_VERSION=\"21.0.4\"").unwrap();
            assert_eq!(f_probe(&f.memory.file, &exe, &new), "21.0.4");
            scan.join().unwrap();
        });
        assert_eq!(f_probe(&f.memory.file, &exe, &old_never), "21.0.4");

        fn f_probe(file: &Path, exe: &Path, prober: Prober) -> String {
            let memory = JavaMemory::new(file);
            memory.probe_with(exe, prober).unwrap().version
        }
        fn old_never(_: &Path) -> Result<Probed, JavaError> {
            panic!("the new version is remembered")
        }
    }

    #[test]
    fn a_run_that_panics_leaves_nobody_waiting() {
        let f = Fixture::new();
        let exe = f.exe();
        let memory = f.memory.clone();
        let path = exe.clone();
        let panicked = std::thread::spawn(move || {
            let _ = memory.probe_with(&path, &|_| panic!("on purpose"));
        });
        assert!(panicked.join().is_err());
        assert_eq!(f.probe(&exe), ran("21.0.3"));
    }

    #[test]
    fn remembers_a_real_java_if_present() {
        let f = Fixture::new();
        let found = f.memory.discover(&[]);
        assert_eq!(found, crate::discover(&[]));
        assert_eq!(f.memory.discover(&[]), found);
    }
}

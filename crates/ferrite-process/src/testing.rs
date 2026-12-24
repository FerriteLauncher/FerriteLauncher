//! Programs for tests to start, such as a shell script in place of `java`.

use std::path::Path;

/// Write the shell script `text` to `path` and make it executable.
///
/// Tests must not write a program they start with `fs::write`: tests run as
/// threads of one process, and a program that another thread starts at that
/// moment gets a copy of the file that is open for writing, until it `exec`s.
/// Linux refuses to start a file somebody can still write to ("Text file
/// busy"), so the test would fail now and then. Here another process writes
/// the file, so this one never has it open.
///
/// # Panics
///
/// When the file cannot be written.
pub fn write_script(path: &Path, text: &str) {
    let status = crate::command::command("/bin/sh")
        .args(["-c", r#"printf %s "$2" >"$1" && chmod 755 "$1""#, "sh"])
        .arg(path)
        .arg(text)
        .status()
        .expect("/bin/sh starts");
    assert!(status.success(), "could not write {}", path.display());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_script_starts_while_other_threads_start_programs() {
        let dir = tempfile::tempdir().unwrap();
        std::thread::scope(|scope| {
            for thread in 0..8 {
                let script = dir.path().join(format!("script-{thread}"));
                scope.spawn(move || {
                    for run in 0..50 {
                        write_script(&script, &format!("#!/bin/sh\necho '%s' \"$1\" {run}\n"));
                        let out = crate::command::command(&script).arg("a b").output();
                        let out = out.unwrap_or_else(|e| panic!("run {run}: {e}"));
                        assert_eq!(out.stdout, format!("%s a b {run}\n").as_bytes());
                    }
                });
            }
        });
    }
}

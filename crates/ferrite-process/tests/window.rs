//! Which console programs started with [`ferrite_process::command`] get, from a
//! process without a console (the desktop app) and from one with a
//! console (the command line).
//!
//! Has its own `main`: the test starts itself in both roles.
#![allow(clippy::disallowed_methods)]

#[cfg(not(windows))]
fn main() {}

#[cfg(windows)]
fn main() {
    use std::os::windows::process::CommandExt;
    use std::process::Command;

    use windows_sys::Win32::System::Console::{GetConsoleProcessList, GetConsoleWindow};
    use windows_sys::Win32::System::Threading::{CREATE_NEW_CONSOLE, DETACHED_PROCESS};

    let me = std::env::current_exe().unwrap();
    let args: Vec<String> = std::env::args().skip(1).collect();
    let run = |cmd: &mut Command| {
        let out = cmd.output().unwrap();
        assert!(out.status.success(), "{out:?}");
        String::from_utf8(out.stdout).unwrap().trim().to_owned()
    };
    match args.first().map(String::as_str) {
        // Tell about the console this process was given.
        Some("--child") => {
            let mut ids = [0; 8];
            // SAFETY: a buffer of the given length.
            let sharing = unsafe { GetConsoleProcessList(ids.as_mut_ptr(), 8) };
            // SAFETY: takes nothing.
            let window = !unsafe { GetConsoleWindow() }.is_null();
            println!("sharing={sharing} window={window}");
        }
        Some("--through-ferrite") => {
            println!(
                "{}",
                run(ferrite_process::command::command(&me).arg("--child"))
            );
        }
        Some("--plainly") => println!("{}", run(Command::new(&me).arg("--child"))),
        // Other arguments are the test runner's.
        _ => {
            let from =
                |flags: u32, role: &str| run(Command::new(&me).arg(role).creation_flags(flags));
            // The window this is about: without it the test shows nothing.
            assert_eq!(
                from(DETACHED_PROCESS, "--plainly"),
                "sharing=1 window=true",
                "Windows no longer opens a console for such a program"
            );
            // A console of its own that has no window.
            assert_eq!(
                from(DETACHED_PROCESS, "--through-ferrite"),
                "sharing=1 window=false"
            );
            // The console of the program that started it.
            assert_eq!(
                from(CREATE_NEW_CONSOLE, "--through-ferrite"),
                "sharing=2 window=true"
            );
            println!("console windows: ok");
        }
    }
}

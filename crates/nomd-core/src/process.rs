//! The one way the workspace starts a process (#657): [`command`], std's
//! `Command` that on Windows opens no console window.
//!
//! On Windows a console program started by a process that has no console
//! gets a new console, and with it a window. The Claude desktop app has
//! none, nor has the nomd that runs in the background (`background.rs` in
//! the binary), whose `claude -p` opened one each time; a `git`, `nomd`,
//! `icacls` or `cmd` started from such a process did the same, and the
//! owner saw windows come and go while the hooks and the tests ran.
//! `CREATE_NO_WINDOW` gives the child its console without the window.
//!
//! Only to a process that has no console: one that has (a terminal, or the
//! hidden console of a parent started with that flag) shares it with its
//! children as before, which opens no window either. There the flag would
//! change what the child gets: a console of its own, not the terminal's
//! (Ctrl+C in the terminal would no longer reach it, and an editor opened
//! for the user would not show), at the cost of a new `conhost.exe` per
//! child, tens of milliseconds each. Whether there is a console is
//! asked once, by opening `CONOUT$`, which only an attached console has.
//!
//! The flag changes no pipe: stdin, stdout, stderr and the exit status are
//! what the caller sets and reads, as with std's `Command` made directly;
//! a child that inherits them writes where it wrote. None of the
//! processes the workspace starts is interactive (each runs with its
//! stdio set or piped, or in a test); one that needs the user would get
//! the terminal's console, if there is one, as above.
//!
//! Every process of the workspace, its tests' included, comes from here:
//! `tests/process.rs` reads the sources and refuses a `Command` made
//! anywhere else. A caller that sets its own creation flags replaces this
//! one (`creation_flags` sets them all): the `DETACHED_PROCESS` of the nomd in
//! the background gives it no console at all, so no window either.

use std::ffi::OsStr;
use std::process::Command;

/// `program` as std's `Command` makes it, which on Windows, from a process
/// with no console, starts it with `CREATE_NO_WINDOW` (#657).
pub fn command(program: impl AsRef<OsStr>) -> Command {
    // Changed only on Windows.
    #[cfg_attr(not(windows), allow(unused_mut))]
    let mut cmd = Command::new(program);
    #[cfg(windows)]
    if !has_console() {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd
}

/// Whether this process has a console, visible or not: `CONOUT$`, its
/// screen buffer, opens only then. Asked once: nomd neither frees nor
/// allocates one.
#[cfg(windows)]
fn has_console() -> bool {
    static HAS: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *HAS.get_or_init(|| {
        std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open("CONOUT$")
            .is_ok()
    })
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use std::os::windows::process::CommandExt;
    use std::process::Stdio;

    /// Set in the children of `a_process_with_no_console_knows_it`: what
    /// the child does.
    const PROBE: &str = "NOMD_TEST_CONSOLE_PROBE";
    const NAME: &str = "process::tests::a_process_with_no_console_knows_it";
    const DETACHED_PROCESS: u32 = 0x0000_0008;

    /// This test run again in a child made by `cmd`, as `probe`: what it
    /// says, from `console:` to the end of its line (libtest writes the
    /// test's name before it).
    fn probe(mut cmd: Command, probe: &str) -> String {
        let out = cmd
            .args([NAME, "--exact", "--nocapture", "--test-threads=1"])
            .env(PROBE, probe)
            .stdin(Stdio::null())
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert!(out.status.success(), "{probe}: {stdout}");
        stdout
            .lines()
            .find_map(|l| l.find("console:").map(|at| l[at..].to_owned()))
            .unwrap_or_else(|| panic!("{probe}: {stdout}"))
    }

    /// #657: a child started with no console (`DETACHED_PROCESS`, as the
    /// summary is) knows it has none, and the child it starts from
    /// [`command`] gets one, the hidden one of `CREATE_NO_WINDOW`; a child
    /// [`command`] starts from a process with a console has one too, its
    /// parent's or a hidden one. Were `CONOUT$` to open with no console,
    /// the flag would never be set, and every window would be back.
    #[test]
    fn a_process_with_no_console_knows_it() {
        let exe = std::env::current_exe().unwrap();
        match std::env::var(PROBE).as_deref() {
            Ok("plain") => println!("console: {}", has_console()),
            Ok("detached") => {
                let child = probe(command(&exe), "plain");
                println!("console: {} {child}", has_console());
            }
            _ => {
                assert_eq!(probe(command(&exe), "plain"), "console: true");
                let mut detached = command(&exe);
                detached.creation_flags(DETACHED_PROCESS);
                assert_eq!(probe(detached, "detached"), "console: false console: true");
            }
        }
    }
}

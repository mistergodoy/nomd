//! The calls of nomd to Windows that need `unsafe`, and only them.
//!
//! The rest of the workspace forbids `unsafe` (`unsafe_code = "forbid"`):
//! a Windows fix that has no safe path lives here, in a crate of its own,
//! where `unsafe` is denied unless a function allows it by name (#335, the
//! owner's choice over relaxing the lint in the binary). Off Windows every
//! function here does nothing, so the binary calls them without `cfg`.

/// Makes this process's stdin, stdout and stderr not inheritable, so the
/// processes it starts do not get them unless asked for (#335).
///
/// Windows gives a new process every inheritable handle of its parent,
/// whatever stdio the child was given: `Command` always creates it with
/// `bInheritHandles`, and turning that off, or passing an explicit list of
/// handles, is still nightly only (rust-lang/rust#146407). Claude Code
/// hands a hook inheritable pipes, so the summary the hook leaves running,
/// and the `claude -p` it starts, held the hook's stdout and stderr open
/// until the model answered; Claude Code reads them to the end, gave up
/// after 500 ms of silence and marked the hook's output incomplete. The
/// same held for the `claude` left under a `cmd.exe` killed on timeout.
///
/// A child given them on purpose (`Stdio::inherit`, the default of
/// `Command::spawn` and `Command::status`) still gets them: std passes it
/// duplicates made inheritable for it. Call it first thing in `main`,
/// before any process is started. A handle that is missing, or whose flag
/// cannot change (a console pseudo-handle of old Windows), is left as it
/// was.
#[cfg(windows)]
#[allow(unsafe_code)]
pub fn std_handles_not_inherited() {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Foundation::{HANDLE_FLAG_INHERIT, SetHandleInformation};
    for handle in [
        std::io::stdin().as_raw_handle(),
        std::io::stdout().as_raw_handle(),
        std::io::stderr().as_raw_handle(),
    ] {
        if handle.is_null() {
            continue;
        }
        // SAFETY: a handle std got from `GetStdHandle`, valid while the
        // process lives and never closed by std; only its inherit flag
        // changes. Failure leaves it as it was, and nothing else depends
        // on the flag.
        unsafe { SetHandleInformation(handle, HANDLE_FLAG_INHERIT, 0) };
    }
}

/// Elsewhere nothing to do: a child given null stdio gets `/dev/null` on
/// 0, 1 and 2, and std opens every other descriptor close-on-exec.
#[cfg(not(windows))]
pub fn std_handles_not_inherited() {}

//! The calls of nomd to Windows that need `unsafe`, and only them.
//!
//! The rest of the workspace forbids `unsafe` (`unsafe_code = "forbid"`):
//! a Windows fix that has no safe path lives here, in a crate of its own,
//! where `unsafe` is denied unless a function allows it by name (#335, the
//! owner's choice over relaxing the lint in the binary). Off Windows every
//! function here does nothing, or says it is unsupported, so the binary
//! and nomd-core call them without `cfg`.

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

/// Which file `file` is: the serial number of its volume and its index on
/// it (`GetFileInformationByHandle`), the same by whatever name or link it
/// is reached, and another for another file (#421). std gives them only in
/// nightly (`windows_by_handle`). Off Windows, `Unsupported`.
#[cfg(windows)]
#[allow(unsafe_code)]
pub fn file_id(file: &std::fs::File) -> std::io::Result<(u32, u64)> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, GetFileInformationByHandle,
    };
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: the handle is the open file's, valid while `file` is
    // borrowed, and stays std's; `info` is a plain struct owned here, of
    // the type the call fills, and read only after it says it filled it.
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
        return Err(std::io::Error::last_os_error());
    }
    let index = (u64::from(info.nFileIndexHigh) << 32) | u64::from(info.nFileIndexLow);
    Ok((info.dwVolumeSerialNumber, index))
}

/// Off Windows: the device and inode std gives (`MetadataExt`) are the
/// same thing.
#[cfg(not(windows))]
pub fn file_id(_: &std::fs::File) -> std::io::Result<(u32, u64)> {
    Err(std::io::ErrorKind::Unsupported.into())
}

/// Where `file` is now: the path Windows has for the open file
/// (`GetFinalPathNameByHandleW`), with every link and junction on the way
/// resolved, in the form `std::fs::canonicalize` gives (`\\?\C:\...`).
/// Unlike `canonicalize` on its name, it is where the file that was opened
/// went, even if a folder on its path changed since (#421). Off Windows,
/// `Unsupported`.
#[cfg(windows)]
#[allow(unsafe_code)]
pub fn final_path(file: &std::fs::File) -> std::io::Result<std::path::PathBuf> {
    use std::os::windows::ffi::OsStringExt;
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_NAME_NORMALIZED, GetFinalPathNameByHandleW, VOLUME_NAME_DOS,
    };
    let mut buf = vec![0u16; 260];
    loop {
        let room = u32::try_from(buf.len()).unwrap_or(u32::MAX);
        // SAFETY: the handle is the open file's, valid while `file` is
        // borrowed, and stays std's; the call writes at most `room` units
        // into `buf`, which has that many, and returns how many it wrote
        // (without the closing NUL), or the room it needs, or 0.
        let n = unsafe {
            GetFinalPathNameByHandleW(
                file.as_raw_handle(),
                buf.as_mut_ptr(),
                room,
                FILE_NAME_NORMALIZED | VOLUME_NAME_DOS,
            )
        } as usize;
        if n == 0 {
            return Err(std::io::Error::last_os_error());
        }
        if n < buf.len() {
            buf.truncate(n);
            return Ok(std::ffi::OsString::from_wide(&buf).into());
        }
        // Too small: `n` is the room needed, the closing NUL included.
        buf.resize(n, 0);
    }
}

/// Off Windows: where an open file is comes another way (`/proc`).
#[cfg(not(windows))]
pub fn final_path(_: &std::fs::File) -> std::io::Result<std::path::PathBuf> {
    Err(std::io::ErrorKind::Unsupported.into())
}

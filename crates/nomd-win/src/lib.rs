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

/// What a file or folder is, read by a handle open on it (#421).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Info {
    /// The serial number of its volume.
    pub volume: u64,
    /// Which one it is on the volume: the 128 bits of `FileIdInfo`, which
    /// ReFS needs (its 64-bit index is not unique there), or the 64-bit
    /// index where the file system gives no such id.
    pub id: u128,
    /// How many names (hard links) it has.
    pub links: u32,
    /// A folder (a junction too: a folder that is a link).
    pub folder: bool,
    /// A symbolic link or a junction: a reparse point whose tag is a name
    /// surrogate, what std's `is_symlink` counts. Another reparse point (a
    /// file kept by OneDrive, say) is what it holds.
    pub link: bool,
}

/// What `file`, open, is ([`Info`]): `GetFileInformationByHandle`, and
/// `GetFileInformationByHandleEx` for the reparse tag and the 128-bit id.
/// std gives the id only in nightly (`windows_by_handle`). Off Windows,
/// `Unsupported`.
#[cfg(windows)]
#[allow(unsafe_code)]
pub fn info(file: &std::fs::File) -> std::io::Result<Info> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT,
        FILE_ATTRIBUTE_TAG_INFO, FILE_ID_INFO, FileAttributeTagInfo, FileIdInfo,
        GetFileInformationByHandle, GetFileInformationByHandleEx,
    };
    let handle = file.as_raw_handle();
    let mut basic = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: the handle is the open file's, valid while `file` is
    // borrowed, and stays std's; `basic` is a plain struct owned here, of
    // the type the call fills, and read only after it says it filled it.
    if unsafe { GetFileInformationByHandle(handle, &mut basic) } == 0 {
        return Err(std::io::Error::last_os_error());
    }
    let link = basic.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT != 0 && {
        let mut tag = FILE_ATTRIBUTE_TAG_INFO::default();
        // SAFETY: as above; the class names the struct passed, and the
        // size given is its own.
        let read = unsafe {
            GetFileInformationByHandleEx(
                handle,
                FileAttributeTagInfo,
                (&raw mut tag).cast(),
                size_of::<FILE_ATTRIBUTE_TAG_INFO>() as u32,
            )
        } != 0;
        // A name surrogate (`IsReparseTagNameSurrogate`). A tag that
        // cannot be read counts as a link: not followed, not gone into.
        !read || tag.ReparseTag & 0x2000_0000 != 0
    };
    let mut ids = FILE_ID_INFO::default();
    // SAFETY: as for the tag.
    let long = unsafe {
        GetFileInformationByHandleEx(
            handle,
            FileIdInfo,
            (&raw mut ids).cast(),
            size_of::<FILE_ID_INFO>() as u32,
        )
    } != 0;
    let (volume, id) = if long {
        (
            ids.VolumeSerialNumber,
            u128::from_le_bytes(ids.FileId.Identifier),
        )
    } else {
        (
            u64::from(basic.dwVolumeSerialNumber),
            (u128::from(basic.nFileIndexHigh) << 32) | u128::from(basic.nFileIndexLow),
        )
    };
    Ok(Info {
        volume,
        id,
        links: basic.nNumberOfLinks,
        folder: basic.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY != 0,
        link,
    })
}

/// Off Windows: what std's `MetadataExt` gives.
#[cfg(not(windows))]
pub fn info(_: &std::fs::File) -> std::io::Result<Info> {
    Err(std::io::ErrorKind::Unsupported.into())
}

/// What [`open_at`] opens, or makes, in a folder (#421). Each opens the
/// entry itself: a symbolic link or a junction there is opened as what it
/// is ([`Info::link`]), never followed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum At {
    /// What is there, to go into if it is a folder: to make entries in it
    /// and open those below it. Not shared for deleting, so while it is
    /// open nobody renames, moves or deletes it, and the way to what is
    /// made in it stays as it is.
    Folder,
    /// A new folder, made and opened in one step; fails if anything is
    /// there. Held as [`At::Folder`] is, and open for [`delete`].
    NewFolder,
    /// A new file, made and opened in one step, to read, write, rename
    /// ([`rename_at`]) and [`delete`]; fails if anything is there. Shared
    /// with nobody: while it is open no other process opens it to read it,
    /// write in it, move it or delete it. Another name (a hard link) can
    /// still be given to it (`CreateHardLinkW` asks for no access that
    /// sharing stops): [`Info::links`] tells.
    NewFile,
    /// A file there, to read, shared only for reading: while it is open
    /// nobody writes in it, moves it or deletes it.
    File,
    /// [`At::File`], open for [`delete`] too (#643); a symbolic link there
    /// is the link.
    FileToDelete,
    /// Whatever is there, only to tell what it is ([`info`]). Shared every
    /// way, it stands in nobody's way.
    Entry,
}

#[cfg(windows)]
impl At {
    /// What [`open_at`] asks of `NtCreateFile` for it: the access, the
    /// sharing, whether to open or to make, and the options.
    fn asks(self) -> (u32, u32, u32, u32) {
        use windows_sys::Wdk::Storage::FileSystem::{
            FILE_CREATE, FILE_DIRECTORY_FILE, FILE_NON_DIRECTORY_FILE, FILE_OPEN,
            FILE_OPEN_FOR_BACKUP_INTENT, FILE_OPEN_REPARSE_POINT, FILE_SYNCHRONOUS_IO_NONALERT,
        };
        use windows_sys::Win32::Storage::FileSystem::{
            DELETE, FILE_GENERIC_READ, FILE_GENERIC_WRITE, FILE_LIST_DIRECTORY,
            FILE_READ_ATTRIBUTES, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE,
            FILE_TRAVERSE, SYNCHRONIZE,
        };
        let folder = FILE_LIST_DIRECTORY | FILE_TRAVERSE | FILE_READ_ATTRIBUTES | SYNCHRONIZE;
        let not_deleting = FILE_SHARE_READ | FILE_SHARE_WRITE;
        let own = FILE_OPEN_REPARSE_POINT | FILE_SYNCHRONOUS_IO_NONALERT;
        match self {
            At::Folder => (
                folder,
                not_deleting,
                FILE_OPEN,
                own | FILE_OPEN_FOR_BACKUP_INTENT,
            ),
            At::NewFolder => (
                folder | DELETE,
                not_deleting,
                FILE_CREATE,
                own | FILE_OPEN_FOR_BACKUP_INTENT | FILE_DIRECTORY_FILE,
            ),
            At::NewFile => (
                FILE_GENERIC_READ | FILE_GENERIC_WRITE | DELETE,
                0,
                FILE_CREATE,
                own | FILE_NON_DIRECTORY_FILE,
            ),
            At::File => (
                FILE_GENERIC_READ,
                FILE_SHARE_READ,
                FILE_OPEN,
                own | FILE_NON_DIRECTORY_FILE,
            ),
            At::FileToDelete => (
                FILE_GENERIC_READ | DELETE,
                FILE_SHARE_READ,
                FILE_OPEN,
                own | FILE_NON_DIRECTORY_FILE,
            ),
            At::Entry => (
                FILE_READ_ATTRIBUTES | SYNCHRONIZE,
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                FILE_OPEN,
                own | FILE_OPEN_FOR_BACKUP_INTENT,
            ),
        }
    }
}

/// What an `Nt…` call answered, an error as std has the system's.
#[cfg(windows)]
#[allow(unsafe_code)]
fn answered(status: windows_sys::Win32::Foundation::NTSTATUS) -> std::io::Result<()> {
    if status >= 0 {
        return Ok(());
    }
    // SAFETY: only maps a status code to an error code.
    let error = unsafe { windows_sys::Win32::Foundation::RtlNtStatusToDosError(status) };
    Err(std::io::Error::from_raw_os_error(error as i32))
}

/// `name` in UTF-16, refused unless it is one plain name: not empty, not
/// `.` or `..`, with no separator, no `:` (which names a stream of a
/// file) and no NUL.
#[cfg(windows)]
fn one_name(name: &std::ffi::OsStr) -> std::io::Result<Vec<u16>> {
    use std::os::windows::ffi::OsStrExt;
    let wide: Vec<u16> = name.encode_wide().collect();
    let odd = |c: &u16| [0, u16::from(b'\\'), u16::from(b'/'), u16::from(b':')].contains(c);
    if wide.is_empty() || name == "." || name == ".." || wide.iter().any(odd) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "not one plain name",
        ));
    }
    Ok(wide)
}

/// Opens, or makes, `name` in the folder `dir` as `at` says, by
/// `NtCreateFile` relative to the folder's handle, as `openat` does on
/// Unix: what is looked up is that one name in that folder, wherever the
/// folder is now, never a path from the root that another process could
/// change on the way (#421). Case is compared as `CreateFileW` does
/// (`OBJ_CASE_INSENSITIVE`, which a folder made case sensitive overrides).
/// Off Windows, `Unsupported`.
#[cfg(windows)]
#[allow(unsafe_code)]
pub fn open_at(
    dir: &std::fs::File,
    name: &std::ffi::OsStr,
    at: At,
) -> std::io::Result<std::fs::File> {
    use std::os::windows::io::{AsRawHandle, FromRawHandle};
    use windows_sys::Wdk::Foundation::OBJECT_ATTRIBUTES;
    use windows_sys::Wdk::Storage::FileSystem::NtCreateFile;
    use windows_sys::Win32::Foundation::{OBJ_CASE_INSENSITIVE, UNICODE_STRING};
    use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_NORMAL;
    use windows_sys::Win32::System::IO::IO_STATUS_BLOCK;
    let wide = one_name(name)?;
    let bytes = u16::try_from(wide.len() * 2)
        .map_err(|_| std::io::Error::new(std::io::ErrorKind::InvalidInput, "name too long"))?;
    let (access, share, disposition, options) = at.asks();
    let object = UNICODE_STRING {
        Length: bytes,
        MaximumLength: bytes,
        Buffer: wide.as_ptr().cast_mut(),
    };
    let attributes = OBJECT_ATTRIBUTES {
        Length: size_of::<OBJECT_ATTRIBUTES>() as u32,
        RootDirectory: dir.as_raw_handle(),
        ObjectName: &object,
        Attributes: OBJ_CASE_INSENSITIVE,
        SecurityDescriptor: std::ptr::null(),
        SecurityQualityOfService: std::ptr::null(),
    };
    let mut handle = std::ptr::null_mut();
    let mut status = IO_STATUS_BLOCK::default();
    // SAFETY: every pointer is to a value owned here that outlives the
    // call: `object` (whose buffer, `wide`, has the `bytes` it says, and
    // is only read), `attributes` (whose root is the folder's handle,
    // valid while `dir` is borrowed, and stays std's), `status` and
    // `handle`, which the call fills; no allocation size and no extended
    // attributes (null, 0).
    let code = unsafe {
        NtCreateFile(
            &mut handle,
            access,
            &attributes,
            &mut status,
            std::ptr::null(),
            FILE_ATTRIBUTE_NORMAL,
            share,
            disposition,
            options,
            std::ptr::null(),
            0,
        )
    };
    answered(code)?;
    // SAFETY: a handle the call just opened, owned by nothing else: the
    // `File` closes it.
    Ok(unsafe { std::fs::File::from_raw_handle(handle) })
}

/// Off Windows: `openat` (`rustix`), in nomd-core.
#[cfg(not(windows))]
pub fn open_at(_: &std::fs::File, _: &std::ffi::OsStr, _: At) -> std::io::Result<std::fs::File> {
    Err(std::io::ErrorKind::Unsupported.into())
}

/// Gives `file`, open for deleting ([`At::NewFile`]), the name `name` in
/// the folder `dir`, if nothing has it (`AlreadyExists` otherwise):
/// `NtSetInformationFile` with `FileRenameInformation`, not replacing,
/// relative to the folder's handle (`SetFileInformationByHandle` refuses a
/// root folder). By the file's handle: the one renamed is that file,
/// wherever it is (#421). Off Windows, `Unsupported`.
#[cfg(windows)]
#[allow(unsafe_code)]
pub fn rename_at(
    file: &std::fs::File,
    dir: &std::fs::File,
    name: &std::ffi::OsStr,
) -> std::io::Result<()> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Wdk::Storage::FileSystem::{
        FILE_RENAME_INFORMATION, FileRenameInformation, NtSetInformationFile,
    };
    use windows_sys::Win32::System::IO::IO_STATUS_BLOCK;
    let wide = one_name(name)?;
    let bytes = wide.len() * 2;
    let head = std::mem::offset_of!(FILE_RENAME_INFORMATION, FileName);
    // The name follows the header: u64s, for the header's alignment (it
    // holds a handle).
    let size = head + bytes;
    let mut buf = vec![0u64; size.div_ceil(8)];
    let info = buf.as_mut_ptr().cast::<FILE_RENAME_INFORMATION>();
    let too_long = || std::io::Error::new(std::io::ErrorKind::InvalidInput, "name too long");
    let length = u32::try_from(bytes).map_err(|_| too_long())?;
    let size = u32::try_from(size).map_err(|_| too_long())?;
    // SAFETY: `buf` is zeroed (`ReplaceIfExists` false), aligned for the
    // header and at least `size` bytes long, room for the header and the
    // name after it; the writes stay inside it. The root is the folder's
    // handle, valid while `dir` is borrowed.
    unsafe {
        (*info).RootDirectory = dir.as_raw_handle();
        (*info).FileNameLength = length;
        std::ptr::copy_nonoverlapping(
            wide.as_ptr(),
            (&raw mut (*info).FileName).cast::<u16>(),
            wide.len(),
        );
    }
    let mut status = IO_STATUS_BLOCK::default();
    // SAFETY: the handle is the open file's, valid while `file` is
    // borrowed; the class names the struct in `buf`, of the size given,
    // which outlives the call, as `status`, which the call fills.
    let code = unsafe {
        NtSetInformationFile(
            file.as_raw_handle(),
            &mut status,
            info.cast(),
            size,
            FileRenameInformation,
        )
    };
    answered(code)
}

/// Off Windows: `renameat2` with `RENAME_NOREPLACE` (`rustix`), in
/// nomd-core.
#[cfg(not(windows))]
pub fn rename_at(_: &std::fs::File, _: &std::fs::File, _: &std::ffi::OsStr) -> std::io::Result<()> {
    Err(std::io::ErrorKind::Unsupported.into())
}

/// Deletes `file`, open for deleting ([`At::NewFile`], [`At::NewFolder`],
/// [`At::FileToDelete`]), by its handle: that file, wherever it is, never
/// what another process put at its name (#421), a read-only one too, as
/// std's `remove_file`. Its name goes at once where the file system
/// can (POSIX semantics), or else when the last handle to it closes. A
/// folder only when empty (`DirectoryNotEmpty`). Off Windows,
/// `Unsupported`.
#[cfg(windows)]
#[allow(unsafe_code)]
pub fn delete(file: &std::fs::File) -> std::io::Result<()> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Foundation::{
        ERROR_INVALID_FUNCTION, ERROR_INVALID_PARAMETER, ERROR_NOT_SUPPORTED,
    };
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_DISPOSITION_FLAG_DELETE, FILE_DISPOSITION_FLAG_IGNORE_READONLY_ATTRIBUTE,
        FILE_DISPOSITION_FLAG_POSIX_SEMANTICS, FILE_DISPOSITION_INFO, FILE_DISPOSITION_INFO_EX,
        FileDispositionInfo, FileDispositionInfoEx, SetFileInformationByHandle,
    };
    let handle = file.as_raw_handle();
    let posix = FILE_DISPOSITION_INFO_EX {
        Flags: FILE_DISPOSITION_FLAG_DELETE
            | FILE_DISPOSITION_FLAG_POSIX_SEMANTICS
            | FILE_DISPOSITION_FLAG_IGNORE_READONLY_ATTRIBUTE,
    };
    // SAFETY: the handle is the open file's, valid while `file` is
    // borrowed; the class names the struct passed, of the size given,
    // owned here.
    let done = unsafe {
        SetFileInformationByHandle(
            handle,
            FileDispositionInfoEx,
            (&raw const posix).cast(),
            size_of::<FILE_DISPOSITION_INFO_EX>() as u32,
        )
    };
    if done != 0 {
        return Ok(());
    }
    let e = std::io::Error::last_os_error();
    let older = [
        ERROR_INVALID_PARAMETER,
        ERROR_INVALID_FUNCTION,
        ERROR_NOT_SUPPORTED,
    ];
    if !e
        .raw_os_error()
        .is_some_and(|c| older.iter().any(|o| *o as i32 == c))
    {
        return Err(e);
    }
    // A file system, or a Windows, without POSIX semantics.
    let old = FILE_DISPOSITION_INFO { DeleteFile: true };
    // SAFETY: as above.
    let done = unsafe {
        SetFileInformationByHandle(
            handle,
            FileDispositionInfo,
            (&raw const old).cast(),
            size_of::<FILE_DISPOSITION_INFO>() as u32,
        )
    };
    if done == 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

/// Off Windows: `unlinkat` (`rustix`), in nomd-core.
#[cfg(not(windows))]
pub fn delete(_: &std::fs::File) -> std::io::Result<()> {
    Err(std::io::ErrorKind::Unsupported.into())
}

//! Minimal hand-written Win32 bindings.
//!
//! Only the handful of APIs this application needs are declared here. Every raw
//! `unsafe extern "system"` declaration is wrapped by a safe helper that turns
//! Win32 failure codes into `anyhow` errors, so the rest of the crate contains
//! no `unsafe` code at all.
//!
//! The declarations follow the Windows SDK ABI: `#[repr(C)]` structs mirror the
//! documented layouts, and `#[link_name]` pins each function to its exported
//! symbol. `kernel32` and `shell32` are linked explicitly, which lets the crate
//! drop its `windows-sys` dependency.

use std::ffi::{OsString, c_void};
use std::io;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, anyhow};

pub type Handle = *mut c_void;
type Bool = i32;

/// `MAX_PATH` as defined by the Windows SDK.
pub const MAX_PATH: usize = 260;
/// The invalid handle value returned by the find APIs.
pub const INVALID_HANDLE_VALUE: Handle = -1isize as Handle;

pub const FILE_ATTRIBUTE_DIRECTORY: u32 = 0x0010;

pub const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;

const FIND_EX_INFO_BASIC: u32 = 1;
const FIND_EX_SEARCH_NAME_MATCH: u32 = 0;
const FIND_FIRST_EX_LARGE_FETCH: u32 = 2;
const ERROR_NO_MORE_FILES: i32 = 18;

pub const DRIVE_NO_ROOT_DIR: u32 = 1;

pub const DRIVE_REMOTE: u32 = 4;

const SW_SHOWNORMAL: i32 = 1;
const SEE_MASK_NOASYNC: u32 = 0x0000_0100;

const FO_DELETE: u32 = 3;
const FOF_SILENT: u16 = 0x0004;
const FOF_NOCONFIRMATION: u16 = 0x0010;
const FOF_ALLOWUNDO: u16 = 0x0040;
const FOF_NOERRORUI: u16 = 0x0400;

/// `FILETIME`: 100-nanosecond intervals since 1601-01-01 UTC.
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct FileTime {
    pub low: u32,
    pub high: u32,
}

/// `WIN32_FIND_DATAW`, the result buffer for `FindFirstFileExW`.
#[repr(C)]
pub struct Win32FindDataW {
    pub file_attributes: u32,
    pub creation_time: FileTime,
    pub last_access_time: FileTime,
    pub last_write_time: FileTime,
    pub file_size_high: u32,
    pub file_size_low: u32,
    pub reserved0: u32,
    pub reserved1: u32,
    pub file_name: [u16; MAX_PATH],
    pub alternate_file_name: [u16; 14],
}

impl Win32FindDataW {
    fn zeroed() -> Self {
        // SAFETY: every field is a plain integer or an array of integers, so an
        // all-zero bit pattern is a valid `WIN32_FIND_DATAW`.
        unsafe { std::mem::zeroed() }
    }
}

/// `SHFILEOPSTRUCTW`, used by `SHFileOperationW`.
#[repr(C)]
struct ShFileOpStructW {
    hwnd: *mut c_void,
    w_func: u32,
    p_from: *const u16,
    p_to: *const u16,
    flags: u16,
    any_operations_aborted: Bool,
    name_mappings: *mut c_void,
    progress_title: *const u16,
}

impl ShFileOpStructW {
    fn zeroed() -> Self {
        // SAFETY: the struct contains only integers and nullable pointers, so an
        // all-zero bit pattern is valid.
        unsafe { std::mem::zeroed() }
    }
}

/// `SHELLEXECUTEINFOW`, used by `ShellExecuteExW`.
#[repr(C)]
struct ShellExecuteInfoW {
    cb_size: u32,
    f_mask: u32,
    hwnd: *mut c_void,
    verb: *const u16,
    file: *const u16,
    parameters: *const u16,
    directory: *const u16,
    show: i32,
    instance: Handle,
    id_list: *mut c_void,
    class: *const u16,
    hkey_class: Handle,
    hot_key: u32,
    icon: Handle,
    process: Handle,
}

impl ShellExecuteInfoW {
    fn zeroed() -> Self {
        // SAFETY: the struct contains only integers and nullable pointers, so an
        // all-zero bit pattern is valid.
        unsafe { std::mem::zeroed() }
    }
}

#[link(name = "kernel32")]
unsafe extern "system" {
    #[link_name = "FindFirstFileExW"]
    fn raw_find_first_file_ex_w(
        file_name: *const u16,
        info_level: u32,
        find_data: *mut Win32FindDataW,
        search_op: u32,
        search_filter: *const c_void,
        flags: u32,
    ) -> Handle;

    #[link_name = "FindNextFileW"]
    fn raw_find_next_file_w(
        handle: Handle,
        find_data: *mut Win32FindDataW,
    ) -> Bool;

    #[link_name = "FindClose"]
    fn raw_find_close(handle: Handle) -> Bool;

    #[link_name = "GetDiskFreeSpaceExW"]
    fn raw_get_disk_free_space_ex_w(
        directory_name: *const u16,
        free_bytes_available: *mut u64,
        total_number_of_bytes: *mut u64,
        total_number_of_free_bytes: *mut u64,
    ) -> Bool;

    #[link_name = "GetDriveTypeW"]
    fn raw_get_drive_type_w(root_path_name: *const u16) -> u32;

    #[link_name = "GetLogicalDrives"]
    fn raw_get_logical_drives() -> u32;

    #[link_name = "FileTimeToLocalFileTime"]
    fn raw_file_time_to_local_file_time(
        file_time: *const FileTime,
        local_file_time: *mut FileTime,
    ) -> Bool;
}

#[link(name = "shell32")]
unsafe extern "system" {
    #[link_name = "SHFileOperationW"]
    fn raw_sh_file_operation_w(op: *mut ShFileOpStructW) -> i32;

    #[link_name = "ShellExecuteExW"]
    fn raw_shell_execute_ex_w(info: *mut ShellExecuteInfoW) -> Bool;
}

/// Convert a path to a NUL-terminated UTF-16 buffer.
pub fn to_wide(path: &Path) -> Vec<u16> {
    path.as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}

fn to_wide_str(text: &str) -> Vec<u16> {
    text.encode_utf16()
        .chain(std::iter::once(0))
        .collect()
}

/// Build a `\\?\`-prefixed, NUL-terminated `dir\*` search pattern.
fn search_pattern(dir: &Path) -> Vec<u16> {
    let mut wide: Vec<u16> = dir.as_os_str().encode_wide().collect();
    for unit in &mut wide {
        if *unit == u16::from(b'/') {
            *unit = u16::from(b'\\');
        }
    }

    let verbatim = [
        u16::from(b'\\'),
        u16::from(b'\\'),
        u16::from(b'?'),
        u16::from(b'\\'),
    ];
    if !wide.starts_with(&verbatim) {
        let mut prefixed = Vec::with_capacity(wide.len() + 8);
        if wide.len() >= 2
            && wide[0] == u16::from(b'\\')
            && wide[1] == u16::from(b'\\')
        {
            // `\\server\share` becomes `\\?\UNC\server\share`.
            prefixed.extend_from_slice(&[
                u16::from(b'\\'),
                u16::from(b'\\'),
                u16::from(b'?'),
                u16::from(b'\\'),
                u16::from(b'U'),
                u16::from(b'N'),
                u16::from(b'C'),
                u16::from(b'\\'),
            ]);
            prefixed.extend_from_slice(&wide[2..]);
        } else {
            prefixed.extend_from_slice(&verbatim);
            prefixed.extend_from_slice(&wide);
        }
        wide = prefixed;
    }

    if !wide.ends_with(&[u16::from(b'\\')]) {
        wide.push(u16::from(b'\\'));
    }
    wide.push(u16::from(b'*'));
    wide.push(0);
    wide
}

/// A single directory entry returned by [`DirReader`].
pub struct FindEntry {
    pub name: OsString,
    pub is_dir: bool,
    pub is_reparse: bool,
    pub reparse_tag: u32,
    pub size: u64,
    pub modified: Option<SystemTime>,
}

impl FindEntry {
    fn from_find(data: &Win32FindDataW) -> Option<FindEntry> {
        let len = data
            .file_name
            .iter()
            .position(|&unit| unit == 0)
            .unwrap_or(data.file_name.len());
        if len == 0 {
            return None;
        }
        // Skip the "." and ".." entries.
        let dot = u16::from(b'.');
        if (len == 1 && data.file_name[0] == dot)
            || (len == 2
                && data.file_name[0] == dot
                && data.file_name[1] == dot)
        {
            return None;
        }

        let is_dir =
            data.file_attributes & FILE_ATTRIBUTE_DIRECTORY != 0;
        let size = ((data.file_size_high as u64) << 32)
            | data.file_size_low as u64;
        Some(FindEntry {
            name: OsString::from_wide(&data.file_name[..len]),
            is_dir,
            is_reparse: data.file_attributes
                & FILE_ATTRIBUTE_REPARSE_POINT
                != 0,
            reparse_tag: data.reserved0,
            size: if is_dir { 0 } else { size },
            modified: filetime_to_systemtime(data.last_write_time),
        })
    }
}

/// A safe, RAII wrapper around a `FindFirstFileExW` enumeration.
pub struct DirReader {
    handle: Handle,
    data: Win32FindDataW,
    first: bool,
}

impl DirReader {
    /// Open `dir` for enumeration. The large-fetch flag is retried without it
    /// for filesystems that reject it.
    pub fn open(dir: &Path) -> io::Result<DirReader> {
        let pattern = search_pattern(dir);
        let mut data = Win32FindDataW::zeroed();
        // SAFETY: `pattern` is NUL-terminated and `data` is a valid out pointer.
        let mut handle = unsafe {
            raw_find_first_file_ex_w(
                pattern.as_ptr(),
                FIND_EX_INFO_BASIC,
                &mut data,
                FIND_EX_SEARCH_NAME_MATCH,
                std::ptr::null(),
                FIND_FIRST_EX_LARGE_FETCH,
            )
        };
        if handle == INVALID_HANDLE_VALUE {
            // SAFETY: identical to the call above.
            handle = unsafe {
                raw_find_first_file_ex_w(
                    pattern.as_ptr(),
                    FIND_EX_INFO_BASIC,
                    &mut data,
                    FIND_EX_SEARCH_NAME_MATCH,
                    std::ptr::null(),
                    0,
                )
            };
            if handle == INVALID_HANDLE_VALUE {
                return Err(io::Error::last_os_error());
            }
        }
        Ok(DirReader {
            handle,
            data,
            first: true,
        })
    }

    /// Return the next entry, skipping the "." and ".." pseudo entries.
    pub fn next(&mut self) -> io::Result<Option<FindEntry>> {
        loop {
            if self.first {
                self.first = false;
            } else {
                // SAFETY: `self.handle` is a live find handle and `self.data` is
                // a valid out pointer.
                let ok = unsafe {
                    raw_find_next_file_w(self.handle, &mut self.data)
                };
                if ok == 0 {
                    let err = io::Error::last_os_error();
                    if err.raw_os_error()
                        == Some(ERROR_NO_MORE_FILES)
                    {
                        return Ok(None);
                    }
                    return Err(err);
                }
            }
            if let Some(entry) = FindEntry::from_find(&self.data) {
                return Ok(Some(entry));
            }
        }
    }
}

impl Drop for DirReader {
    fn drop(&mut self) {
        // SAFETY: the handle is owned by this reader and is closed exactly once.
        unsafe { raw_find_close(self.handle) };
    }
}

/// Convert a `FILETIME` to a `SystemTime`, returning `None` for the zero value.
pub fn filetime_to_systemtime(ft: FileTime) -> Option<SystemTime> {
    let ticks = ((ft.high as u64) << 32) | ft.low as u64;
    if ticks == 0 {
        return None;
    }

    const UNIX_EPOCH_AS_FILETIME: u64 = 116_444_736_000_000_000;
    let delta = ticks as i128 - UNIX_EPOCH_AS_FILETIME as i128;
    if delta >= 0 {
        Some(
            UNIX_EPOCH
                + Duration::new(
                    (delta / 10_000_000) as u64,
                    ((delta % 10_000_000) * 100) as u32,
                ),
        )
    } else {
        let delta = -delta;
        UNIX_EPOCH.checked_sub(Duration::new(
            (delta / 10_000_000) as u64,
            ((delta % 10_000_000) * 100) as u32,
        ))
    }
}

/// Total and available bytes on the volume containing `path`.
pub fn volume_space(path: &Path) -> Result<(u64, u64)> {
    let wide = to_wide(path);
    let mut available = 0u64;
    let mut total = 0u64;
    let mut total_free = 0u64;
    // SAFETY: `wide` is NUL-terminated and the three out pointers are valid.
    let ok = unsafe {
        raw_get_disk_free_space_ex_w(
            wide.as_ptr(),
            &mut available,
            &mut total,
            &mut total_free,
        )
    };
    if ok == 0 {
        Err(io::Error::last_os_error()).with_context(|| {
            format!(
                "GetDiskFreeSpaceExW failed for {}",
                path.display()
            )
        })
    } else {
        Ok((total, available))
    }
}

/// The `DRIVE_*` type of a root path such as `C:\`.
pub fn drive_type(root: &Path) -> u32 {
    let wide = to_wide(root);
    // SAFETY: `wide` is NUL-terminated.
    unsafe { raw_get_drive_type_w(wide.as_ptr()) }
}

/// The bitmask of currently mounted drive letters.
pub fn logical_drives() -> Result<u32> {
    // SAFETY: the function takes no arguments and has no preconditions.
    let mask = unsafe { raw_get_logical_drives() };
    if mask == 0 {
        Err(io::Error::last_os_error())
            .context("GetLogicalDrives failed")
    } else {
        Ok(mask)
    }
}

/// Convert a UTC `FILETIME` to local time.
pub fn to_local_filetime(utc: FileTime) -> Result<FileTime> {
    let mut local = FileTime::default();
    // SAFETY: both pointers are valid for the duration of the call.
    let ok = unsafe {
        raw_file_time_to_local_file_time(&utc, &mut local)
    };
    if ok == 0 {
        Err(io::Error::last_os_error())
            .context("FileTimeToLocalFileTime failed")
    } else {
        Ok(local)
    }
}

/// Open a file, folder or the Properties dialog with `ShellExecuteExW`.
pub fn shell_execute(
    verb: &str,
    file: &str,
    params: Option<&str>,
) -> Result<()> {
    let verb_wide = to_wide_str(verb);
    let file_wide = to_wide_str(file);
    let params_wide = params.map(to_wide_str);

    let mut info = ShellExecuteInfoW::zeroed();
    info.cb_size = std::mem::size_of::<ShellExecuteInfoW>() as u32;
    info.f_mask = SEE_MASK_NOASYNC;
    info.verb = verb_wide.as_ptr();
    info.file = file_wide.as_ptr();
    info.parameters = params_wide
        .as_ref()
        .map_or(std::ptr::null(), |value| value.as_ptr());
    info.show = SW_SHOWNORMAL;

    // SAFETY: `info` is fully initialized, its string pointers are
    // NUL-terminated, and the wide buffers stay alive for the call.
    let ok = unsafe { raw_shell_execute_ex_w(&mut info) };
    if ok == 0 {
        Err(io::Error::last_os_error()).with_context(|| {
            format!("ShellExecuteExW failed for {file}")
        })
    } else {
        Ok(())
    }
}

/// Move a single path to the Recycle Bin with undo support.
pub fn recycle_to_bin(path: &Path) -> Result<()> {
    let mut from = to_wide(path);
    from.push(0); // `pFrom` is a double-NUL-terminated list.

    let mut op = ShFileOpStructW::zeroed();
    op.w_func = FO_DELETE;
    op.p_from = from.as_ptr();
    op.flags = FOF_ALLOWUNDO
        | FOF_NOCONFIRMATION
        | FOF_NOERRORUI
        | FOF_SILENT;

    // SAFETY: `op` points at a valid, double-NUL-terminated wide string and
    // matches the layout of `SHFILEOPSTRUCTW`.
    let code = unsafe { raw_sh_file_operation_w(&mut op) };
    if code != 0 {
        return Err(anyhow!(
            "SHFileOperationW failed with code {code}"
        ));
    }
    if op.any_operations_aborted != 0 {
        return Err(anyhow!("Recycle cancelled."));
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Linker shims for FLTK's Winsock plumbing
// ---------------------------------------------------------------------------
//
// FLTK's Windows driver (`Fl_win32.cxx`) always compiles its `Fl::add_fd`
// socket support and links `ws2_32.lib`, which leaves `WS2_32.dll` in the
// import table. `nfds` is zero unless `Fl::add_fd` is called, and neither FLTK
// nor this application ever does, so `select` and `__WSAFDIsSet` are never
// executed. Defining them locally stops the linker from pulling in the Winsock
// import library; the signatures match the Winsock ABI in case that ever
// changes.

#[allow(dead_code)]
#[repr(C)]
struct FdSet {
    fd_count: u32,
    fd_array: [usize; 64],
}

#[allow(dead_code)]
#[repr(C)]
struct TimeVal {
    tv_sec: i32,
    tv_usec: i32,
}

unsafe extern "system" fn select_no_sockets(
    _nfds: i32,
    _readfds: *mut FdSet,
    _writefds: *mut FdSet,
    _exceptfds: *mut FdSet,
    _timeout: *const TimeVal,
) -> i32 {
    0
}

#[allow(dead_code)]
#[unsafe(no_mangle)]
static __imp_select: unsafe extern "system" fn(
    i32,
    *mut FdSet,
    *mut FdSet,
    *mut FdSet,
    *const TimeVal,
) -> i32 = select_no_sockets;

#[allow(dead_code, non_snake_case)]
#[unsafe(no_mangle)]
unsafe extern "system" fn __WSAFDIsSet(
    _fd: usize,
    _set: *mut FdSet,
) -> i32 {
    0
}

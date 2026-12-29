// SPDX-License-Identifier: GPL-2.0
//! WinFsp's DLL, found by the registry entry of its installer and loaded from there.

use crate::layout::{DirInfo, FileSystem, Interface, Status, VolumeParams};
use std::ffi::{CStr, OsString, c_void};
use std::fmt;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};
use windows_sys::Win32::Foundation::{ERROR_SUCCESS, HMODULE};
use windows_sys::Win32::System::LibraryLoader::{
    GetProcAddress, LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW,
};
use windows_sys::Win32::System::Registry::{
    HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ, RRF_SUBKEY_WOW6432KEY, RegGetValueW,
};
use windows_sys::w;

/// Why there is no drive.
#[derive(Debug)]
pub enum Error {
    NotInstalled,
    /// Its DLL at this path is not to be used, for this reason.
    NotLoaded(PathBuf, String),
    /// WinFsp refused the volume.
    NoVolume(Status),
    /// The drive letter is taken.
    LetterInUse,
    /// Windows refused the drive letter.
    NoLetter(Status),
    /// Windows gave no thread or no memory for it.
    NotStarted(Status),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::NotInstalled => f.write_str(
                "WinFsp is not installed. A drive needs it: get its installer from \
                 https://winfsp.dev/rel/, run it, and try again.",
            ),
            Error::NotLoaded(path, why) => write!(
                f,
                "WinFsp is installed, but {} cannot be used ({why}). Installing WinFsp again, \
                 version 2.0 or newer, may help: https://winfsp.dev/rel/",
                path.display()
            ),
            Error::NoVolume(why) => write!(
                f,
                "WinFsp did not make the drive (status {why}). If it was installed just now, \
                 restart Windows and try again."
            ),
            Error::LetterInUse => {
                f.write_str("This drive letter is in use already. Choose another one.")
            }
            Error::NoLetter(why) => write!(
                f,
                "Windows did not give the drive its letter (status {why}). Try another one."
            ),
            Error::NotStarted(why) => write!(f, "WinFsp did not start the drive (status {why})."),
        }
    }
}

impl std::error::Error for Error {}

type Create = unsafe extern "C" fn(
    device: *const u16,
    params: *const VolumeParams,
    interface: *const Interface,
    fs: *mut *mut FileSystem,
) -> Status;
type SetMountPoint = unsafe extern "C" fn(fs: *mut FileSystem, point: *const u16) -> Status;
type Start = unsafe extern "C" fn(fs: *mut FileSystem, threads: u32) -> Status;
type End = unsafe extern "C" fn(fs: *mut FileSystem);
pub type AddDirInfo = unsafe extern "C" fn(
    entry: *const DirInfo,
    buffer: *mut c_void,
    len: u32,
    used: *mut u32,
) -> u8;

/// The functions of the DLL that are used. It stays loaded until the process ends.
#[derive(Clone, Copy)]
pub struct Dll {
    pub create: Create,
    pub set_mount_point: SetMountPoint,
    pub start: Start,
    pub stop: End,
    pub delete: End,
    pub add_dir_info: AddDirInfo,
}

impl Dll {
    pub fn load() -> Result<Dll, Error> {
        #[cfg(feature = "stand-in")]
        if let Some(dll) = crate::stand_in::dll() {
            return Ok(dll);
        }
        let path = installed_at()
            .ok_or(Error::NotInstalled)?
            .join("bin")
            .join("winfsp-x64.dll");
        let no = |why: String| Error::NotLoaded(path.clone(), why);
        if !path.is_absolute() {
            return Err(no("its path in the registry is not a whole one".into()));
        }
        let module = open(&path).map_err(|e| no(e.to_string()))?;
        let find = |name: &CStr| {
            // SAFETY: the module was loaded and is never unloaded; the name ends in a zero.
            let found = unsafe { GetProcAddress(module, name.as_ptr().cast()) };
            found.ok_or_else(|| no(format!("it has no {}", name.to_string_lossy())))
        };
        let create = find(c"FspFileSystemCreate")?;
        let set_mount_point = find(c"FspFileSystemSetMountPoint")?;
        let start = find(c"FspFileSystemStartDispatcher")?;
        let stop = find(c"FspFileSystemStopDispatcher")?;
        let delete = find(c"FspFileSystemDelete")?;
        let add_dir_info = find(c"FspFileSystemAddDirInfo")?;
        type Any = unsafe extern "system" fn() -> isize;
        // SAFETY: these are the types that WinFsp documents for the functions of these names.
        unsafe {
            Ok(Dll {
                create: std::mem::transmute::<Any, Create>(create),
                set_mount_point: std::mem::transmute::<Any, SetMountPoint>(set_mount_point),
                start: std::mem::transmute::<Any, Start>(start),
                stop: std::mem::transmute::<Any, End>(stop),
                delete: std::mem::transmute::<Any, End>(delete),
                add_dir_info: std::mem::transmute::<Any, AddDirInfo>(add_dir_info),
            })
        }
    }
}

/// The DLL at @path, and what it needs only from beside it and from Windows' own folder.
fn open(path: &Path) -> std::io::Result<HMODULE> {
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    let from = LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_SYSTEM32;
    // SAFETY: a path that ends in a zero, and no file handle, as it has to be.
    let module = unsafe { LoadLibraryExW(wide.as_ptr(), std::ptr::null_mut(), from) };
    if module.is_null() {
        return Err(std::io::Error::last_os_error());
    }
    Ok(module)
}

/// The folder WinFsp was installed to. Its installer writes to the 32-bit part of the
/// registry.
fn installed_at() -> Option<PathBuf> {
    let mut dir = [0u16; 1024];
    let mut bytes = size_of_val(&dir) as u32;
    // SAFETY: the names end in a zero, and `bytes` is the size of `dir`.
    let read = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            w!("SOFTWARE\\WinFsp"),
            w!("InstallDir"),
            RRF_RT_REG_SZ | RRF_SUBKEY_WOW6432KEY,
            std::ptr::null_mut(),
            dir.as_mut_ptr().cast(),
            &mut bytes,
        )
    };
    let dir = dir.split(|&c| c == 0).next()?;
    (read == ERROR_SUCCESS && !dir.is_empty()).then(|| OsString::from_wide(dir).into())
}

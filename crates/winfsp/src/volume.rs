// SPDX-License-Identifier: GPL-2.0
//! A drive while it is there, and the functions that WinFsp calls for it.

use crate::Answers;
use crate::layout::{
    Context, DirInfo, FileInfo, Fs, Interface, MAX_NAME, Name, Status, VolumeInfo, VolumeParams,
    flags,
};
use crate::load::{AddDirInfo, Dll, Error};
use std::ffi::c_void;
use std::panic::{AssertUnwindSafe, catch_unwind};
use windows_sys::Win32::Foundation::LocalFree;
use windows_sys::Win32::Security::Authorization::{
    ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
};
use windows_sys::w;

/// Also what a file's allocation is a multiple of.
const SECTOR: u16 = 4096;

/// A read-only drive. It ends when this is dropped, which waits for the answers that are
/// still to come.
pub struct Volume {
    dll: Dll,
    fs: Fs,
    /// From a box, and freed when `fs` is gone. No reference: WinFsp's threads have it too.
    state: *mut State,
}

struct State {
    answers: Box<dyn Answers>,
    total: u64,
    label: Vec<u16>,
    /// Who may do what with every file, in Windows' own form.
    security: Vec<u8>,
    add_dir_info: AddDirInfo,
}

static INTERFACE: Interface = Interface {
    volume_info: Some(volume_info),
    set_label: Some(refused),
    security_by_name: Some(security_by_name),
    create: Some(refused),
    open: Some(open),
    overwrite: Some(refused),
    cleanup: None,
    close: Some(close),
    read: Some(read),
    write: Some(refused),
    flush: None,
    file_info: Some(file_info),
    set_basic_info: Some(refused),
    set_file_size: Some(refused),
    can_delete: Some(refused),
    rename: Some(refused),
    security: Some(security),
    set_security: Some(refused),
    read_directory: Some(read_directory),
    resolve_reparse_points: None,
    reparse_point: None,
    set_reparse_point: Some(refused),
    delete_reparse_point: Some(refused),
    stream_info: None,
    dir_info_by_name: None,
    control: None,
    set_delete: Some(refused),
    create_ex: Some(refused),
    overwrite_ex: Some(refused),
    ea: None,
    set_ea: Some(refused),
    obsolete: None,
    dispatcher_stopped: Some(stopped),
    reserved: [None; 31],
};

impl Volume {
    /// The drive @letter, called @label, of @total bytes, all in use, with the number
    /// @serial. What is in it is @answers' to say.
    pub fn mount(
        letter: char,
        label: &str,
        total: u64,
        serial: u32,
        answers: impl Answers + 'static,
    ) -> Result<Volume, Error> {
        let dll = Dll::load()?;
        let state = Box::new(State {
            answers: Box::new(answers),
            total,
            label: label.encode_utf16().take(32).collect(),
            security: everybody_reads().map_err(|_| Error::NotStarted(Status::INTERNAL_ERROR))?,
            add_dir_info: dll.add_dir_info,
        });
        let params = params(serial);
        let mut fs: Fs = std::ptr::null_mut();
        // SAFETY: the name ends in a zero, the structures are WinFsp's, and the interface
        // lives as long as the program.
        let made = unsafe {
            (dll.create)(
                w!("WinFsp.Disk"),
                &raw const params,
                &raw const INTERFACE,
                &raw mut fs,
            )
        };
        if made.is_error() || fs.is_null() {
            return Err(Error::NoVolume(made));
        }
        // from here on dropping it cleans up
        let volume = Volume {
            dll,
            fs,
            state: Box::into_raw(state),
        };
        // SAFETY: WinFsp has made it, leaves this field to us, and asks nothing before the
        // start below. What it points to is there until the Volume is dropped.
        unsafe { (*fs).context = volume.state.cast() };
        let point: Vec<u16> = format!("{letter}:\0").encode_utf16().collect();
        // SAFETY: `fs` is WinFsp's, and the name ends in a zero.
        match unsafe { (dll.set_mount_point)(fs, point.as_ptr()) } {
            Status::NAME_COLLISION => return Err(Error::LetterInUse),
            s if s.is_error() => return Err(Error::NoLetter(s)),
            _ => {}
        }
        // SAFETY: as above; 0 leaves the number of threads to WinFsp.
        match unsafe { (dll.start)(fs, 0) } {
            s if s.is_error() => Err(Error::NotStarted(s)),
            _ => Ok(volume),
        }
    }
}

impl Drop for Volume {
    fn drop(&mut self) {
        // SAFETY: `fs` is WinFsp's until delete(). After stop(), which does nothing if it
        // was not started, no function of the interface runs any more, so that nobody has
        // the state, which came from a box.
        unsafe {
            (self.dll.stop)(self.fs);
            (self.dll.delete)(self.fs);
            drop(Box::from_raw(self.state));
        }
    }
}

fn params(serial_number: u32) -> VolumeParams {
    let mut filesystem = [0; 16];
    for (to, from) in filesystem.iter_mut().zip("bcachefs".encode_utf16()) {
        *to = from;
    }
    VolumeParams {
        version: size_of::<VolumeParams>() as u16,
        sector_size: SECTOR,
        sectors_per_unit: 1,
        max_name: MAX_NAME as u16,
        creation_time: 0,
        serial_number,
        transact_timeout: 0,
        irp_timeout: 0,
        irp_capacity: 0,
        // nothing changes in it; without this Windows would not keep data in memory
        info_timeout: u32::MAX,
        flags: flags::CASE_PRESERVED
            | flags::UNICODE
            | flags::READ_ONLY
            | flags::CLEANUP_IF_MODIFIED
            | flags::CONTEXT_OF_OPENING,
        prefix: [0; 192],
        filesystem,
        more: [0; 12],
    }
}

/// That everybody may read and list, and nobody more.
fn everybody_reads() -> std::io::Result<Vec<u8>> {
    let mut made: *mut c_void = std::ptr::null_mut();
    let mut len = 0;
    // SAFETY: the text ends in a zero; the function allocates what `made` points to.
    let ok = unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            w!("O:BAG:BAD:P(A;;FRFX;;;WD)"),
            SDDL_REVISION_1,
            &raw mut made,
            &raw mut len,
        )
    };
    if ok == 0 {
        return Err(std::io::Error::last_os_error());
    }
    // SAFETY: `len` bytes that are there until they are given back, once.
    unsafe {
        let bytes = std::slice::from_raw_parts(made.cast::<u8>(), len as usize).to_vec();
        LocalFree(made);
        Ok(bytes)
    }
}

/// What @answer gives for the volume @fs. A panic must not get into WinFsp's code.
///
/// # Safety
/// @fs is what WinFsp calls a function of INTERFACE with.
unsafe fn ask(fs: Fs, answer: impl FnOnce(&State) -> Result<(), Status>) -> Status {
    // SAFETY: mount() has set it before any call, to what lives until after the last one.
    let state = unsafe { &*(*fs).context.cast::<State>() };
    match catch_unwind(AssertUnwindSafe(|| answer(state))) {
        Ok(Ok(())) => Status::SUCCESS,
        Ok(Err(why)) => why,
        Err(_) => Status::INTERNAL_ERROR,
    }
}

/// The units of @name before its zero; None if there is no name.
///
/// # Safety
/// @name is null, or ends in a zero and stays as it is for as long as the result is used.
unsafe fn units<'a>(name: Name) -> Option<&'a [u16]> {
    if name.is_null() {
        return None;
    }
    let mut len = 0;
    // SAFETY: no unit after the zero is looked at.
    unsafe {
        while *name.add(len) != 0 {
            len += 1;
        }
        Some(std::slice::from_raw_parts(name, len))
    }
}

/// What is asked to change something.
extern "C" fn refused() -> Status {
    Status::WRITE_PROTECTED
}

// SAFETY, for every function from here on: WinFsp calls them, with the volume they were
// given for, names that end in a zero, and pointers to what they are to fill in, which is as
// large as it says.

unsafe extern "C" fn volume_info(fs: Fs, info: *mut VolumeInfo) -> Status {
    let answer = |state: &State| {
        let mut label = [0; 32];
        label[..state.label.len()].copy_from_slice(&state.label);
        let new = VolumeInfo {
            total: state.total,
            free: 0,
            label_len: (2 * state.label.len()) as u16,
            label,
        };
        // SAFETY: see above.
        unsafe { info.write(new) };
        Ok(())
    };
    // SAFETY: see above.
    unsafe { ask(fs, answer) }
}

/// The security descriptor to @to, which has room for *@len bytes; *@len becomes its size.
///
/// # Safety
/// As for the functions that WinFsp calls; both pointers may be null.
unsafe fn give_security(state: &State, to: *mut c_void, len: *mut usize) -> Result<(), Status> {
    if len.is_null() {
        return Ok(());
    }
    let bytes = &state.security;
    // SAFETY: the caller's; no more is written than there is room for.
    unsafe {
        let room = len.replace(bytes.len());
        if room < bytes.len() {
            return Err(Status::BUFFER_OVERFLOW);
        }
        if !to.is_null() {
            bytes
                .as_ptr()
                .copy_to_nonoverlapping(to.cast(), bytes.len());
        }
    }
    Ok(())
}

unsafe extern "C" fn security_by_name(
    fs: Fs,
    name: Name,
    attributes: *mut u32,
    to: *mut c_void,
    len: *mut usize,
) -> Status {
    let answer = |state: &State| {
        // SAFETY: see above.
        let name = unsafe { units(name) }.unwrap_or_default();
        let found = state.answers.attributes(name)?;
        // SAFETY: see above; it may be null.
        unsafe {
            if !attributes.is_null() {
                attributes.write(found);
            }
            give_security(state, to, len)
        }
    };
    // SAFETY: see above.
    unsafe { ask(fs, answer) }
}

unsafe extern "C" fn security(fs: Fs, _: Context, to: *mut c_void, len: *mut usize) -> Status {
    // SAFETY: see above.
    unsafe { ask(fs, |state| give_security(state, to, len)) }
}

unsafe extern "C" fn open(
    fs: Fs,
    name: Name,
    _options: u32,
    _access: u32,
    file: *mut Context,
    info: *mut FileInfo,
) -> Status {
    let answer = |state: &State| {
        // SAFETY: see above.
        let name = unsafe { units(name) }.unwrap_or_default();
        let (opened, about) = state.answers.open(name)?;
        // SAFETY: see above. The context is a number, never used as a pointer.
        unsafe {
            file.write(std::ptr::without_provenance_mut(opened as usize));
            info.write(about);
        }
        Ok(())
    };
    // SAFETY: see above.
    unsafe { ask(fs, answer) }
}

unsafe extern "C" fn close(fs: Fs, file: Context) {
    let answer = |state: &State| {
        state.answers.close(file.addr() as u64);
        Ok(())
    };
    // SAFETY: see above.
    unsafe { ask(fs, answer) };
}

unsafe extern "C" fn file_info(fs: Fs, file: Context, info: *mut FileInfo) -> Status {
    let answer = |state: &State| {
        let about = state.answers.info(file.addr() as u64)?;
        // SAFETY: see above.
        unsafe { info.write(about) };
        Ok(())
    };
    // SAFETY: see above.
    unsafe { ask(fs, answer) }
}

unsafe extern "C" fn read(
    fs: Fs,
    file: Context,
    to: *mut c_void,
    at: u64,
    len: u32,
    done: *mut u32,
) -> Status {
    let answer = |state: &State| {
        let data = state.answers.read(file.addr() as u64, at, len)?;
        let n = data.len().min(len as usize);
        // SAFETY: see above; `to` has room for `len` bytes.
        unsafe {
            data.as_ptr().copy_to_nonoverlapping(to.cast(), n);
            done.write(n as u32);
        }
        Ok(())
    };
    // SAFETY: see above.
    unsafe { ask(fs, answer) }
}

/// An entry as add_dir_info() takes it: its name follows it.
#[repr(C)]
struct Named {
    entry: DirInfo,
    name: [u16; MAX_NAME],
}

unsafe extern "C" fn read_directory(
    fs: Fs,
    dir: Context,
    _pattern: Name,
    after: Name,
    to: *mut c_void,
    len: u32,
    used: *mut u32,
) -> Status {
    let answer = |state: &State| {
        // SAFETY: see above; it may be null.
        let after = unsafe { units(after) };
        let page = state.answers.list(dir.addr() as u64, after, len as usize)?;
        // SAFETY: see above.
        let add = |entry: *const DirInfo| unsafe { (state.add_dir_info)(entry, to, len, used) };
        for e in &page.entries {
            let mut named = Named {
                entry: DirInfo {
                    size: (size_of::<DirInfo>() + 2 * e.name.len()) as u16,
                    info: e.info,
                    next: [0; 3],
                },
                name: [0; MAX_NAME],
            };
            let Some(name) = named.name.get_mut(..e.name.len()) else {
                return Err(Status::INTERNAL_ERROR);
            };
            name.copy_from_slice(&e.name);
            if add((&raw const named).cast()) == 0 {
                // full: it is asked for again
                return Ok(());
            }
        }
        if page.last {
            add(std::ptr::null());
        }
        Ok(())
    };
    // SAFETY: see above.
    unsafe { ask(fs, answer) }
}

unsafe extern "C" fn stopped(fs: Fs, normally: u8) {
    let answer = |state: &State| {
        if normally == 0 {
            state.answers.stopped();
        }
        Ok(())
    };
    // SAFETY: see above.
    unsafe { ask(fs, answer) };
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout::FileSystem;

    #[test]
    fn the_security_of_a_file_is_given_only_if_there_is_room() {
        struct Nobody;
        impl Answers for Nobody {
            fn attributes(&self, _: &[u16]) -> Result<u32, Status> {
                Err(Status::NAME_NOT_FOUND)
            }
            fn open(&self, _: &[u16]) -> Result<(u64, FileInfo), Status> {
                Err(Status::NAME_NOT_FOUND)
            }
            fn close(&self, _: u64) {}
            fn info(&self, _: u64) -> Result<FileInfo, Status> {
                Err(Status::INVALID_HANDLE)
            }
            #[allow(clippy::panic)]
            fn read(&self, _: u64, _: u64, _: u32) -> Result<Vec<u8>, Status> {
                panic!("a test");
            }
            fn list(&self, _: u64, _: Option<&[u16]>, _: usize) -> Result<crate::Page, Status> {
                Err(Status::INVALID_HANDLE)
            }
            fn stopped(&self) {}
        }
        extern "C" fn never(_: *const DirInfo, _: *mut c_void, _: u32, _: *mut u32) -> u8 {
            0
        }
        let state = State {
            answers: Box::new(Nobody),
            total: 1,
            label: Vec::new(),
            security: everybody_reads().unwrap(),
            add_dir_info: never,
        };
        let mut fs = FileSystem {
            version: 0,
            context: (&raw const state).cast_mut().cast(),
        };
        let (fs, none) = (&raw mut fs, std::ptr::null_mut());
        let mut to = [0u8; 512];
        for (room, want) in [(4, Status::BUFFER_OVERFLOW), (512, Status::SUCCESS)] {
            let mut len = room;
            // SAFETY: a volume as mount() makes it, and room for as many bytes as `len` says.
            let got = unsafe { security(fs, none, to.as_mut_ptr().cast(), &raw mut len) };
            assert_eq!((got, len), (want, state.security.len()));
        }
        assert_eq!(to[..state.security.len()], state.security);

        let mut done = 0;
        // SAFETY: as above.
        let got = unsafe { read(fs, none, to.as_mut_ptr().cast(), 0, 512, &raw mut done) };
        assert_eq!(
            (got, done),
            (Status::INTERNAL_ERROR, 0),
            "a panic is an error"
        );
    }
}

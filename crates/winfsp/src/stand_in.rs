// SPDX-License-Identifier: GPL-2.0
//! In the place of WinFsp's DLL, for tests where no driver can run (Wine, CI): threads that
//! ask a volume for all that is in it, as WinFsp's do. It says nothing about WinFsp itself.

use crate::layout::{
    ATTRIBUTE_DIRECTORY, Context, DirInfo, FileInfo, FileSystem, Fs, Interface, MAX_NAME, Status,
    VolumeParams,
};
use crate::load::Dll;
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::Duration;

/// What becomes of the drive.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Plan {
    /// Somebody has the letter already.
    LetterTaken,
    /// It is asked for all it holds, and then ends as if WinFsp were removed.
    Ends,
    /// It is asked again and again until it is stopped.
    Stays,
}

/// What came of it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Seen {
    /// Every path in the order of the first walk, with its data; a directory has none.
    pub found: Vec<(String, Result<Vec<u8>, Status>)>,
    /// What each function that would write said.
    pub refused: Vec<Status>,
    pub serial_number: u32,
    pub stopped: bool,
    pub deleted: bool,
}

struct State {
    plan: Option<Plan>,
    seen: Seen,
    interface: Interface,
    threads: Vec<JoinHandle<()>>,
}

static STATE: Mutex<Option<State>> = Mutex::new(None);
static STOPPING: AtomicBool = AtomicBool::new(false);

fn locked<T>(of: &Mutex<T>) -> MutexGuard<'_, T> {
    of.lock().unwrap_or_else(PoisonError::into_inner)
}

fn with<T: Default>(act: impl FnOnce(&mut State) -> T) -> T {
    locked(&STATE).as_mut().map(act).unwrap_or_default()
}

/// Every Volume::mount() that @act makes meets @plan instead of WinFsp. One at a time.
pub fn play(plan: Plan, act: impl FnOnce()) -> Seen {
    static ONE: Mutex<()> = Mutex::new(());
    let _one = locked(&ONE);
    STOPPING.store(false, Ordering::SeqCst);
    *locked(&STATE) = Some(State {
        plan: Some(plan),
        seen: Seen::default(),
        interface: Interface::default(),
        threads: Vec::new(),
    });
    act();
    locked(&STATE).take().map(|s| s.seen).unwrap_or_default()
}

/// Its functions, while somebody plays.
pub(crate) fn dll() -> Option<Dll> {
    locked(&STATE).as_ref().map(|_| Dll {
        create,
        set_mount_point,
        start,
        stop,
        delete,
        add_dir_info,
    })
}

// SAFETY, for every function up to the walk: it is volume.rs that calls them, as it calls
// WinFsp's, with pointers to what is there.

unsafe extern "C" fn create(
    _device: *const u16,
    params: *const VolumeParams,
    interface: *const Interface,
    fs: *mut Fs,
) -> Status {
    // SAFETY: see above.
    unsafe {
        let (serial, asked) = ((*params).serial_number, *interface);
        with(|s| (s.seen.serial_number, s.interface) = (serial, asked));
        fs.write(Box::into_raw(Box::new(FileSystem {
            version: 0,
            context: std::ptr::null_mut(),
        })));
    }
    Status::SUCCESS
}

unsafe extern "C" fn set_mount_point(_: Fs, _: *const u16) -> Status {
    match with(|s| s.plan) {
        Some(Plan::LetterTaken) => Status::NAME_COLLISION,
        _ => Status::SUCCESS,
    }
}

unsafe extern "C" fn start(fs: Fs, _: u32) -> Status {
    with(|s| {
        for first in [true, false] {
            let volume = Asked(fs, s.interface);
            s.threads.push(thread::spawn(move || ask(&volume, first)));
        }
    });
    Status::SUCCESS
}

unsafe extern "C" fn stop(_: Fs) {
    STOPPING.store(true, Ordering::SeqCst);
    for t in with(|s| std::mem::take(&mut s.threads)) {
        let _ = t.join();
    }
    with(|s| s.seen.stopped = true);
}

unsafe extern "C" fn delete(fs: Fs) {
    // SAFETY: create() has made it, and nobody uses it after this.
    drop(unsafe { Box::from_raw(fs) });
    with(|s| s.seen.deleted = true);
}

unsafe extern "C" fn add_dir_info(
    entry: *const DirInfo,
    to: *mut c_void,
    len: u32,
    used: *mut u32,
) -> u8 {
    // SAFETY: see above; no more is written than there is room for.
    unsafe {
        let at = to.cast::<u8>().add(*used as usize);
        let size = if entry.is_null() {
            2
        } else {
            u32::from((*entry).size)
        };
        let takes = if entry.is_null() {
            2
        } else {
            size.next_multiple_of(8)
        };
        if *used + takes > len {
            return 0;
        }
        if entry.is_null() {
            at.cast::<u16>().write_unaligned(0);
        } else {
            at.copy_from_nonoverlapping(entry.cast(), size as usize);
        }
        *used += takes;
    }
    1
}

struct Asked(Fs, Interface);

// SAFETY: a volume may be asked from any thread, and stop() waits for these.
unsafe impl Send for Asked {}

/// A thread of the dispatcher's; what the @first one hears is kept.
fn ask(volume: &Asked, first: bool) {
    let found = walk(volume);
    if first {
        let refused = refusals(&volume.1);
        with(|s| (s.seen.found, s.seen.refused) = (found, refused));
        if with(|s| s.plan) == Some(Plan::Ends)
            && let Some(stopped) = volume.1.dispatcher_stopped
        {
            // SAFETY: as WinFsp calls it, for a volume that is still there.
            unsafe { stopped(volume.0, 0) };
        }
    }
    while !STOPPING.load(Ordering::SeqCst) {
        if with(|s| s.plan) == Some(Plan::Stays) {
            walk(volume);
        }
        thread::sleep(Duration::from_millis(5));
    }
}

/// What each function says that would change something.
fn refusals(i: &Interface) -> Vec<Status> {
    let all = [
        i.set_label,
        i.create,
        i.overwrite,
        i.write,
        i.set_basic_info,
        i.set_file_size,
        i.can_delete,
        i.rename,
        i.set_security,
        i.set_reparse_point,
        i.delete_reparse_point,
        i.set_delete,
        i.create_ex,
        i.overwrite_ex,
        i.set_ea,
    ];
    let one = |f: crate::layout::Refusal| f.map_or(Status::SUCCESS, |refused| refused());
    all.into_iter().map(one).collect()
}

/// All that is in @volume, by paths from the root.
fn walk(volume: &Asked) -> Vec<(String, Result<Vec<u8>, Status>)> {
    let mut found = Vec::new();
    let mut ahead = vec![String::from("\\")];
    while let Some(path) = ahead.pop() {
        if STOPPING.load(Ordering::SeqCst) {
            break;
        }
        let mut names = Vec::new();
        let data = whole(volume, &path, &mut names);
        let below = |name: String| match path.as_str() {
            "\\" => format!("\\{name}"),
            path => format!("{path}\\{name}"),
        };
        let real = names.into_iter().filter(|n| n != "." && n != "..");
        ahead.extend(real.map(below).rev());
        found.push((path, data));
    }
    found
}

/// The data of the file @path, or the names in the directory, to @names.
fn whole(volume: &Asked, path: &str, names: &mut Vec<String>) -> Result<Vec<u8>, Status> {
    let Asked(fs, interface) = volume;
    let path: Vec<u16> = path.encode_utf16().chain([0]).collect();
    let (mut attributes, mut room) = (0, 1024);
    let (mut security, mut file) = ([0u8; 1024], std::ptr::null_mut());
    let mut info = FileInfo::default();
    // SAFETY: as WinFsp calls them: a name that ends in a zero, and room for what is said.
    unsafe {
        let to = security.as_mut_ptr().cast();
        said(interface.security_by_name, |f| {
            f(*fs, path.as_ptr(), &raw mut attributes, to, &raw mut room)
        })?;
        said(interface.open, |f| {
            f(*fs, path.as_ptr(), 0, 1, &raw mut file, &raw mut info)
        })?;
    }
    let all = match attributes & ATTRIBUTE_DIRECTORY {
        0 => read(*fs, interface, file),
        _ => list(*fs, interface, file, names).map(|()| Vec::new()),
    };
    if let Some(close) = interface.close {
        // SAFETY: open() gave @file, which is not used again.
        unsafe { close(*fs, file) };
    }
    all
}

/// What the function @f says when @call calls it; one that is missing is an error.
fn said<F>(f: Option<F>, call: impl FnOnce(F) -> Status) -> Result<(), Status> {
    match f.map(call) {
        Some(Status::SUCCESS) => Ok(()),
        Some(why) => Err(why),
        None => Err(Status::INVALID_DEVICE_REQUEST),
    }
}

fn read(fs: Fs, interface: &Interface, file: Context) -> Result<Vec<u8>, Status> {
    let (mut all, mut piece) = (Vec::new(), [0u8; 1000]);
    loop {
        let (mut done, to) = (0, piece.as_mut_ptr().cast());
        let at = all.len() as u64;
        // SAFETY: room for as many bytes as are asked for.
        let one = said(interface.read, |f| unsafe {
            f(fs, file, to, at, 1000, &raw mut done)
        });
        match one {
            Err(Status::END_OF_FILE) => return Ok(all),
            Err(why) => return Err(why),
            Ok(()) => all.extend_from_slice(&piece[..done as usize]),
        }
    }
}

fn list(
    fs: Fs,
    interface: &Interface,
    dir: Context,
    names: &mut Vec<String>,
) -> Result<(), Status> {
    // room for one entry with the longest name, and little more
    const ROOM: usize = 90;
    let mut after = [0u16; MAX_NAME + 1];
    loop {
        let (mut buffer, mut used) = ([0u64; ROOM], 0);
        let (to, len) = (buffer.as_mut_ptr().cast::<c_void>(), 8 * ROOM as u32);
        let from = match names.is_empty() {
            true => std::ptr::null(),
            false => after.as_ptr(),
        };
        // SAFETY: @from is null or ends in a zero, and there are @len bytes of room.
        said(interface.read_directory, |f| unsafe {
            f(fs, dir, std::ptr::null(), from, to, len, &raw mut used)
        })?;
        if used == 0 {
            return Err(Status::INTERNAL_ERROR);
        }
        let units: Vec<u16> = buffer
            .iter()
            .flat_map(|w| [0, 16, 32, 48].map(|shift| (w >> shift) as u16))
            .collect();
        let mut at = 0;
        while at < used as usize {
            let size = usize::from(units[at / 2]);
            if size == 0 {
                return Ok(());
            }
            let name = &units[(at + size_of::<DirInfo>()) / 2..(at + size) / 2];
            after = [0; MAX_NAME + 1];
            after[..name.len()].copy_from_slice(name);
            names.push(String::from_utf16_lossy(name));
            at += size.next_multiple_of(8);
        }
    }
}

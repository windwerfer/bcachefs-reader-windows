// SPDX-License-Identifier: GPL-2.0
//! That a drive ends when it should: at Ctrl+C in good order, and with the process that
//! started it, whatever ended that one.

use std::io;
use std::os::windows::io::{AsRawHandle, BorrowedHandle, FromRawHandle, OwnedHandle};
use std::sync::OnceLock;
use std::time::Duration;
use windows_sys::Win32::System::Console::{CTRL_BREAK_EVENT, CTRL_C_EVENT, SetConsoleCtrlHandler};
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
    SetInformationJobObject,
};
use windows_sys::core::BOOL;

static STOP: OnceLock<Box<dyn Fn() + Send + Sync>> = OnceLock::new();

/// Longer than Windows waits for a program whose window was closed.
const LONGER: Duration = Duration::from_secs(60);

/// From now on Ctrl+C and a closed window call @act and do not end the process, which has to
/// end by itself; for a closed window Windows waits some seconds. What it does here at a
/// log-off or a shutdown nobody has tried. The first call counts.
pub fn on_stop(act: impl Fn() + Send + Sync + 'static) -> io::Result<()> {
    match STOP.set(Box::new(act)) {
        Ok(()) => handle(),
        Err(_) => Ok(()),
    }
}

/// From now on Ctrl+C does nothing here: another process of this console answers it. A closed
/// window still ends this one, at once, as Windows asks the processes one after the other.
pub fn leave_ctrl_c() -> io::Result<()> {
    handle()
}

fn handle() -> io::Result<()> {
    // SAFETY: a function that lives as long as the program.
    match unsafe { SetConsoleCtrlHandler(Some(stop), 1) } {
        0 => Err(io::Error::last_os_error()),
        _ => Ok(()),
    }
}

/// Windows calls it in a thread of its own.
extern "system" fn stop(event: u32) -> BOOL {
    let key = matches!(event, CTRL_C_EVENT | CTRL_BREAK_EVENT);
    let Some(act) = STOP.get() else {
        return key.into();
    };
    act();
    if !key {
        // a closed window ends the process as soon as this returns
        std::thread::sleep(LONGER);
    }
    1
}

/// While it is there a process lives on; Windows ends that one when the last handle to this
/// is closed, so also if this process is ended by force.
pub struct Tie(#[allow(dead_code)] OwnedHandle);

/// Ends @process when the Tie is dropped, or with this process.
pub fn tie(process: BorrowedHandle<'_>) -> io::Result<Tie> {
    // SAFETY: neither attributes nor a name, which is allowed; so no other process gets it.
    let job = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
    if job.is_null() {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: a new handle that nobody else closes.
    let job = Tie(unsafe { OwnedHandle::from_raw_handle(job) });
    let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
    limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
    // SAFETY: the structure belongs to this kind of information, and its size is given.
    let set = unsafe {
        SetInformationJobObject(
            job.0.as_raw_handle(),
            JobObjectExtendedLimitInformation,
            (&raw const limits).cast(),
            size_of_val(&limits) as u32,
        )
    };
    if set == 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: both handles are open.
    match unsafe { AssignProcessToJobObject(job.0.as_raw_handle(), process.as_raw_handle()) } {
        0 => Err(io::Error::last_os_error()),
        _ => Ok(job),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::windows::io::AsHandle;
    use std::process::{Command, Stdio};

    #[test]
    fn a_tied_process_ends_with_the_tie() {
        // it waits for its stdin, which stays open
        let mut waiting = Command::new("cmd")
            .args(["/c", "pause"])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        let tie = tie(waiting.as_handle()).unwrap();
        std::thread::sleep(Duration::from_millis(500));
        assert!(waiting.try_wait().unwrap().is_none());
        drop(tie);
        waiting.wait().unwrap();
    }
}

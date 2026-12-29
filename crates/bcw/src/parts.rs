// SPDX-License-Identifier: GPL-2.0
//! bcw as two processes: the first starts the second, which has the engine in it and does
//! the work, and says in plain words if that one crashed. The second has the first one's
//! stdin and stdout, its exit code is given on, and its stderr goes through a Sieve.

#[cfg(windows)]
use crate::host;
use crate::walk::host_shown;
use crate::{engine, exit_code, run, sieve};
use bcw_core::cli::{self, Command};
use bcw_core::error::{Class, Error, Result};
use std::ffi::OsString;
use std::io::{self, Write, stderr, stdout};
use std::panic;
use std::path::Path;
use std::process::{self, Child, ExitStatus, Stdio};
use std::sync::Once;

// Without a flush, which would wait for the lock that engine_part() holds on stdout; Windows:
// without the process's own exit work, as in main.rs.
#[cfg(windows)]
use bcachefs_kernel::os::process::exit_now;
#[cfg(not(windows))]
use std::process::exit as exit_now;
#[cfg(windows)]
use winfsp::process::{Tie, on_stop, tie};

/// The first argument of the second process. An argument and no variable, as the
/// environment can hold anything: so the second never starts a third.
const ENGINE: &str = "--engine-part";
/// The same, if the first one has a Sieve.
const SIEVED: &str = "--engine-part-sieved";

/// If this variable is set, the engine's log is shown from the beginning, whatever is lost.
const LOG: &str = "BCW_ENGINE_LOG";

/// The exit code after a panic, as Rust has it for one that ends the main thread.
const PANICKED: i32 = 101;

/// Runs @args (without the program name) in a second process, or here if they need no
/// engine; the exit code.
pub fn start(args: &[OsString]) -> i32 {
    match args.split_first() {
        Some((first, rest)) if first == ENGINE => return engine_part(rest, &mut stderr()),
        Some((first, rest)) if first == SIEVED => return engine_part(rest, &mut sieve::Own::new()),
        _ => {}
    }
    match cli::parse(args) {
        // without a second process it still reads
        Ok(command) if command.reads_image() => match second(args) {
            Ok(mut second) => match end_together(&command, &mut second) {
                Ok(_tie) => ended(&command, &mut second),
                Err(why) => exit_code(Err(why), &mut stderr()),
            },
            Err(_) => engine_part(args, &mut stderr()),
        },
        _ => run(args, &mut stdout().lock(), &mut stderr()),
    }
}

fn second(args: &[OsString]) -> io::Result<Child> {
    let mut second = process::Command::new(std::env::current_exe()?);
    if std::env::var_os(LOG).is_some_and(|v| !v.is_empty()) {
        second.arg(ENGINE);
    } else {
        second.arg(SIEVED).stderr(Stdio::piped());
    }
    second.args(args).spawn()
}

/// Passes on what @second, which does @command, says until its end; the exit code.
fn ended(command: &Command, second: &mut Child) -> i32 {
    let mut sieve = sieve::to_stderr();
    if let Some(said) = second.stderr.take() {
        sieve.pass(said);
    }
    let end = second.wait().map(End::of);
    sieve.end(!matches!(end, Ok(End::Ours(_) | End::Stopped(_))));
    match end {
        Ok(end) => passed_on(&end, command),
        Err(why) => exit_code(Err(unknown_end(&why)), &mut stderr()),
    }
}

/// For a drive, which the second process has: Ctrl+C is that one's to answer, so that this
/// one waits for its end; and if this one is ended by force, Windows ends that one too, for
/// as long as the tie is kept.
#[cfg(windows)]
fn end_together(command: &Command, second: &mut Child) -> Result<Option<Tie>> {
    use std::os::windows::io::AsHandle;
    if !matches!(command, Command::Mount { .. }) {
        return Ok(None);
    }
    let tied = on_stop(|| {}).and_then(|()| tie(second.as_handle()));
    tied.map(Some).map_err(|why| {
        let _ = second.kill();
        host("a drive that would not end with this program", &why)
    })
}

#[cfg(not(windows))]
fn end_together(_: &Command, _: &mut Child) -> Result<()> {
    Ok(())
}

/// It has run, so it is not run again: it may have written all or part of an export.
fn unknown_end(why: &io::Error) -> Error {
    let msg = format!(
        "Nobody knows how the part that reads the disk has ended ({why}). What it has written \
         may not be complete. Nothing on the disk was changed."
    );
    Error::new(Class::HostIo, msg)
}

/// The work itself; @err is for bcw's own words.
fn engine_part(args: &[OsString], err: &mut dyn Write) -> i32 {
    end_on_panic();
    #[cfg(debug_assertions)]
    crash::if_asked();
    let code = run(args, &mut stdout().lock(), err);
    engine::settle();
    code
}

/// From now on a panic, of any thread, is said to be for a report, and ends the process with
/// PANICKED: an abort would look like that of an allocation that failed.
fn end_on_panic() {
    static HEADING: Once = Once::new();
    let say = panic::take_hook();
    panic::set_hook(Box::new(move |info| {
        // the engine's log can have begun a line
        sieve::lost();
        HEADING.call_once(|| eprintln!("\nbcw: The next lines are for a report of the fault:"));
        say(info);
        exit_now(PANICKED);
    }));
}

/// How the second process ended.
#[derive(Debug, PartialEq, Eq)]
enum End {
    /// With an exit code of bcw's.
    Ours(i32),
    Panicked,
    /// By an abort that was no panic: as a rule an allocation failed.
    Aborted,
    /// By a fault, called this.
    Fault(String),
    /// From outside, by Ctrl+C for example; the exit code that says so.
    Stopped(i32),
}

impl End {
    fn of(status: ExitStatus) -> End {
        match status.code() {
            Some(code) if code == 0 || Class::CODES.contains(&code) => End::Ours(code),
            Some(PANICKED) => End::Panicked,
            _ => End::of_host(status),
        }
    }

    #[cfg(windows)]
    fn of_host(status: ExitStatus) -> End {
        const ABORT: u32 = 0xC000_0409;
        const FAULTS: [u32; 8] = [
            0x8000_0003, // a breakpoint
            0xC000_0005, // a wrong address
            0xC000_0006, // a page that could not be read
            0xC000_001D, // no instruction
            0xC000_0094, // a division by zero
            0xC000_0096, // an instruction that is not allowed
            0xC000_00FD, // the stack is full
            0xC000_0374, // the heap is damaged
        ];
        let code = status.code().unwrap_or(1);
        match code as u32 {
            ABORT => End::Aborted,
            fault if FAULTS.contains(&fault) => End::Fault(format!("exit code 0x{fault:08X}")),
            _ => End::Stopped(code),
        }
    }

    #[cfg(unix)]
    fn of_host(status: ExitStatus) -> End {
        use std::os::unix::process::ExitStatusExt;
        const SIGABRT: i32 = 6;
        // SIGILL, SIGTRAP, SIGBUS, SIGFPE, SIGSEGV
        const FAULTS: [i32; 5] = [4, 5, 7, 8, 11];
        match status.signal() {
            Some(SIGABRT) => End::Aborted,
            Some(fault) if FAULTS.contains(&fault) => End::Fault(format!("signal {fault}")),
            // as a shell has it
            Some(signal) => End::Stopped(128 + signal),
            None => End::Stopped(status.code().unwrap_or(1)),
        }
    }
}

/// The exit code for @command, whose process ended with @end; a crash is said.
fn passed_on(end: &End, command: &Command) -> i32 {
    match end {
        End::Ours(code) => return *code,
        End::Stopped(code) => {
            eprintln!("bcw: stopped");
            return *code;
        }
        _ => {}
    }
    let crashed = Error::new(Class::Read, crashed(end, command));
    exit_code(Err(crashed), &mut stderr())
}

fn crashed(why: &End, command: &Command) -> String {
    let cause = match why {
        End::Aborted => "Perhaps there was not enough memory, or this is a fault in the program.",
        _ => "The disk may be damaged, or this is a fault in the program.",
    };
    let mut text = format!(
        "The part that reads the disk has stopped unexpectedly. {cause} Nothing on the disk was \
         changed."
    );
    text += &left_behind(command);
    if let End::Fault(name) = why {
        text += &format!("\nFor a report of the fault: {name}.");
    }
    text
}

/// What @command, which crashed, has left on the host.
fn left_behind(command: &Command) -> String {
    match command {
        Command::Export { dir, .. } if holds_any(dir) => format!(
            " What was copied so far is in {}, but the list of the skipped files is missing. \
             Another export needs a new folder.",
            host_shown(dir)
        ),
        Command::Check {
            list: Some(list), ..
        } if list.exists() => format!(" The list {} is not complete.", host_shown(list)),
        // whether it was there already only the second process knew
        Command::Mount { letter, .. } => {
            format!(" If the drive {letter}: was there already, it is gone now.")
        }
        _ => String::new(),
    }
}

fn holds_any(dir: &Path) -> bool {
    std::fs::read_dir(dir).is_ok_and(|mut files| files.next().is_some())
}

/// Crashes for the tests: not in a release build.
#[cfg(debug_assertions)]
pub mod crash {
    /// A panic in another thread while the engine's threads work and the command has stdout,
    /// if BCW_TEST_CRASH is "work".
    pub fn at_work() {
        if std::env::var("BCW_TEST_CRASH").as_deref() == Ok("work") {
            let _ = std::thread::spawn(panic).join();
        }
    }

    /// The crash that BCW_TEST_CRASH names, if it is set.
    pub fn if_asked() {
        match std::env::var("BCW_TEST_CRASH").as_deref() {
            Ok("panic") => panic(),
            Ok("thread") => {
                let _ = std::thread::spawn(panic).join();
            }
            Ok("memory") => drop(std::hint::black_box(vec![0u8; isize::MAX as usize])),
            Ok("stack") => drop(std::hint::black_box(deep(0))),
            Ok("log") => eprintln!("a line of the log"),
            Ok("wait") => {
                crate::sieve::lost();
                eprintln!("waiting: {}", std::process::id());
                std::thread::sleep(std::time::Duration::from_secs(60));
            }
            _ => {}
        }
    }

    #[allow(clippy::panic)]
    fn panic() {
        panic!("a test");
    }

    #[allow(unconditional_recursion)]
    fn deep(n: u64) -> u64 {
        let used = std::hint::black_box([n; 1000]);
        deep(n + 1) + used[7]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    fn status(raw: i32) -> ExitStatus {
        std::os::unix::process::ExitStatusExt::from_raw(raw)
    }

    #[cfg(windows)]
    fn status(raw: u32) -> ExitStatus {
        std::os::windows::process::ExitStatusExt::from_raw(raw)
    }

    #[cfg(unix)]
    #[test]
    fn only_a_crash_is_called_one() {
        let exit = |code: i32| End::of(status(code << 8));
        let signal = |signal: i32| End::of(status(signal));
        for code in [0, 2, 3, 4, 5, 6, 7] {
            assert_eq!(exit(code), End::Ours(code));
        }
        assert_eq!(exit(101), End::Panicked);
        assert_eq!(exit(1), End::Stopped(1));
        assert_eq!(signal(6), End::Aborted);
        assert_eq!(signal(11), End::Fault("signal 11".into()));
        // SIGHUP, SIGINT, SIGKILL, SIGTERM
        for n in [1, 2, 9, 15] {
            assert_eq!(signal(n), End::Stopped(128 + n));
        }
    }

    #[cfg(windows)]
    #[test]
    fn only_a_crash_is_called_one() {
        for code in [0, 2, 3, 4, 5, 6, 7] {
            assert_eq!(End::of(status(code)), End::Ours(code as i32));
        }
        assert_eq!(End::of(status(101)), End::Panicked);
        assert_eq!(End::of(status(0xC000_0409)), End::Aborted);
        for code in [0xC000_0005, 0xC000_00FD] {
            let name = format!("exit code 0x{code:08X}");
            assert_eq!(End::of(status(code)), End::Fault(name));
        }
        // the Task Manager, Ctrl+C, a program that does not start
        for code in [1, 8, 0xC000_013A, 0xC000_0142] {
            assert_eq!(End::of(status(code)), End::Stopped(code as i32));
        }
    }

    #[test]
    fn an_abort_is_not_called_damage() {
        let command = Command::Subvolumes {
            source: cli::Source::default(),
        };
        let fault = crashed(&End::Fault("signal 11".into()), &command);
        assert!(fault.contains("The disk may be damaged, or this is a fault in the program."));
        assert!(fault.ends_with(" was changed.\nFor a report of the fault: signal 11."));
        assert!(!crashed(&End::Aborted, &command).contains("damaged"));
    }
}

// SPDX-License-Identifier: GPL-2.0
//! bcw as two processes: the first starts the second, which has the engine in it and does
//! the work, and says in plain words if that one crashed. The second has the first one's
//! stdin and stdout, its exit code is given on, and its stderr goes through a Sieve. For a
//! drive the first one does more, and the two talk (mount.rs).

#[cfg(windows)]
use crate::mount;
use crate::walk::host_shown;
use crate::{engine, exit_code, run, sieve};
use bcw_core::cli::{self, Command};
use bcw_core::error::{Class, Error};
use std::ffi::OsString;
use std::io::{self, Write, stderr, stdout};
use std::panic;
use std::path::Path;
use std::process::{self, Child, ExitStatus, Stdio};
use std::sync::Once;

// Without a flush, which would wait for the lock that engine_part() holds on stdout; Windows:
// without the process's own exit work, as in main.rs.
#[cfg(windows)]
pub use bcachefs_kernel::os::process::exit_now;
#[cfg(not(windows))]
pub use std::process::exit as exit_now;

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
        #[cfg(windows)]
        Ok(command @ Command::Mount { letter, .. }) => mount::mount(args, &command, letter),
        // without a second process it still reads
        Ok(command) if command.reads_image() => match second(args) {
            Ok(mut second) => ended(&command, &mut second),
            Err(_) => engine_part(args, &mut stderr()),
        },
        _ => run(args, &mut stdout().lock(), &mut stderr()),
    }
}

fn second(args: &[OsString]) -> io::Result<Child> {
    let (mut second, sieved) = second_part(args)?;
    if sieved {
        second.stderr(Stdio::piped());
    }
    second.spawn()
}

/// The second process for @args, and whether its stderr is for a Sieve.
pub fn second_part(args: &[OsString]) -> io::Result<(process::Command, bool)> {
    let sieved = std::env::var_os(LOG).is_none_or(|v| v.is_empty());
    let mut second = process::Command::new(std::env::current_exe()?);
    second.arg(if sieved { SIEVED } else { ENGINE }).args(args);
    Ok((second, sieved))
}

/// Passes on what @second, which does @command, says until its end; the exit code.
fn ended(command: &Command, second: &mut Child) -> i32 {
    let mut sieve = sieve::to_stderr();
    if let Some(said) = second.stderr.take() {
        sieve.pass(said);
    }
    let end = second.wait().map(End::of);
    sieve.end(end.as_ref().map_or(true, End::is_crash));
    match end {
        Ok(end) => passed_on(&end, command),
        Err(why) => exit_code(Err(unknown_end(&why)), &mut stderr()),
    }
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
    let code = match cli::parse(args) {
        // it writes messages there, each in one piece: with the lock kept, another thread
        // that prints would wait for ever
        Ok(Command::Mount { .. }) => run(args, &mut stdout(), err),
        _ => run(args, &mut stdout().lock(), err),
    };
    engine::settle();
    code
}

/// From now on a panic, of any thread, is said to be for a report, and ends the process with
/// PANICKED: an abort would look like that of an allocation that failed.
pub fn end_on_panic() {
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
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum End {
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
    /// The code of Stopped after Ctrl+C.
    #[cfg(windows)]
    pub const CTRL_C: i32 = 0xC000_013A_u32.cast_signed();
    #[cfg(unix)]
    pub const CTRL_C: i32 = 128 + 2;

    pub fn is_crash(&self) -> bool {
        !matches!(self, End::Ours(_) | End::Stopped(_))
    }

    pub fn of(status: ExitStatus) -> End {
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
pub fn passed_on(end: &End, command: &Command) -> i32 {
    match end {
        End::Ours(code) => return *code,
        End::Stopped(code) => {
            eprintln!("bcw: stopped");
            return *code;
        }
        _ => {}
    }
    let crashed = Error::new(Class::Read, crashed(end, &left_behind(command)));
    exit_code(Err(crashed), &mut stderr())
}

/// That the second process has ended so, and @more, a sentence with a space before it.
pub fn crashed(why: &End, more: &str) -> String {
    let what = match why {
        End::Stopped(_) => "was stopped from outside.",
        End::Aborted => {
            "has stopped unexpectedly. Perhaps there was not enough memory, or this is a fault in \
             the program."
        }
        _ => {
            "has stopped unexpectedly. The disk may be damaged, or this is a fault in the program."
        }
    };
    let mut text =
        format!("The part that reads the disk {what} Nothing on the disk was changed.{more}");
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
        _ => String::new(),
    }
}

fn holds_any(dir: &Path) -> bool {
    std::fs::read_dir(dir).is_ok_and(|mut files| files.next().is_some())
}

/// Crashes for the tests: not in a release build.
#[cfg(debug_assertions)]
pub mod crash {
    use crate::drive::Drive;
    use crate::messages::Question;

    /// What BCW_TEST_CRASH names, at a question that BCW_TEST_CRASH_AT names: some of them,
    /// as `read /d/file`, with a `;` between them.
    pub fn at(question: &Question, drive: &Drive<'_>) {
        let Ok(all) = std::env::var(AT) else {
            return;
        };
        let wide = |path: &[u16]| String::from_utf16_lossy(path).replace('\\', "/");
        let asked = match question {
            Question::Attributes(path) => format!("attributes {}", wide(path)),
            Question::Open(path) => format!("open {}", wide(path)),
            Question::Read { file, .. } => format!("read {}", drive.path(*file)),
            Question::List { file, .. } => format!("list {}", drive.path(*file)),
            _ => return,
        };
        if all.split(';').any(|one| one == asked) {
            crash();
        }
    }

    const AT: &str = "BCW_TEST_CRASH_AT";

    /// A panic in another thread while the engine's threads work and the command has stdout,
    /// if BCW_TEST_CRASH is "work".
    pub fn at_work() {
        if std::env::var("BCW_TEST_CRASH").as_deref() == Ok("work") {
            let _ = std::thread::spawn(panic).join();
        }
    }

    /// The crash that BCW_TEST_CRASH names, if it is set, but for one at a question.
    pub fn if_asked() {
        if std::env::var_os(AT).is_none() {
            crash();
        }
    }

    fn crash() {
        match std::env::var("BCW_TEST_CRASH").as_deref() {
            Ok("panic") => panic(),
            Ok("thread") => {
                let _ = std::thread::spawn(panic).join();
            }
            Ok("memory") => drop(std::hint::black_box(vec![0u8; isize::MAX as usize])),
            Ok("stack") => drop(std::hint::black_box(deep(0))),
            Ok("log") => eprintln!("a line of the log"),
            Ok("print") => println!("a line that is no message"),
            Ok("hang") => loop {
                std::thread::sleep(std::time::Duration::from_secs(60));
            },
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
        let fault = crashed(&End::Fault("signal 11".into()), "");
        assert!(fault.contains("The disk may be damaged, or this is a fault in the program."));
        assert!(fault.ends_with(" was changed.\nFor a report of the fault: signal 11."));
        for end in [End::Aborted, End::Stopped(1)] {
            assert!(!crashed(&end, "").contains("damaged"));
        }
    }
}

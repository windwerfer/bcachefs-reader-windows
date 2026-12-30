// SPDX-License-Identifier: GPL-2.0
//! `bcw mount`: a drive of Windows, by WinFsp. This process has the drive, and front.rs
//! answers what is asked of it; the engine is in a second one, which runs serve.rs.

use crate::front::{Front, NotOpened, PATIENCE, Served};
use crate::messages::{Facts, Given};
use crate::parts::End;
use crate::report::Report;
use crate::second::Start;
use crate::{exit_code, host, parts, second, write_out};
use bcachefs_kernel::util::prompt::{self, NO_ONE_TO_ASK, Prompt, read_secret_line};
use bcw_core::cli::Command;
use bcw_core::error::{Class, Error, Result};
use std::ffi::OsString;
use std::io::{IsTerminal, Write, stderr, stdin, stdout};
use winfsp::{Volume, process};

/// The command @args as drive @letter, until the user ends it; the exit code.
pub fn mount(args: &[OsString], command: &Command, letter: char) -> i32 {
    let mut start = || {
        let (second, sieved) = parts::second_part(args)?;
        second::start(second, sieved)
    };
    let mut asked = false;
    let mut ask_user = || {
        if std::mem::replace(&mut asked, true) {
            eprintln!("incorrect passphrase");
        }
        passphrase()
    };
    let user = User {
        ask: &mut ask_user,
        out: &mut stdout(),
        err: &mut stderr(),
    };
    match drive(&mut start, letter, user) {
        Ok(code) => code,
        Err(end) => parts::passed_on(&end, command),
    }
}

/// As fs/ asks for one.
fn passphrase() -> Given {
    if Prompt::detect().is_none() {
        return Given::Failed(NO_ONE_TO_ASK.into());
    }
    match read_secret_line("Enter passphrase: ", None) {
        Ok(prompt::Given::Taken(line)) => Given::Line(line, stdin().is_terminal()),
        Ok(_) => Given::Ended,
        Err(why) => Given::Failed(why.to_string()),
    }
}

/// Who started the program.
struct User<'a> {
    ask: &'a mut dyn FnMut() -> Given,
    out: &'a mut dyn Write,
    err: &'a mut dyn Write,
}

/// The exit code of drive @letter, whose engines @start starts, or how the first one ended if
/// that was before it had opened the disk: there was no drive then.
fn drive(start: Start<'_>, letter: char, user: User<'_>) -> std::result::Result<i32, End> {
    let User { ask, out, err } = user;
    let mut front = Front::new(start, Report::new(err), PATIENCE);
    let done = match front.open(ask) {
        Ok(facts) => show(front, facts, letter, out),
        Err(NotOpened::NotStarted(why)) => Err(host("the part that reads the disk", &why)),
        Err(NotOpened::Ended(end)) => return Err(end),
    };
    Ok(exit_code(done, err))
}

/// The drive from its beginning to its end.
fn show(front: Front<'_, '_>, facts: Facts, letter: char, out: &mut dyn Write) -> Result<()> {
    let mut volume = None;
    let served = match begin(&front, facts, letter, out, &mut volume) {
        Ok(()) => front.serve(),
        Err(why) => front.give_up(why),
    };
    // it waits for WinFsp's threads, which wait for no answer any more
    drop(volume);
    served.wait();

    let Served {
        by_user,
        mut report,
        left_out,
        refused,
        damage,
        cut_off,
        ..
    } = served;
    if left_out != 0 {
        report.say(format_args!(
            "left out of the drive: {left_out}, for a name that Windows cannot hold, or as \
             symlinks and special files are not shown yet. Folders that nobody opened are not \
             counted. export copies the files among them, under names that Windows can hold."
        ));
    }
    let done = match by_user {
        Ok(true) => {
            write_out(out, format!("{letter}: is gone.\n").as_bytes()).and(match &refused[..] {
                [] => Ok(()),
                all => {
                    let why = format!(
                        "not read, as the part that reads the disk stopped at it: {}",
                        all.join(", ")
                    );
                    Err(Error::new(Class::Read, why))
                }
            })
        }
        Ok(false) => {
            let why = format!("WinFsp has ended the drive {letter}:. Was it removed or updated?");
            Err(Error::new(Class::HostIo, why))
        }
        Err(why) => Err(why),
    };
    report.end(done, damage, cut_off)
}

/// Makes @volume, which @front is to answer, and says so.
fn begin(
    front: &Front<'_, '_>,
    facts: Facts,
    letter: char,
    out: &mut dyn Write,
    volume: &mut Option<Volume>,
) -> Result<()> {
    let user = front.messenger();
    process::on_stop(move || user.stop()).map_err(|e| host("Ctrl+C", &e))?;
    let Facts { size, serial, .. } = facts;
    let made = Volume::mount(letter, "bcachefs", size, serial, front.messenger())
        .map_err(|e| Error::new(Class::HostIo, e.to_string()))?;
    *volume = Some(made);
    let ready = format!(
        "{letter}: is there now, read-only. It stays until you press Ctrl+C here.\n{}\n",
        bcw_core::cli::WINFSP
    );
    write_out(out, ready.as_bytes())?;
    out.flush().map_err(|e| host("standard output", &e))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::second::tests::engine;
    use std::io;
    use std::sync::mpsc::channel;
    use std::time::Duration;
    use winfsp::Status;
    use winfsp::stand_in::{Plan, Seen, play};

    /// A screen that can be written to, or fails after a while: when WinFsp's threads wait
    /// for an answer.
    struct Screen(io::Result<String>);

    impl Write for Screen {
        fn write(&mut self, data: &[u8]) -> io::Result<usize> {
            match &mut self.0 {
                Ok(text) => text.push_str(&String::from_utf8_lossy(data)),
                Err(why) => {
                    std::thread::sleep(Duration::from_millis(300));
                    return Err(why.kind().into());
                }
            }
            Ok(data.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    /// What a mount that meets @plan leads to, what is on the screen, what was said, and what
    /// WinFsp's stand-in has seen. Its engines are real processes, and @how and @at say how
    /// they crash. One that does not end fails.
    fn mounted(
        plan: Plan,
        fails: bool,
        (how, at): (&'static str, &'static str),
    ) -> (i32, String, String, Seen) {
        let (done, wait) = channel();
        std::thread::spawn(move || {
            let mut screen = Screen(match fails {
                true => Err(io::ErrorKind::StorageFull.into()),
                false => Ok(String::new()),
            });
            let (mut err, mut code) = (Vec::new(), None);
            let seen = play(plan, || {
                let user = User {
                    ask: &mut || Given::Ended,
                    out: &mut screen,
                    err: &mut err,
                };
                code = drive(&mut || engine(how, at), 'X', user).ok();
            });
            let said = String::from_utf8(err).unwrap();
            let _ = done.send((code.unwrap(), screen.0.unwrap_or_default(), said, seen));
        });
        wait.recv_timeout(Duration::from_secs(120)).unwrap()
    }

    fn found(path: &str, data: std::result::Result<Vec<u8>, Status>) -> Found {
        (path.to_owned(), data)
    }

    type Found = (String, std::result::Result<Vec<u8>, Status>);

    #[test]
    fn a_drive_answers_until_winfsp_ends_it() {
        let (code, screen, said, seen) = mounted(Plan::Ends, false, ("", ""));
        assert_eq!(code, 3, "{said}");
        assert!(said.contains("WinFsp has ended the drive X:"), "{said}");
        assert!(
            screen.starts_with("X: is there now, read-only."),
            "{screen}"
        );
        assert_eq!(
            seen.found,
            [
                found("\\", Ok(vec![])),
                found("\\d", Ok(vec![])),
                found("\\d\\a", Ok(vec![7; 5000])),
                found("\\d\\gone", Err(Status::IO_ERROR)),
                found("\\empty", Ok(vec![])),
            ]
        );
        assert_eq!(seen.refused, [Status::WRITE_PROTECTED; 15]);
        assert_eq!(seen.serial_number, 0x1234_5678);
        assert!(seen.stopped && seen.deleted);
    }

    #[test]
    fn a_drive_outlives_its_engine() {
        let crash = ("panic", "read /d/a");
        let (code, _, said, seen) = mounted(Plan::Ends, false, crash);
        assert_eq!(code, 3, "{said}");
        assert!(
            said.contains(" It was asked for /d/a. This file gives"),
            "{said}"
        );
        assert_eq!(said.matches("stopped unexpectedly").count(), 1, "{said}");
        assert_eq!(said.matches("not read: /d/gone").count(), 1, "{said}");
        let bad = Err(Status::IO_ERROR);
        assert_eq!(seen.found[2], found("\\d\\a", bad));
        assert_eq!(seen.found[4], found("\\empty", Ok(vec![])));
    }

    #[test]
    fn a_drive_ends_when_its_engine_crashed_too_often() {
        // each at another place, so that none is refused before
        let crashes = ("panic", "read /d/a;attributes /d/gone;attributes /empty");
        let (code, _, said, seen) = mounted(Plan::Stays, false, crashes);
        assert_eq!(code, 6, "{said}");
        assert_eq!(said.matches("stopped unexpectedly").count(), 3, "{said}");
        assert!(seen.stopped && seen.deleted);
    }

    #[test]
    fn a_drive_ends_when_nobody_can_be_told_that_it_is_there() {
        let (code, _, _, seen) = mounted(Plan::Stays, true, ("", ""));
        assert_eq!(code, 3);
        assert!(seen.stopped && seen.deleted);
    }

    #[test]
    fn a_letter_in_use_is_said() {
        let (code, screen, said, seen) = mounted(Plan::LetterTaken, false, ("", ""));
        assert_eq!(code, 3);
        assert!(said.contains("in use already"), "{said}");
        assert_eq!((screen.as_str(), seen.found.len()), ("", 0));
        assert!(seen.deleted);
    }
}

// SPDX-License-Identifier: GPL-2.0
//! The process with the engine of a drive: its start, its end, and the thread that talks with
//! it, as any wait for it can be one without end.

use crate::messages::{Question, Said, Wrong};
use crate::parts::End;
use crate::sieve;
use std::io::{self, Read, Write};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

/// How long an engine may take for its last words, and how long its end is waited for.
/// Windows ends a process only when a stuck read of a broken disk returns.
pub const LAST_WORDS: Duration = Duration::from_secs(2);
pub const ENDING: Duration = Duration::from_secs(5);
/// What an engine is ended for whose answer was wrong, for a report of the fault.
pub const NOT_UNDERSTOOD: &str = "an answer that was not understood";

/// A process with an engine.
pub trait Process: Send {
    fn kill(&mut self);

    /// How it has ended, if it has.
    fn ended(&mut self) -> Option<End>;
}

/// One that was just started, and its stdin and stdout.
pub struct Engine {
    pub to: Box<dyn Write + Send>,
    pub from: Box<dyn Read + Send>,
    pub process: Box<dyn Process>,
}

/// Starts another one.
pub type Start<'a> = &'a mut dyn FnMut() -> io::Result<Engine>;

pub type Shared = Arc<Mutex<Box<dyn Process>>>;

pub fn locked(process: &Shared) -> MutexGuard<'_, Box<dyn Process>> {
    process.lock().unwrap_or_else(PoisonError::into_inner)
}

/// From an engine.
pub enum Heard {
    Said(Said),
    Gone(End),
}

impl Engine {
    /// Passes on what is sent to the first of these to the engine, and what comes of it to
    /// @hear, which says whether anybody still listens; the last is its end.
    pub fn talk(self, hear: impl Fn(Heard) -> bool + Send + 'static) -> (Sender<Question>, Shared) {
        let Engine { to, from, process } = self;
        let process: Shared = Arc::new(Mutex::new(process));
        let (questions, asked) = channel();
        let its = process.clone();
        thread::spawn(move || {
            let why = converse(to, from, &asked, &|said| hear(Heard::Said(said)));
            hear(Heard::Gone(end_of(&its, why)));
        });
        (questions, process)
    }
}

/// Passes @questions on to an engine, and to @say what it says, until one of them is gone;
/// Some if it was the engine. Its first questions wait until it has opened the disk.
fn converse(
    mut to: Box<dyn Write + Send>,
    mut from: Box<dyn Read + Send>,
    questions: &Receiver<Question>,
    say: &dyn Fn(Said) -> bool,
) -> Option<Wrong> {
    let to = &mut *to;
    loop {
        let said = match Said::read(&mut *from, 0) {
            Ok(said) => said,
            Err(wrong) => return Some(wrong),
        };
        let (ready, asks) = match said {
            Said::Ready(_) => (true, false),
            Said::NeedsPassphrase => (false, true),
            Said::Note(_) | Said::Damage(_) => (false, false),
            _ => return Some(Wrong::NotUnderstood),
        };
        if !say(said) {
            return None;
        }
        if asks && questions.recv().ok()?.write(to).is_err() {
            return Some(Wrong::Ended);
        }
        if ready {
            break;
        }
    }
    for question in questions {
        if question.write(to).is_err() {
            return Some(Wrong::Ended);
        }
        let mut open = question.has_answer();
        while open {
            let said = match Said::read(&mut *from, question.room()) {
                Ok(Said::Ready(_) | Said::NeedsPassphrase) => return Some(Wrong::NotUnderstood),
                Ok(said) => said,
                Err(wrong) => return Some(wrong),
            };
            open = matches!(said, Said::Note(_) | Said::Damage(_));
            if !say(said) {
                return None;
            }
        }
    }
    None
}

/// How @process, whose conversation has ended for @why, ends: it is made to if it does not
/// by itself.
fn end_of(process: &Shared, why: Option<Wrong>) -> End {
    let itself = match why {
        Some(Wrong::NotUnderstood) => None,
        _ => ends_within(process, LAST_WORDS),
    };
    itself.unwrap_or_else(|| {
        locked(process).kill();
        ends_within(process, ENDING);
        End::Fault(match why {
            Some(Wrong::NotUnderstood) => NOT_UNDERSTOOD.into(),
            _ => "it did not end".into(),
        })
    })
}

/// How @process ends, if it does within @time.
pub fn ends_within(process: &Shared, time: Duration) -> Option<End> {
    let until = Instant::now() + time;
    loop {
        let end = locked(process).ended();
        if end.is_some() || Instant::now() > until {
            return end;
        }
        thread::sleep(Duration::from_millis(5));
    }
}

/// One that was started by start(): tied to this process, its log through a Sieve.
struct Second {
    child: Child,
    /// Takes whether it crashed, once it has ended; the other says when all is said.
    sieve: Option<(Sender<bool>, Receiver<()>)>,
    end: Option<End>,
    #[cfg(windows)]
    #[allow(dead_code)]
    tie: winfsp::process::Tie,
}

/// Starts @command, whose stderr is for a Sieve if it is @sieved.
pub fn start(mut command: Command, sieved: bool) -> io::Result<Engine> {
    command.stdin(Stdio::piped()).stdout(Stdio::piped());
    if sieved {
        command.stderr(Stdio::piped());
    }
    let mut child = command.spawn()?;
    #[cfg(windows)]
    let tie = {
        use std::os::windows::io::AsHandle;
        winfsp::process::tie(child.as_handle()).inspect_err(|_| {
            let _ = child.kill();
        })?
    };
    let (Some(to), Some(from)) = (child.stdin.take(), child.stdout.take()) else {
        return Err(io::ErrorKind::BrokenPipe.into());
    };
    let sieve = child.stderr.take().map(|said| {
        let (crashed, end) = channel();
        let (done, all_said) = channel();
        let pass = move || {
            let mut sieve = sieve::to_stderr();
            sieve.pass(said);
            sieve.end(end.recv().unwrap_or(false));
            let _ = done.send(());
        };
        thread::spawn(pass);
        (crashed, all_said)
    });
    Ok(Engine {
        to: Box::new(to),
        from: Box::new(from),
        process: Box::new(Second {
            child,
            sieve,
            end: None,
            #[cfg(windows)]
            tie,
        }),
    })
}

impl Process for Second {
    fn kill(&mut self) {
        // one that has ended already is no error
        let _ = self.child.kill();
    }

    fn ended(&mut self) -> Option<End> {
        if self.end.is_none() {
            let status = match self.child.try_wait() {
                Ok(status) => status?,
                Err(why) => {
                    let end = End::Fault(format!("nobody knows how it has ended ({why})"));
                    self.end = Some(end);
                    return self.end.clone();
                }
            };
            let end = End::of(status);
            if let Some((crashed, sieve)) = self.sieve.take() {
                // its last words are said before what is said of its end, unless another
                // process has its stderr too, and keeps it
                let _ = crashed.send(end.is_crash());
                let _ = sieve.recv_timeout(LAST_WORDS);
            }
            self.end = Some(end);
        }
        self.end.clone()
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::front::{Front, PATIENCE};
    use crate::messages::{Facts, Given};
    use crate::parts;
    use crate::report::Report;
    use crate::serve::{Ends, answer};
    use crate::test_tree::TestTree;
    use std::io::{stdin, stdout};
    use winfsp::{Answers, Status};

    /// Stands before the first message: the test's own program prints too.
    const BEGINS: &[u8] = b"here the messages begin\n";
    const RUNS: &str = "BCW_TEST_ENGINE";

    /// The second process of the other tests, which are its first.
    #[test]
    #[ignore = "for the other tests, which start it"]
    fn an_engine() {
        if std::env::var_os(RUNS).is_none() {
            return;
        }
        #[cfg(windows)]
        winfsp::process::leave_ctrl_c().unwrap();
        stdout().write_all(BEGINS).unwrap();
        stdout().flush().unwrap();
        parts::end_on_panic();
        let img = TestTree::new()
            .dir("d")
            .file("d/a", &[7; 5000])
            .no_inode("d/gone")
            .file("empty", b"");
        let facts = Facts {
            size: 1 << 20,
            serial: 0x1234_5678,
            locked: false,
            cut_off: false,
        };
        let ends = Ends {
            from: &mut stdin().lock(),
            to: &mut stdout(),
        };
        let done = answer(&img, facts, &mut |_| None, ends);
        parts::exit_now(i32::from(done.is_err()));
    }

    /// A process that runs an_engine(), and crashes as @how and @at say.
    pub fn engine(how: &str, at: &str) -> io::Result<Engine> {
        let mut command = Command::new(std::env::current_exe()?);
        command
            .args(["--exact", "second::tests::an_engine"])
            .args(["--ignored", "--nocapture", "--test-threads=1"])
            .env(RUNS, "1")
            .env("BCW_TEST_CRASH", how)
            .env("BCW_TEST_CRASH_AT", at);
        let mut engine = start(command, true)?;
        let (mut line, mut byte) = (Vec::new(), [0]);
        while !line.ends_with(BEGINS) {
            engine.from.read_exact(&mut byte)?;
            line.push(byte[0]);
        }
        Ok(engine)
    }

    fn wide(path: &str) -> Vec<u16> {
        path.encode_utf16().collect()
    }

    /// What reading /d/a and then listing /d gives, where an engine does @how at the first; and
    /// what was said.
    fn met(how: &'static str) -> (Result<usize, Status>, bool, String) {
        let mut start = || engine(how, "read /d/a");
        let mut err = Vec::new();
        let mut front = Front::new(&mut start, Report::new(&mut err), PATIENCE);
        assert!(front.open(&mut || Given::Ended).is_ok());
        let user = front.messenger();
        let asking = thread::spawn(move || {
            let (a, info) = user.open(&wide("\\d\\a")).unwrap();
            let read = user.read(a, 0, info.file_size as u32);
            let (dir, _) = user.open(&wide("\\d")).unwrap();
            let listed = user.list(dir, None, 4096).is_ok();
            user.stop();
            (read.map(|data| data.len()), listed)
        });
        let served = front.serve();
        served.wait();
        assert_eq!(served.by_user, Ok(true));
        drop(served);
        let (read, listed) = asking.join().unwrap();
        (read, listed, String::from_utf8(err).unwrap())
    }

    #[test]
    fn a_real_process_answers_and_each_way_to_crash_is_told() {
        let (read, listed, said) = met("");
        assert_eq!((read, listed), (Ok(5000), true), "{said}");
        for (how, why) in [
            ("panic", "The disk may be damaged"),
            ("thread", "The disk may be damaged"),
            // Wine does not end a process for it whose main thread is another (pitfalls.md)
            #[cfg(not(windows))]
            ("stack", "stopped unexpectedly"),
            ("memory", "Perhaps there was not enough memory"),
            ("print", "an answer that was not understood"),
        ] {
            let (read, listed, said) = met(how);
            assert_eq!((read, listed), (Err(Status::IO_ERROR), true), "{how}");
            assert!(said.contains(why), "{how}: {said}");
            assert!(said.contains(" It was asked for /d/a. "), "{how}: {said}");
        }
    }
}

// SPDX-License-Identifier: GPL-2.0
//! `bcw mount`: a drive of Windows, by WinFsp. Its questions come from WinFsp's threads and
//! are answered here one after the other, by the thread that has the engine: what is between
//! them is a channel, in whose place a pipe to another process could be.

use crate::drive::Drive;
use crate::report::Report;
use crate::walk::Tree;
use crate::{host, write_out};
use bcw_core::error::{Class, Error, Result};
use std::io::Write;
use std::path::Path;
use std::sync::mpsc::{Receiver, Sender, SyncSender, channel, sync_channel};
use winfsp::{Answers, FileInfo, Page, Status, Volume, process};

type Answer<T> = std::result::Result<T, Status>;
/// Where the answer goes; whoever asked may be gone.
type To<T> = SyncSender<Answer<T>>;

/// The arguments and answers are those of `Answers`.
enum Question {
    Attributes(Vec<u16>, To<u32>),
    Open(Vec<u16>, To<(u64, FileInfo)>),
    Close(u64),
    Info(u64, To<FileInfo>),
    Read(u64, u64, u32, To<Vec<u8>>),
    List(u64, Option<Vec<u16>>, usize, To<Page>),
    /// By the user, or because WinFsp has ended the drive.
    Stop {
        by_user: bool,
    },
}

struct Messenger(Sender<Question>);

impl Messenger {
    /// The answer to what @question makes of where it is to go. When the drive ends nobody
    /// answers any more.
    fn ask<T>(&self, question: impl FnOnce(To<T>) -> Question) -> Answer<T> {
        let (to, answer) = sync_channel(1);
        self.0.send(question(to)).map_err(|_| Status::REMOVED)?;
        answer.recv().map_err(|_| Status::REMOVED)?
    }
}

impl Answers for Messenger {
    fn attributes(&self, path: &[u16]) -> Answer<u32> {
        self.ask(|to| Question::Attributes(path.to_vec(), to))
    }

    fn open(&self, path: &[u16]) -> Answer<(u64, FileInfo)> {
        self.ask(|to| Question::Open(path.to_vec(), to))
    }

    fn close(&self, file: u64) {
        let _ = self.0.send(Question::Close(file));
    }

    fn info(&self, file: u64) -> Answer<FileInfo> {
        self.ask(|to| Question::Info(file, to))
    }

    fn read(&self, file: u64, at: u64, len: u32) -> Answer<Vec<u8>> {
        self.ask(|to| Question::Read(file, at, len, to))
    }

    fn list(&self, file: u64, after: Option<&[u16]>, room: usize) -> Answer<Page> {
        self.ask(|to| Question::List(file, after.map(<[u16]>::to_vec), room, to))
    }

    fn stopped(&self) {
        let _ = self.0.send(Question::Stop { by_user: false });
    }
}

/// Answers until the drive is to end; whether that is the user's wish.
fn serve(drive: &mut Drive<'_, '_>, questions: &Receiver<Question>) -> bool {
    for question in questions {
        // one who has stopped waiting needs no answer
        let _ = match question {
            Question::Attributes(path, to) => to.send(drive.attributes(&path)).is_ok(),
            Question::Open(path, to) => {
                let opened = drive.open(&path);
                let file = opened.as_ref().map(|o| o.0);
                let there = to.send(opened).is_ok();
                if let (Ok(file), false) = (file, there) {
                    drive.close(file);
                }
                there
            }
            Question::Close(file) => {
                drive.close(file);
                true
            }
            Question::Info(file, to) => to.send(drive.info(file)).is_ok(),
            Question::Read(file, at, len, to) => to.send(drive.read(file, at, len)).is_ok(),
            Question::List(file, after, room, to) => {
                to.send(drive.list(file, after.as_deref(), room)).is_ok()
            }
            Question::Stop { by_user } => return by_user,
        };
    }
    true
}

/// The size of @image, one file or several: that of the drive.
fn size(image: &Path) -> u64 {
    let files = std::env::split_paths(image).filter_map(|f| f.metadata().ok());
    files.map(|f| f.len()).fold(0, u64::saturating_add)
}

/// A drive that is there, and what it asks. The fields are dropped in this order, however
/// mount() ends: the volume waits for WinFsp's threads, and these for an answer, which they
/// only stop to do when nobody can give one any more.
struct Mounted {
    questions: Receiver<Question>,
    #[allow(dead_code)]
    volume: Volume,
}

/// @img, from the file @image and with the number @serial, as drive @letter, until the user ends it.
pub fn mount(
    img: &dyn Tree,
    (image, serial): (&Path, u32),
    letter: char,
    out: &mut dyn Write,
    report: &mut Report<'_>,
) -> Result<()> {
    let (ask, questions) = channel();
    let stop = ask.clone();
    process::on_stop(move || {
        let _ = stop.send(Question::Stop { by_user: true });
    })
    .map_err(|e| host("Ctrl+C", &e))?;
    let volume = Volume::mount(letter, "bcachefs", size(image), serial, Messenger(ask))
        .map_err(|e| Error::new(Class::HostIo, e.to_string()))?;
    let mounted = Mounted { questions, volume };
    let ready = format!(
        "{letter}: is there now, read-only. It stays until you press Ctrl+C here.\n{}\n",
        bcw_core::cli::WINFSP
    );
    write_out(out, ready.as_bytes())?;
    out.flush().map_err(|e| host("standard output", &e))?;

    let mut drive = Drive::new(img, report);
    let by_user = serve(&mut drive, &mounted.questions);
    let left_out = drive.left_out();
    drop(mounted);
    if left_out != 0 {
        report.say(format_args!(
            "left out of the drive: {left_out}, for a name that Windows cannot hold, or as \
             symlinks and special files are not shown yet. Folders that nobody opened are not \
             counted. export copies the files among them, under names that Windows can hold."
        ));
    }
    if !by_user {
        let why = format!("WinFsp has ended the drive {letter}:. Was it removed or updated?");
        return Err(Error::new(Class::HostIo, why));
    }
    write_out(out, format!("{letter}: is gone.\n").as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_tree::TestTree;
    use std::io;
    use std::time::Duration;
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

    /// What a mount that meets @plan leads to, what is on the screen, and what WinFsp's
    /// stand-in has seen. One that does not end fails.
    fn mounted(plan: Plan, fails: bool) -> (Result<()>, String, Seen) {
        let (done, wait) = channel();
        std::thread::spawn(move || {
            let img = TestTree::new()
                .dir("d")
                .file("d/a", &[7; 5000])
                .no_inode("d/gone")
                .file("empty", b"");
            let mut screen = Screen(match fails {
                true => Err(io::ErrorKind::StorageFull.into()),
                false => Ok(String::new()),
            });
            let (mut err, mut result) = (Vec::new(), Ok(()));
            let seen = play(plan, || {
                let mut report = Report::new(&mut err);
                let from = (Path::new("no.img"), 0x1234_5678);
                result = mount(&img, from, 'X', &mut screen, &mut report);
            });
            let _ = done.send((result, screen.0.unwrap_or_default(), seen));
        });
        wait.recv_timeout(Duration::from_secs(60)).unwrap()
    }

    #[test]
    fn a_drive_answers_until_winfsp_ends_it() {
        let (result, screen, seen) = mounted(Plan::Ends, false);
        assert!(
            result
                .unwrap_err()
                .msg
                .contains("WinFsp has ended the drive X:")
        );
        assert!(
            screen.starts_with("X: is there now, read-only."),
            "{screen}"
        );
        let found = |path: &str, data| (path.to_owned(), data);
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
    fn a_drive_ends_when_nobody_can_be_told_that_it_is_there() {
        let (result, _, seen) = mounted(Plan::Stays, true);
        assert_eq!(result.unwrap_err().class, Class::HostIo);
        assert!(seen.stopped && seen.deleted);
    }

    #[test]
    fn a_letter_in_use_is_said() {
        let (result, screen, seen) = mounted(Plan::LetterTaken, false);
        assert!(result.unwrap_err().msg.contains("in use already"));
        assert_eq!((screen.as_str(), seen.found.len()), ("", 0));
        assert!(seen.deleted);
    }
}

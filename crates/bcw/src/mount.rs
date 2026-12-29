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

/// @img, from the file @image, as drive @letter, until the user ends it.
pub fn mount(
    img: &dyn Tree,
    image: &Path,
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
    let volume = Volume::mount(letter, "bcachefs", size(image), Messenger(ask))
        .map_err(|e| Error::new(Class::HostIo, e.to_string()))?;
    let ready = format!(
        "{letter}: is there now, read-only. It stays until you press Ctrl+C here.\n{}\n",
        bcw_core::cli::WINFSP
    );
    write_out(out, ready.as_bytes())?;
    out.flush().map_err(|e| host("standard output", &e))?;

    let mut drive = Drive::new(img, report);
    let by_user = serve(&mut drive, &questions);
    let left_out = drive.left_out();
    // who still waits for an answer gets none, so that the volume can end
    drop(questions);
    drop(volume);
    if left_out != 0 {
        report.say(format_args!(
            "left out of the drive: {left_out}, for a name that Windows cannot hold, or as \
             symlinks and special files are not shown yet. Folders that nobody opened are not \
             counted. export copies such files too."
        ));
    }
    if !by_user {
        let why = format!("WinFsp has ended the drive {letter}:. Was it removed or updated?");
        return Err(Error::new(Class::HostIo, why));
    }
    write_out(out, format!("{letter}: is gone.\n").as_bytes())
}

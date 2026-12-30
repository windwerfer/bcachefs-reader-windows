// SPDX-License-Identifier: GPL-2.0
//! What front.rs is asked, from the threads of WinFsp and that of an engine, one after the
//! other through a channel.

use crate::second::Heard;
use std::sync::mpsc::{Receiver, SyncSender, sync_channel};
use winfsp::{Answers, FileInfo, Page, Status};

/// How many events may wait. Whoever has another waits too.
const EVENTS: usize = 64;

type Answer<T> = std::result::Result<T, Status>;
/// Where the answer goes; whoever asked may be gone.
pub type To<T> = SyncSender<Answer<T>>;

/// The arguments and answers are those of `Answers`.
pub enum Ask {
    Attributes(Vec<u16>, To<u32>),
    Open(Vec<u16>, To<(u64, FileInfo)>),
    Read(u64, u64, u32, To<Vec<u8>>),
    List(u64, Option<Vec<u16>>, usize, To<Page>),
}

impl Ask {
    pub fn refuse(self, why: Status) {
        // one who has stopped waiting needs no answer
        let _ = match self {
            Ask::Attributes(_, to) => to.send(Err(why)).is_ok(),
            Ask::Open(_, to) => to.send(Err(why)).is_ok(),
            Ask::Read(.., to) => to.send(Err(why)).is_ok(),
            Ask::List(.., to) => to.send(Err(why)).is_ok(),
        };
    }
}

pub enum Event {
    Ask(Ask),
    Info(u64, To<FileInfo>),
    Close(u64),
    /// By the user, or because WinFsp has ended the drive.
    Stop {
        by_user: bool,
    },
    /// From the engine that was started as this one.
    Heard(u32, Heard),
}

/// For whoever asks: WinFsp's threads.
#[derive(Clone)]
pub struct Messenger(SyncSender<Event>);

impl Messenger {
    pub fn new() -> (Messenger, Receiver<Event>) {
        let (to, events) = sync_channel(EVENTS);
        (Messenger(to), events)
    }

    /// The answer to what @question makes of where it is to go. When the drive ends nobody
    /// answers any more.
    fn ask<T>(&self, question: impl FnOnce(To<T>) -> Event) -> Answer<T> {
        let (to, answer) = sync_channel(1);
        self.0.send(question(to)).map_err(|_| Status::REMOVED)?;
        answer.recv().map_err(|_| Status::REMOVED)?
    }

    /// Whether anybody listens to what engine @nth says.
    pub fn heard(&self, nth: u32, heard: Heard) -> bool {
        self.0.send(Event::Heard(nth, heard)).is_ok()
    }

    pub fn stop(&self) {
        let _ = self.0.send(Event::Stop { by_user: true });
    }
}

impl Answers for Messenger {
    fn attributes(&self, path: &[u16]) -> Answer<u32> {
        self.ask(|to| Event::Ask(Ask::Attributes(path.to_vec(), to)))
    }

    fn open(&self, path: &[u16]) -> Answer<(u64, FileInfo)> {
        self.ask(|to| Event::Ask(Ask::Open(path.to_vec(), to)))
    }

    fn close(&self, file: u64) {
        let _ = self.0.send(Event::Close(file));
    }

    fn info(&self, file: u64) -> Answer<FileInfo> {
        self.ask(|to| Event::Info(file, to))
    }

    fn read(&self, file: u64, at: u64, len: u32) -> Answer<Vec<u8>> {
        self.ask(|to| Event::Ask(Ask::Read(file, at, len, to)))
    }

    fn list(&self, file: u64, after: Option<&[u16]>, room: usize) -> Answer<Page> {
        let after = after.map(<[u16]>::to_vec);
        self.ask(|to| Event::Ask(Ask::List(file, after, room, to)))
    }

    fn stopped(&self) {
        let _ = self.0.send(Event::Stop { by_user: false });
    }
}

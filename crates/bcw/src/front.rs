// SPDX-License-Identifier: GPL-2.0
//! The half of a drive that Windows talks to. It has no engine: it passes each question on to
//! a process that has one (serve.rs), one after the other, and starts another if that one
//! crashes. What was asked then is not asked again, as Explorer, previews and virus scanners
//! do so by themselves; a third crash ends the drive. What the user is to hear is counted
//! here, so that none of it is lost with an engine, or said twice.

use crate::asked::{Ask, Event, Messenger};
use crate::damage::Damage;
use crate::drive::HANDED_OUT;
use crate::kept::{Found, Known, Noted, Refused, names, shown};
use crate::messages::{Facts, Given, Question, Said};
use crate::parts::{End, crashed};
use crate::report::Report;
use crate::second::{
    ENDING, Heard, LAST_WORDS, NOT_UNDERSTOOD, Shared, Start, ends_within, locked,
};
use bcw_core::error::{Class, Error, Result};
use std::collections::{HashMap, VecDeque};
use std::io;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};
use winfsp::{FileInfo, Page, Status};

/// After how long without an answer it is said that there is none: as the kernel of Linux
/// does for a task that is blocked.
pub const PATIENCE: Duration = Duration::from_secs(120);
/// How often the engine of one drive may crash: with the last of them the drive ends.
const CRASHES: u32 = 3;

/// A file that Windows has open.
struct File {
    path: Vec<u16>,
    info: FileInfo,
}

/// The engine that answers now.
struct Live {
    nth: u32,
    questions: Sender<Question>,
    process: Shared,
    ready: bool,
}

/// What the engine was asked last, and has not answered.
struct Current {
    ask: Ask,
    path: Vec<u16>,
    since: Instant,
    /// It was said that there is no answer.
    told: bool,
    /// It is opening the file that is asked for, which it does not know yet.
    opening: bool,
}

/// Why a drive ends.
enum Over {
    Stopped { by_user: bool },
    Failed(Error),
}

/// What came of asking an engine for its last words; with the path that it still had to
/// answer for.
enum Last {
    Said,
    Ended(Option<String>, End),
    Nothing(Option<String>),
}

/// Why there is no drive.
pub enum NotOpened {
    /// No process could be started.
    NotStarted(io::Error),
    /// It has ended, and said why if it could.
    Ended(End),
}

pub struct Front<'a, 'r> {
    start: Start<'a>,
    report: Report<'r>,
    patience: Duration,
    events: Receiver<Event>,
    messenger: Messenger,
    engine: Option<Live>,
    started: u32,
    crashes: u32,
    facts: Option<Facts>,
    files: HashMap<u64, File>,
    opened: u64,
    waiting: VecDeque<Ask>,
    current: Option<Current>,
    refused: Refused,
    noted: Noted,
    known: Known,
}

impl<'a, 'r> Front<'a, 'r> {
    /// For engines that @start starts. What is to be said goes to @report, also that there
    /// was no answer for @patience.
    pub fn new(start: Start<'a>, report: Report<'r>, patience: Duration) -> Self {
        let (messenger, events) = Messenger::new();
        Front {
            start,
            report,
            patience,
            events,
            messenger,
            engine: None,
            started: 0,
            crashes: 0,
            facts: None,
            files: HashMap::new(),
            opened: 0,
            waiting: VecDeque::new(),
            current: None,
            refused: Refused::default(),
            noted: Noted::default(),
            known: Known::default(),
        }
    }

    pub fn messenger(&self) -> Messenger {
        self.messenger.clone()
    }

    /// Has the first engine open the disk; it may want a passphrase, which @ask_user gives.
    pub fn open(
        &mut self,
        ask_user: &mut dyn FnMut() -> Given,
    ) -> std::result::Result<Facts, NotOpened> {
        self.start().map_err(NotOpened::NotStarted)?;
        loop {
            // it cannot be closed: this has an end for others
            let Ok(Event::Heard(_, heard)) = self.events.recv() else {
                continue;
            };
            match heard {
                Heard::Said(Said::NeedsPassphrase) => self.send(Question::Passphrase(ask_user())),
                Heard::Said(Said::Ready(facts)) => {
                    self.facts = Some(facts);
                    if let Some(live) = &mut self.engine {
                        live.ready = true;
                    }
                    return Ok(facts);
                }
                Heard::Said(Said::Note(note)) => self.noted.note(note, &mut self.report),
                Heard::Said(Said::Damage(damage)) => self.noted.damage(damage),
                // converse() lets no other pass before it is ready
                Heard::Said(_) => {}
                Heard::Gone(end) => return Err(NotOpened::Ended(end)),
            }
        }
    }

    fn start(&mut self) -> io::Result<()> {
        let (nth, messenger) = (self.started, self.messenger.clone());
        let hear = move |heard| messenger.heard(nth, heard);
        let (questions, process) = (self.start)()?.talk(hear);
        self.started += 1;
        self.engine = Some(Live {
            nth,
            questions,
            process,
            ready: false,
        });
        // or it would look at them when their directory is listed
        for path in self.refused.paths() {
            self.send(Question::Refuse(path));
        }
        Ok(())
    }

    fn send(&self, question: Question) {
        if let Some(live) = &self.engine {
            // if nobody takes it any more, Gone is on its way
            let _ = live.questions.send(question);
        }
    }

    /// Answers until the drive is to end. Then nobody is waiting for an answer any more, nor
    /// gets one.
    pub fn serve(mut self) -> Served<'r> {
        let over = loop {
            if let Err(over) = self.next() {
                break over;
            }
        };
        if matches!(over, Over::Stopped { .. }) {
            self.last_words();
        }
        self.end(over)
    }

    /// Ends all without a drive, for @why.
    pub fn give_up(self, why: Error) -> Served<'r> {
        self.end(Over::Failed(why))
    }

    fn end(mut self, over: Over) -> Served<'r> {
        let process = self.engine.take().map(|live| live.process);
        if let Some(process) = &process {
            locked(process).kill();
        }
        Served {
            by_user: match over {
                Over::Stopped { by_user } => Ok(by_user),
                Over::Failed(why) => Err(why),
            },
            report: self.report,
            left_out: self.noted.left_out,
            crashed: self.crashes != 0,
            refused: self.refused.shown,
            damage: self.noted.damage,
            cut_off: self.facts.is_some_and(|f| f.cut_off),
            process,
        }
    }

    /// One step.
    fn next(&mut self) -> std::result::Result<(), Over> {
        if self.current.is_none()
            && let Some(ask) = self.waiting.pop_front()
        {
            return self.begin(ask);
        }
        let event = match &self.current {
            Some(Current {
                since, told: false, ..
            }) => {
                let left = self.patience.saturating_sub(since.elapsed());
                // also if there are always notes, which are no answer
                if left.is_zero() {
                    self.say_slow();
                    return Ok(());
                }
                self.events.recv_timeout(left)
            }
            _ => self
                .events
                .recv()
                .map_err(|_| RecvTimeoutError::Disconnected),
        };
        match event {
            Err(_) => self.say_slow(),
            Ok(Event::Ask(ask)) => self.waiting.push_back(ask),
            Ok(Event::Info(file, to)) => {
                let info = self.files.get(&file).map(|f| f.info);
                let _ = to.send(info.ok_or(Status::INVALID_HANDLE));
            }
            Ok(Event::Close(file)) => {
                self.files.remove(&file);
            }
            Ok(Event::Stop { by_user }) => return Err(Over::Stopped { by_user }),
            Ok(Event::Heard(nth, heard)) => {
                let live = self.engine.as_ref().is_some_and(|live| live.nth == nth);
                match heard {
                    _ if !live => {}
                    Heard::Said(said) => return self.hear(said),
                    Heard::Gone(end) => return self.gone(&end),
                }
            }
        }
        Ok(())
    }

    fn say_slow(&mut self) {
        if let Some(current) = &mut self.current {
            current.told = true;
            let line = format!(
                "No answer for {} seconds: {}. A slow disk can take that long. Ctrl+C ends the \
                 drive.",
                self.patience.as_secs(),
                shown(&current.path)
            );
            self.report.say(line);
        }
    }

    /// @ask is next. What needs no engine is answered here.
    fn begin(&mut self, ask: Ask) -> std::result::Result<(), Over> {
        let path = match &ask {
            Ask::Attributes(path, _) | Ask::Open(path, _) => path.clone(),
            Ask::Read(file, ..) | Ask::List(file, ..) => {
                let Some(file) = self.files.get(file) else {
                    ask.refuse(Status::INVALID_HANDLE);
                    return Ok(());
                };
                let is_dir = file.info.attributes == winfsp::ATTRIBUTE_DIRECTORY;
                let why = match &ask {
                    Ask::Read(..) if is_dir => Some(Status::INVALID_DEVICE_REQUEST),
                    Ask::Read(_, at, ..) if *at >= file.info.file_size => Some(Status::END_OF_FILE),
                    Ask::List(..) if !is_dir => Some(Status::NOT_A_DIRECTORY),
                    _ => None,
                };
                if let Some(why) = why {
                    ask.refuse(why);
                    return Ok(());
                }
                file.path.clone()
            }
        };
        if self.refused.has(&ask, &path) {
            ask.refuse(Status::IO_ERROR);
            return Ok(());
        }
        let Some(ask) = self.answer_known(ask) else {
            return Ok(());
        };
        // one that ended while nobody asked: this question has nothing to do with it
        let ended = |live: &Live| locked(&live.process).ended().filter(|_| live.ready);
        if let Some(end) = self.engine.as_ref().and_then(ended)
            && let Err(over) = self.gone(&end)
        {
            ask.refuse(Status::IO_ERROR);
            return Err(over);
        }
        if self.engine.is_none()
            && let Err(why) = self.start()
        {
            ask.refuse(Status::IO_ERROR);
            let why = format!("The part that reads the disk cannot be started again: {why}");
            return Err(Over::Failed(Error::new(Class::HostIo, why)));
        }
        self.current = Some(Current {
            ask,
            path,
            since: Instant::now(),
            told: false,
            opening: false,
        });
        self.pass_on();
        Ok(())
    }

    /// Answers @ask if the engine need not be asked, or gives it back.
    fn answer_known(&mut self, ask: Ask) -> Option<Ask> {
        let (Ask::Attributes(path, _) | Ask::Open(path, _)) = &ask else {
            return Some(ask);
        };
        let Some(Found { info, .. }) = self.known.get(path) else {
            return Some(ask);
        };
        self.found(ask, info);
        None
    }

    /// Tells who asked @ask for a path that @info is there.
    fn found(&mut self, ask: Ask, info: FileInfo) {
        // one who has stopped waiting needs no answer
        let _ = match ask {
            Ask::Attributes(_, to) => to.send(Ok(info.attributes)).is_ok(),
            Ask::Open(path, to) => {
                self.opened += 1;
                self.files.insert(self.opened, File { path, info });
                to.send(Ok((self.opened, info))).is_ok()
            }
            other => {
                other.refuse(Status::INTERNAL_ERROR);
                false
            }
        };
    }

    /// Keeps that @path is @found, for which the engine may have to close others.
    fn keep(&mut self, path: &[u16], found: Found) {
        for Found { there, .. } in self.known.keep(path, found) {
            if there.0 == found.there.0 {
                self.send(Question::Close(there.1));
            }
        }
    }

    /// The current question to the engine: first to open the file that it is about, if that
    /// one does not know it.
    fn pass_on(&mut self) {
        let (Some(current), Some(live)) = (&mut self.current, &self.engine) else {
            return;
        };
        let there = || {
            let (nth, file) = self.known.get(&current.path)?.there;
            (nth == live.nth).then_some(file)
        };
        let question = match &current.ask {
            Ask::Attributes(path, _) | Ask::Open(path, _) => Some(Question::Open(path.clone())),
            Ask::Read(_, at, len, _) => there().map(|file| Question::Read {
                file,
                at: *at,
                len: *len,
            }),
            Ask::List(_, after, room, _) => there().map(|file| Question::List {
                file,
                after: after.clone(),
                room: *room,
            }),
        };
        current.opening = question.is_none();
        let question = question.unwrap_or_else(|| Question::Open(current.path.clone()));
        self.send(question);
    }

    fn hear(&mut self, said: Said) -> std::result::Result<(), Over> {
        match said {
            Said::Note(note) => self.noted.note(note, &mut self.report),
            Said::Damage(damage) => self.noted.damage(damage),
            Said::Ready(facts) => {
                let same = |f: &Facts| (f.size, f.serial) == (facts.size, facts.serial);
                if !self.facts.as_ref().is_some_and(same) {
                    let why = "It is not the same disk any more, so the drive has ended.";
                    return Err(Over::Failed(Error::new(Class::Open, why)));
                }
                if let Some(live) = &mut self.engine {
                    live.ready = true;
                }
            }
            answer => {
                let current = self.current.take();
                if let Some(Err(current)) = current.map(|c| self.answered(c, answer)) {
                    self.current = Some(*current);
                    return self.gone(&End::Fault(NOT_UNDERSTOOD.into()));
                }
            }
        }
        Ok(())
    }

    /// Gives @answer to who asked @current, or that back if this cannot be the answer.
    fn answered(
        &mut self,
        mut current: Current,
        answer: Said,
    ) -> std::result::Result<(), Box<Current>> {
        let nth = self.engine.as_ref().map_or(0, |live| live.nth);
        if current.opening {
            let (Ask::Read(file, ..) | Ask::List(file, ..)) = &current.ask else {
                return Err(Box::new(current));
            };
            let file = self.files.get(file);
            let what = |i: &FileInfo| (i.attributes, i.file_size);
            match (answer, file) {
                (Said::Opened(there, info), Some(f)) if what(&info) == what(&f.info) => {
                    let info = f.info;
                    let there = (nth, there);
                    self.keep(&current.path, Found { info, there });
                    current.opening = false;
                    self.current = Some(current);
                    self.pass_on();
                }
                // it was there, so that it is not is an error too; or it was closed
                (Said::Opened(..) | Said::Refused(_), _) => current.ask.refuse(Status::IO_ERROR),
                _ => return Err(Box::new(current)),
            }
            return Ok(());
        }
        // one who has stopped waiting needs no answer
        let _ = match (&current.ask, answer) {
            (Ask::Attributes(..) | Ask::Open(..), Said::Opened(there, mut info)) => {
                renumber(&mut info, nth);
                let there = (nth, there);
                self.keep(&current.path, Found { info, there });
                self.found(current.ask, info);
                true
            }
            (Ask::Read(file, at, len, to), Said::Data(data)) => {
                let size = self.files.get(file).map(|f| f.info.file_size);
                let left = size.map(|size| size.saturating_sub(*at).min((*len).into()));
                if left.is_some_and(|left| left != data.len() as u64) {
                    return Err(Box::new(current));
                }
                to.send(Ok(data)).is_ok()
            }
            (Ask::List(_, after, _, to), Said::Page(mut page)) if in_order(after, &page) => {
                page.entries
                    .iter_mut()
                    .for_each(|e| renumber(&mut e.info, nth));
                to.send(Ok(page)).is_ok()
            }
            (Ask::Read(.., to), Said::Refused(Status::IO_ERROR)) => {
                to.send(Err(Status::IO_ERROR)).is_ok()
            }
            (Ask::Attributes(..) | Ask::Open(..) | Ask::List(..), Said::Refused(why)) => {
                current.ask.refuse(why);
                true
            }
            _ => return Err(Box::new(current)),
        };
        Ok(())
    }

    /// The engine has ended so, or is to be ended for that.
    fn gone(&mut self, end: &End) -> std::result::Result<(), Over> {
        let Some(live) = self.engine.take() else {
            return Ok(());
        };
        locked(&live.process).kill();
        let asked = self.current.take();
        if *end == End::Stopped(End::CTRL_C) {
            return Err(Over::Stopped { by_user: true });
        }
        let suspect = asked.map(|current| {
            let (path, only_data) = (current.path, matches!(current.ask, Ask::Read(..)));
            current.ask.refuse(Status::IO_ERROR);
            (path, only_data && !current.opening)
        });
        let over = |class, text| Err(Over::Failed(Error::new(class, text)));
        let end = match end {
            End::Ours(code) if !live.ready => {
                let why = "The disk could not be opened again, so the drive has ended.";
                return over(Class::of_code(*code).unwrap_or(Class::Read), why.to_owned());
            }
            End::Ours(code) => &End::Fault(format!("exit code {code}")),
            end => end,
        };
        if !live.ready {
            let why = " That was while it opened the disk again, so the drive has ended.";
            return over(Class::Read, crashed(end, why));
        }

        self.crashes += 1;
        let (mut asked, mut refused, mut root) = (String::new(), "", false);
        if let Some((path, only_data)) = suspect {
            let names = names(&path);
            root = names.is_empty();
            let shown = shown(&path);
            asked = format!(" It was asked for {shown}.");
            self.refused.shown.push(shown);
            refused = match only_data {
                true => " This file gives",
                false => " This, and what is in it if it is a folder, gives",
            };
            match only_data {
                true => self.refused.data.push(names),
                false => self.refused.all.push(names),
            }
        }
        let last = if self.facts.is_some_and(|f| f.locked) {
            " The disk is encrypted and is not opened again without you, so the drive has ended."
        } else if self.crashes == CRASHES {
            " That was the third time, so the drive has ended."
        } else if root {
            " That is all of the disk, so the drive has ended."
        } else {
            if !refused.is_empty() {
                asked += refused;
                asked += " an error from now on. To try it again, end the drive with Ctrl+C and \
                          make it again.";
            }
            asked += " The rest of the drive goes on.";
            self.report.say(crashed(end, &asked));
            return Ok(());
        };
        over(Class::Read, crashed(end, &(asked + last)))
    }

    /// The drive is to end: what the engine still has to say, if it does so soon. That it
    /// crashed until then is said too.
    fn last_words(&mut self) {
        self.waiting.clear();
        let asked = self.current.take().map(|current| shown(&current.path));
        let Some(live) = self.engine.as_ref().filter(|live| live.ready) else {
            return;
        };
        let (nth, process) = (live.nth, live.process.clone());
        self.send(Question::Damage);
        let (asked, end) = match self.last_answer(nth, asked) {
            Last::Said | Last::Ended(_, End::Stopped(End::CTRL_C)) => return,
            Last::Ended(asked, end) => (asked, Some(end)),
            // perhaps nobody has heard yet that it has ended
            Last::Nothing(asked) => (asked, locked(&process).ended()),
        };
        let Some(end) = end else {
            let line = "The part that reads the disk did not answer any more at the end, so \
                        what it knew of damage may not all be said.";
            return self.report.say(line);
        };
        self.crashes += 1;
        let end = match end {
            End::Ours(code) => End::Fault(format!("exit code {code}")),
            end => end,
        };
        let at = asked
            .as_ref()
            .map(|path| format!(" It was asked for {path}."));
        let more = " That was at the end of the drive: what it knew of damage may not all be said.";
        self.report
            .say(crashed(&end, &(at.unwrap_or_default() + more)));
        self.refused.shown.extend(asked);
    }

    /// What engine @nth does when it is asked for its last words. It may have to answer for
    /// the path @asked first.
    fn last_answer(&mut self, nth: u32, mut asked: Option<String>) -> Last {
        let until = Instant::now() + LAST_WORDS;
        loop {
            // also if there is always another message
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Last::Nothing(asked);
            }
            let Ok(event) = self.events.recv_timeout(left) else {
                continue;
            };
            match event {
                Event::Heard(n, Heard::Said(said)) if n == nth => match said {
                    Said::Note(note) => self.noted.note(note, &mut self.report),
                    Said::Damage(damage) => self.noted.damage(damage),
                    _ if asked.is_some() => asked = None,
                    Said::NoMore => return Last::Said,
                    _ => return Last::Ended(None, End::Fault(NOT_UNDERSTOOD.into())),
                },
                Event::Heard(n, Heard::Gone(end)) if n == nth => return Last::Ended(asked, end),
                _ => {}
            }
        }
    }
}

/// What is left of a Front whose drive is to end.
pub struct Served<'r> {
    /// Whether the user wanted that, and not WinFsp; or why it could not go on.
    pub by_user: Result<bool>,
    pub report: Report<'r>,
    /// How many entries of the directories that somebody looked at the drive did not show.
    pub left_out: u64,
    /// Whether an engine has ended before the drive did.
    crashed: bool,
    /// What was asked for then, for a message.
    refused: Vec<String>,
    pub damage: Option<Damage>,
    pub cut_off: bool,
    process: Option<Shared>,
}

impl Served<'_> {
    /// An error if an engine has crashed: not all may have been read.
    pub fn all_read(&self) -> Result<()> {
        let why = match &self.refused[..] {
            [] if !self.crashed => return Ok(()),
            [] => "the part that reads the disk stopped before the drive ended".to_owned(),
            all => format!(
                "not read, as the part that reads the disk stopped at it: {}",
                all.join(", ")
            ),
        };
        Err(Error::new(Class::Read, why))
    }

    /// Waits for the end of the engine, which was killed, but not for ever.
    pub fn wait(&self) {
        if let Some(process) = &self.process {
            ends_within(process, ENDING);
        }
    }
}

/// The numbers that an engine hands out are its own: each has others, or two files would
/// have one.
fn renumber(info: &mut FileInfo, nth: u32) {
    if info.index_number >= HANDED_OUT {
        info.index_number = info.index_number.wrapping_add(u64::from(nth) << 40);
    }
}

/// Whether the entries of @page come after @after, each after the one before it: else
/// somebody could list the directory for ever.
fn in_order(after: &Option<Vec<u16>>, page: &Page) -> bool {
    const DOT: u16 = b'.' as u16;
    let rank = |name: &[u16]| match name {
        [DOT] => 0,
        [DOT, DOT] => 1,
        _ => 2,
    };
    let names = page.entries.iter().map(|e| &e.name[..]);
    let all: Vec<_> = after.as_deref().into_iter().chain(names).collect();
    all.windows(2)
        .all(|two| (rank(two[0]), two[0]) < (rank(two[1]), two[1]))
}

#[cfg(test)]
#[path = "front_tests.rs"]
mod tests;

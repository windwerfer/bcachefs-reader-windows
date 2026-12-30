// SPDX-License-Identifier: GPL-2.0
//! The front against made engines: threads that answer from a test's tree until they do what
//! the test wants.

use super::*;
use crate::messages::{Note, What, Wrong};
use crate::second::{Engine, Process};
use crate::serve::{Ends, answer};
use crate::test_tree::TestTree;
use std::io::{PipeReader, PipeWriter, Read, Write, pipe};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::channel;
use std::sync::{Arc, Mutex};
use std::thread;
use winfsp::{ATTRIBUTE_DIRECTORY, ATTRIBUTE_NORMAL, Answers};

type Answer<T> = std::result::Result<T, Status>;

/// What a made engine does when it is asked.
enum Does {
    Answers,
    Ends(End),
    Hangs,
    /// It does not even end when it is killed.
    HangsForGood,
    Says(Vec<u8>),
    /// The same until it is killed.
    Repeats(Vec<u8>),
}

/// By the number of the engine and what is asked, as `read /d/a`; at its start `start`.
type Script = Arc<dyn Fn(u32, &str) -> Does + Send + Sync>;

#[derive(Clone, Default)]
struct Made {
    killed: Arc<AtomicBool>,
    for_good: Arc<AtomicBool>,
    end: Arc<Mutex<Option<End>>>,
}

impl Made {
    fn ends(&self, end: End) {
        self.end.lock().unwrap().get_or_insert(end);
    }

    fn wait_to_be_killed(&self) {
        while !self.killed.load(Ordering::SeqCst) || self.for_good.load(Ordering::SeqCst) {
            thread::sleep(Duration::from_millis(1));
        }
        self.ends(End::Stopped(137));
    }
}

impl Process for Made {
    fn kill(&mut self) {
        self.killed.store(true, Ordering::SeqCst);
    }

    fn ended(&mut self) -> Option<End> {
        self.end.lock().unwrap().clone()
    }
}

/// The questions on their way to an engine, of which some meet the script.
struct Watched {
    nth: u32,
    script: Script,
    made: Made,
    from: PipeReader,
    to: PipeWriter,
    /// By the numbers that the engine gave.
    opened: Vec<String>,
    ahead: Vec<u8>,
}

impl Watched {
    /// Whether the engine goes on.
    fn does(&mut self, asked: &str) -> Option<bool> {
        match (self.script)(self.nth, asked) {
            Does::Answers => return Some(true),
            Does::Ends(end) => self.made.ends(end),
            Does::Hangs => self.made.wait_to_be_killed(),
            Does::HangsForGood => {
                self.made.for_good.store(true, Ordering::SeqCst);
                self.made.wait_to_be_killed();
            }
            Does::Repeats(bytes) => {
                while !self.made.killed.load(Ordering::SeqCst) {
                    let _ = self.to.write_all(&bytes);
                }
                self.made.ends(End::Stopped(137));
            }
            Does::Says(bytes) => {
                let _ = self.to.write_all(&bytes);
                return Some(false);
            }
        }
        None
    }

    fn asked(&mut self, question: &Question) -> String {
        let path = |path: &[u16]| String::from_utf16_lossy(path).replace('\\', "/");
        let opened = |file: &u64| self.opened[*file as usize - 1].clone();
        match question {
            Question::Open(p) => {
                self.opened.push(path(p));
                format!("open {}", path(p))
            }
            Question::Read { file, .. } => format!("read {}", opened(file)),
            Question::List { file, .. } => format!("list {}", opened(file)),
            Question::Close(_) => "close".into(),
            Question::Damage => "damage".into(),
            Question::Refuse(p) => format!("refuse {}", path(p)),
            _ => "other".into(),
        }
    }
}

impl Read for Watched {
    fn read(&mut self, to: &mut [u8]) -> io::Result<usize> {
        while self.ahead.is_empty() {
            let Ok(Some(question)) = Question::read(&mut self.from) else {
                return Ok(0);
            };
            let asked = self.asked(&question);
            match self.does(&asked) {
                Some(true) => question.write(&mut self.ahead)?,
                Some(false) => {}
                None => return Ok(0),
            }
        }
        let n = to.len().min(self.ahead.len());
        to[..n].copy_from_slice(&self.ahead[..n]);
        self.ahead.drain(..n);
        Ok(n)
    }
}

fn tree() -> TestTree {
    TestTree::new()
        .dir("d")
        .file("d/a", &[7; 5000])
        .file("d/b", b"beta")
        .no_inode("d/gone")
        .symlink("d/link", "a")
        .file("z", b"last")
        .dir("s")
        .subvolume("s")
        .file("s/one", b"1")
        .file("s/two", b"2")
}

const FACTS: Facts = Facts {
    size: 1 << 30,
    serial: 0x1234_5678,
    locked: false,
    cut_off: false,
};

struct Setup {
    script: Script,
    facts: fn(u32) -> Facts,
    /// By the number of the engine, and how often it has looked for some before.
    damage: fn(u32, u32) -> Option<Damage>,
    patience: Duration,
    made: Mutex<Vec<Made>>,
}

impl Setup {
    fn new(script: impl Fn(u32, &str) -> Does + Send + Sync + 'static) -> Self {
        Setup {
            script: Arc::new(script),
            facts: |_| FACTS,
            damage: |_, _| None,
            patience: PATIENCE,
            made: Mutex::default(),
        }
    }

    /// Engine @nth.
    fn engine(&self, nth: u32) -> io::Result<Engine> {
        let ((front_from, mut to), (from, front_to)) = (pipe()?, pipe()?);
        let made = Made::default();
        self.made.lock().unwrap().push(made.clone());
        let mut watched = Watched {
            nth,
            script: self.script.clone(),
            made: made.clone(),
            from,
            to: to.try_clone()?,
            opened: Vec::new(),
            ahead: Vec::new(),
        };
        let (facts, damage, its) = ((self.facts)(nth), self.damage, made.clone());
        thread::spawn(move || {
            if watched.does("start") != Some(true) {
                return;
            }
            let ends = Ends {
                from: &mut watched,
                to: &mut to,
            };
            let mut looked = 0;
            let mut news = |_| {
                looked += 1;
                damage(nth, looked - 1)
            };
            let _ = answer(&tree(), facts, &mut news, ends);
            its.ends(End::Ours(0));
        });
        Ok(Engine {
            to: Box::new(front_to),
            from: Box::new(front_from),
            process: Box::new(made),
        })
    }
}

/// How a drive came to its end.
struct Ended {
    by_user: Result<bool>,
    /// All that was said, with that at the end.
    said: String,
    left_out: u64,
    all_read: Result<()>,
    engines: u32,
}

impl Ended {
    fn why(&self) -> &str {
        &self.by_user.as_ref().unwrap_err().msg
    }
}

/// What @asks gets of a drive with the engines of @setup, which it ends with stop(); and the
/// end. A drive that does not end fails.
fn drive<T: Send + 'static>(
    setup: Setup,
    asks: impl FnOnce(&Messenger) -> T + Send + 'static,
) -> (T, Ended) {
    let (done, wait) = channel();
    thread::spawn(move || {
        let (mut err, engines) = (Vec::new(), AtomicU32::new(0));
        let mut start = || setup.engine(engines.fetch_add(1, Ordering::SeqCst));
        let mut front = Front::new(&mut start, Report::new(&mut err), setup.patience);
        let facts = front.open(&mut || Given::Ended).ok();
        assert_eq!(facts, Some((setup.facts)(0)));
        let user = front.messenger();
        let asking = thread::spawn(move || {
            let got = asks(&user);
            user.stop();
            got
        });
        let served = front.serve();
        let got = asking.join().unwrap();
        served.wait();
        let made = setup.made.lock().unwrap();
        assert!(made.iter().all(|m| m.killed.load(Ordering::SeqCst)));
        let all_read = served.all_read();
        let Served {
            by_user,
            mut report,
            left_out,
            damage,
            cut_off,
            ..
        } = served;
        let last = report.end(by_user.clone().map(drop), damage, cut_off);
        let last = last.err().map_or(String::new(), |e| format!("bcw: {e}\n"));
        let said = String::from_utf8(err).unwrap() + &last;
        let ended = Ended {
            by_user,
            said,
            left_out,
            all_read,
            engines: engines.into_inner(),
        };
        let _ = done.send((got, ended));
    });
    wait.recv_timeout(Duration::from_secs(60)).unwrap()
}

fn wide(path: &str) -> Vec<u16> {
    path.encode_utf16().collect()
}

fn read(user: &Messenger, path: &str) -> Answer<Vec<u8>> {
    let (file, info) = user.open(&wide(path))?;
    let data = user.read(file, 0, info.file_size as u32);
    user.close(file);
    data
}

fn list(user: &Messenger, path: &str) -> Answer<Vec<String>> {
    let (dir, _) = user.open(&wide(path))?;
    let page = user.list(dir, None, 4096);
    user.close(dir);
    let names = page?.entries.into_iter();
    Ok(names
        .map(|e| String::from_utf16(&e.name).unwrap())
        .collect())
}

/// The end of a drive whose engine crashed at @path.
fn not_read(path: &str) -> Result<()> {
    let why = format!("not read, as the part that reads the disk stopped at it: {path}");
    Err(Error::new(Class::Read, why))
}

/// How often each engine was asked each thing.
type Asked = Arc<Mutex<HashMap<String, u32>>>;

fn fault() -> Does {
    Does::Ends(End::Fault("signal 11".into()))
}

const BAD: Status = Status::IO_ERROR;
const CRASHED: &str = "The part that reads the disk has stopped unexpectedly. The disk may be \
                       damaged, or this is a fault in the program. Nothing on the disk was changed.";

#[test]
fn a_drive_without_a_crash_answers_from_one_engine() {
    let ((data, names, info), end) = drive(Setup::new(|_, _| Does::Answers), |user| {
        let (file, opened) = user.open(&wide("\\d\\b")).unwrap();
        assert_eq!(user.info(file), Ok(opened));
        user.close(file);
        assert_eq!(user.info(file), Err(Status::INVALID_HANDLE));
        assert_eq!(user.read(file, 0, 1), Err(Status::INVALID_HANDLE));
        let (file, _) = user.open(&wide("\\d\\b")).unwrap();
        assert_eq!(user.read(file, 4, 1), Err(Status::END_OF_FILE));
        assert_eq!(user.read(file, 3, 9), Ok(b"a".to_vec()));
        assert_eq!(user.list(file, None, 99), Err(Status::NOT_A_DIRECTORY));
        let (root, _) = user.open(&wide("\\")).unwrap();
        assert_eq!(user.read(root, 0, 1), Err(Status::INVALID_DEVICE_REQUEST));
        assert_eq!(user.attributes(&wide("\\x")), Err(Status::NAME_NOT_FOUND));
        let kinds = ["\\d", "\\z"].map(|path| user.attributes(&wide(path)));
        (read(user, "\\d\\a"), list(user, "\\d"), kinds)
    });
    assert_eq!(data, Ok(vec![7; 5000]));
    assert_eq!(names.unwrap(), [".", "..", "a", "b", "gone"]);
    assert_eq!(info, [Ok(ATTRIBUTE_DIRECTORY), Ok(ATTRIBUTE_NORMAL)]);
    assert_eq!((end.by_user.is_ok(), end.engines), (true, 1));
    assert_eq!(end.left_out, 1);
    assert!(!end.said.contains("stopped"), "{}", end.said);
}

#[test]
fn what_is_known_is_not_asked_again() {
    let asked = Asked::default();
    let count = asked.clone();
    let setup = Setup::new(move |_, what| {
        *count.lock().unwrap().entry(what.into()).or_default() += 1;
        Does::Answers
    });
    let ((), end) = drive(setup, |user| {
        for _ in 0..5 {
            assert_eq!(user.attributes(&wide("\\z")), Ok(ATTRIBUTE_NORMAL));
            let (file, info) = user.open(&wide("\\z")).unwrap();
            assert_eq!((info.file_size, user.info(file)), (4, Ok(info)));
            user.close(file);
        }
        assert_eq!(read(user, "\\z"), Ok(b"last".to_vec()));
        // and more than are kept
        for n in 0..2500 {
            let path = "\\".repeat(n % 1250 + 2) + "z";
            assert_eq!(user.attributes(&wide(&path)), Ok(ATTRIBUTE_NORMAL));
        }
    });
    assert_eq!(end.by_user, Ok(true));
    let asked = asked.lock().unwrap();
    assert_eq!((asked["open /z"], asked["read /z"]), (1, 1));
    // twice there was no more room
    assert_eq!(asked["close"], 2000);
}

#[test]
fn a_file_at_which_the_engine_crashed_is_not_read_again_and_the_drive_goes_on() {
    let setup = Setup::new(|_, asked| match asked {
        "read /d/a" => fault(),
        _ => Does::Answers,
    });
    let ((), end) = drive(setup, |user| {
        // one that was open before
        let (b, _) = user.open(&wide("\\d\\b")).unwrap();
        assert_eq!(read(user, "\\d\\a"), Err(BAD));
        for path in ["\\d\\a", "\\D\\A", "\\d\\\\a"] {
            assert_eq!(read(user, path), Err(BAD), "{path}");
        }
        assert_eq!(user.attributes(&wide("\\d\\a")), Ok(ATTRIBUTE_NORMAL));
        assert_eq!(user.read(b, 0, 9), Ok(b"beta".to_vec()));
        assert_eq!(read(user, "\\z"), Ok(b"last".to_vec()));
    });
    assert_eq!((end.by_user, end.engines), (Ok(true), 2));
    assert_eq!(end.all_read, not_read("/d/a"));
    let words = format!(
        "bcw: {CRASHED} It was asked for /d/a. This file gives an error from now on. To try it \
         again, end the drive with Ctrl+C and make it again. The rest of the drive goes on.\nFor \
         a report of the fault: signal 11.\n"
    );
    assert_eq!(end.said, words);
}

#[test]
fn a_folder_at_which_the_engine_crashed_is_refused_with_all_in_it() {
    for bad in ["open /D", "list /D"] {
        let setup = Setup::new(move |_, asked| match asked == bad {
            true => fault(),
            false => Does::Answers,
        });
        let ((), end) = drive(setup, |user| {
            let _ = user.attributes(&wide("\\D"));
            assert_eq!(list(user, "\\D"), Err(BAD));
            for path in ["\\d", "\\d\\a", "\\D\\b", "\\d\\x\\y"] {
                assert_eq!(user.attributes(&wide(path)), Err(BAD), "{path}");
            }
            assert_eq!(read(user, "\\z"), Ok(b"last".to_vec()));
            assert_eq!(list(user, "\\").unwrap(), ["d", "s", "z"]);
        });
        assert_eq!((end.by_user, end.engines), (Ok(true), 2), "{bad}");
        let what = "It was asked for /D. This, and what is in it if it is a folder, gives an error";
        assert!(end.said.contains(what), "{}", end.said);
    }
}

#[test]
fn a_new_engine_is_told_what_not_to_look_at() {
    let told = Arc::new(Mutex::new(Vec::new()));
    let tell = told.clone();
    // as one that crashes whenever it reads that inode, or the data of z
    let setup = Setup::new(move |nth, asked| {
        let mut told = tell.lock().unwrap();
        if asked.starts_with("refuse") {
            told.push((nth, asked.to_owned()));
        }
        match asked {
            "open /D/A" | "read /z" => fault(),
            "list /d" if !told.contains(&(nth, "refuse /d/a".into())) => fault(),
            _ => Does::Answers,
        }
    });
    let ((), end) = drive(setup, |user| {
        assert_eq!(user.attributes(&wide("\\D\\A")), Err(BAD));
        assert_eq!(list(user, "\\d").unwrap(), [".", "..", "a", "b", "gone"]);
        assert_eq!(read(user, "\\z"), Err(BAD));
        assert_eq!(read(user, "\\d\\b"), Ok(b"beta".to_vec()));
    });
    assert_eq!((end.by_user, end.engines), (Ok(true), 3));
    // z may be listed as always
    let both = [1, 2].map(|nth| (nth, "refuse /d/a".to_owned()));
    assert_eq!(*told.lock().unwrap(), both);
}

#[test]
fn a_crash_at_the_root_ends_the_drive() {
    let setup = Setup::new(|_, asked| match asked {
        "list /" => fault(),
        _ => Does::Answers,
    });
    let ((), end) = drive(setup, |user| {
        assert_eq!(list(user, "\\"), Err(BAD));
        assert_eq!(read(user, "\\z"), Err(Status::REMOVED));
    });
    assert_eq!(end.by_user.as_ref().unwrap_err().class, Class::Read);
    assert!(
        end.why()
            .contains(" It was asked for /. That is all of the disk, so the drive")
    );
    assert_eq!(end.engines, 1);
}

#[test]
fn the_third_crash_ends_the_drive() {
    let setup = Setup::new(|_, asked| match asked.starts_with("read") {
        true => fault(),
        false => Does::Answers,
    });
    let ((), end) = drive(setup, |user| {
        for path in ["\\z", "\\d\\b", "\\d\\a"] {
            assert_eq!(read(user, path), Err(BAD), "{path}");
        }
        assert_eq!(list(user, "\\"), Err(Status::REMOVED));
    });
    assert_eq!(end.by_user.as_ref().unwrap_err().class, Class::Read);
    assert!(end.why().contains(CRASHED), "{}", end.why());
    let last = " It was asked for /d/a. That was the third time, so the drive has ended.";
    assert!(end.why().contains(last), "{}", end.why());
    assert_eq!(end.engines, 3);
    assert_eq!(end.said.matches("stopped unexpectedly").count(), 3);
}

#[test]
fn an_engine_that_cannot_open_the_disk_again_ends_the_drive() {
    let ends = [
        (
            End::Fault("signal 11".into()),
            Class::Read,
            "while it opened the disk again, so",
        ),
        (
            End::Ours(4),
            Class::Open,
            "could not be opened again, so the drive has ended.",
        ),
    ];
    for (how, class, why) in ends {
        let setup = Setup::new(move |nth, asked| match (nth, asked) {
            (0, "read /z") => fault(),
            (1, "start") => Does::Ends(how.clone()),
            _ => Does::Answers,
        });
        let ((), end) = drive(setup, |user| {
            assert_eq!(read(user, "\\z"), Err(BAD));
            assert!(list(user, "\\").is_err());
        });
        assert_eq!(end.by_user.as_ref().unwrap_err().class, class);
        assert!(end.why().contains(why), "{}", end.why());
        assert_eq!(end.engines, 2);
    }
}

#[test]
fn a_disk_that_was_exchanged_ends_the_drive() {
    let mut setup = Setup::new(|_, asked| match asked {
        "read /z" => fault(),
        _ => Does::Answers,
    });
    setup.facts = |nth| Facts {
        serial: nth,
        ..FACTS
    };
    let ((), end) = drive(setup, |user| {
        assert_eq!(read(user, "\\z"), Err(BAD));
        assert!(list(user, "\\").is_err());
    });
    assert!(end.why().contains("not the same disk any more"));
}

#[test]
fn an_encrypted_disk_is_not_opened_again_without_the_user() {
    let mut setup = Setup::new(|_, asked| match asked {
        "read /z" => fault(),
        _ => Does::Answers,
    });
    setup.facts = |_| Facts {
        locked: true,
        ..FACTS
    };
    let ((), end) = drive(setup, |user| assert_eq!(read(user, "\\z"), Err(BAD)));
    assert!(
        end.why()
            .contains("The disk is encrypted and is not opened again without you")
    );
    assert_eq!(end.engines, 1);
}

#[test]
fn an_engine_stopped_from_outside_is_not_told_as_damage() {
    let setup = Setup::new(|_, asked| match asked {
        "read /z" => Does::Ends(End::Stopped(1)),
        _ => Does::Answers,
    });
    let ((), end) = drive(setup, |user| {
        assert_eq!(read(user, "\\z"), Err(BAD));
        assert_eq!(read(user, "\\z"), Err(BAD));
        assert!(list(user, "\\").is_ok());
    });
    assert_eq!((end.by_user, end.engines), (Ok(true), 2));
    assert!(
        end.said.contains("was stopped from outside."),
        "{}",
        end.said
    );
    assert!(!end.said.contains("damaged"), "{}", end.said);
}

#[test]
fn ctrl_c_that_reached_the_engine_is_the_user_s() {
    let setup = Setup::new(|_, asked| match asked {
        "read /z" => Does::Ends(End::Stopped(End::CTRL_C)),
        _ => Does::Answers,
    });
    let (_, end) = drive(setup, |user| read(user, "\\z"));
    assert_eq!((end.by_user, end.said.as_str()), (Ok(true), ""));
}

#[test]
fn an_engine_that_ended_while_nobody_asked_takes_no_file_with_it() {
    let its = Arc::new(Mutex::new(None::<Made>));
    let kept = its.clone();
    let (done, wait) = channel();
    thread::spawn(move || {
        let setup = Setup::new(|_, _| Does::Answers);
        let mut nth = 0;
        let mut start = || {
            // the first of them ends once it has answered twice
            nth += 1;
            let mut engine = setup.engine(nth - 1)?;
            if nth == 1 {
                let made = Made::default();
                *kept.lock().unwrap() = Some(made.clone());
                engine.process = Box::new(made);
            }
            Ok(engine)
        };
        let mut err = Vec::new();
        let mut front = Front::new(&mut start, Report::new(&mut err), PATIENCE);
        assert!(front.open(&mut || Given::Ended).is_ok());
        let user = front.messenger();
        let asking = thread::spawn(move || {
            assert!(read(&user, "\\z").is_ok());
            its.lock().unwrap().as_ref().unwrap().ends(End::Aborted);
            for _ in 0..2 {
                assert_eq!(read(&user, "\\z"), Ok(b"last".to_vec()));
            }
            user.stop();
        });
        let served = front.serve();
        asking.join().unwrap();
        let all_read = served.all_read();
        let Served { by_user, .. } = served;
        let _ = done.send((by_user, all_read, String::from_utf8(err).unwrap()));
    });
    let (by_user, all_read, said) = wait.recv_timeout(Duration::from_secs(60)).unwrap();
    assert_eq!(by_user, Ok(true));
    let why = "the part that reads the disk stopped before the drive ended";
    assert_eq!(all_read, Err(Error::new(Class::Read, why)));
    assert!(
        said.contains("was changed. The rest of the drive goes on."),
        "{said}"
    );
}

#[test]
fn a_hang_is_said_once_and_the_drive_can_be_stopped() {
    for for_good in [false, true] {
        let mut setup = Setup::new(move |_, asked| match (asked, for_good) {
            ("read /d/a", false) => Does::Hangs,
            ("read /d/a", true) => Does::HangsForGood,
            _ => Does::Answers,
        });
        setup.patience = Duration::from_secs(1);
        let began = Instant::now();
        let ((), end) = drive(setup, |user| {
            let other = user.clone();
            let asking = thread::spawn(move || read(&other, "\\d\\a"));
            thread::sleep(Duration::from_millis(3500));
            // one who waits is told at the end too
            let another = user.clone();
            let waiting = thread::spawn(move || another.attributes(&wide("\\z")));
            thread::sleep(Duration::from_millis(100));
            user.stop();
            assert_eq!(asking.join().unwrap(), Err(Status::REMOVED));
            assert_eq!(waiting.join().unwrap(), Err(Status::REMOVED));
        });
        assert!(began.elapsed() < Duration::from_secs(20));
        let line = "bcw: No answer for 1 seconds: /d/a. A slow disk can take that long. Ctrl+C \
                    ends the drive.\nbcw: The part that reads the disk did not answer any more \
                    at the end, so what it knew of damage may not all be said.\n";
        assert_eq!((end.by_user, end.said.as_str()), (Ok(true), line));
        assert_eq!((end.engines, end.all_read), (1, Ok(())));
    }
}

#[test]
fn notes_without_end_hide_no_hang_and_do_not_keep_the_drive() {
    let note = bytes(&Said::Note(Note {
        what: What::LeftOut,
        of: ((1, 1), None),
        path: "/x".into(),
        why: "a test".into(),
    }));
    for at in ["read /z", "damage"] {
        let note = note.clone();
        let mut setup = Setup::new(move |_, asked| match asked == at {
            true => Does::Repeats(note.clone()),
            false => Does::Answers,
        });
        setup.patience = Duration::from_secs(1);
        let ((), end) = drive(setup, move |user| {
            if at == "damage" {
                return;
            }
            let other = user.clone();
            let asking = thread::spawn(move || read(&other, "\\z"));
            thread::sleep(Duration::from_secs(2));
            user.stop();
            assert_eq!(asking.join().unwrap(), Err(Status::REMOVED));
        });
        assert_eq!((end.by_user, end.all_read), (Ok(true), Ok(())));
        let slow = end.said.contains("No answer for 1 seconds: /z.");
        assert_eq!(slow, at == "read /z", "{}", end.said);
        assert!(end.said.contains("did not answer any more at the end"));
    }
}

#[test]
fn a_crash_at_the_end_is_said() {
    let stopped = "The part that reads the disk was stopped from outside. Nothing on the disk \
                   was changed.";
    for (does, words) in [
        ((|| fault()) as fn() -> Does, CRASHED),
        (|| Does::Ends(End::Stopped(1)), stopped),
        (
            || Does::Says(b"printed by something else\n".to_vec()),
            CRASHED,
        ),
        (|| Does::Says(bytes(&Said::Data(Vec::new()))), CRASHED),
    ] {
        let setup = Setup::new(move |_, asked| match asked {
            "damage" => does(),
            _ => Does::Answers,
        });
        let (data, end) = drive(setup, |user| read(user, "\\z"));
        assert_eq!((data, end.by_user), (Ok(b"last".to_vec()), Ok(true)));
        let words = format!("bcw: {words} That was at the end of the drive: ");
        assert!(end.said.starts_with(&words), "{}", end.said);
        assert_eq!(end.all_read.unwrap_err().class, Class::Read);
    }
}

#[test]
fn a_crash_after_the_user_ended_the_drive_names_what_was_asked() {
    let setup = Setup::new(|_, asked| match asked {
        "read /z" => {
            thread::sleep(Duration::from_millis(500));
            fault()
        }
        _ => Does::Answers,
    });
    let ((), end) = drive(setup, |user| {
        let other = user.clone();
        let asking = thread::spawn(move || read(&other, "\\z"));
        thread::sleep(Duration::from_millis(200));
        user.stop();
        assert_eq!(asking.join().unwrap(), Err(Status::REMOVED));
    });
    assert_eq!((end.by_user, end.all_read), (Ok(true), not_read("/z")));
    let words = format!("bcw: {CRASHED} It was asked for /z. That was at the end");
    assert!(end.said.starts_with(&words), "{}", end.said);
}

#[test]
fn a_drive_can_be_stopped_while_an_engine_is_being_started() {
    let setup = Setup::new(|nth, asked| match (nth, asked) {
        (0, "read /z") => fault(),
        (1, "start") => Does::Hangs,
        _ => Does::Answers,
    });
    let ((), end) = drive(setup, |user| {
        assert_eq!(read(user, "\\z"), Err(BAD));
        let other = user.clone();
        let asking = thread::spawn(move || list(&other, "\\"));
        thread::sleep(Duration::from_millis(300));
        user.stop();
        assert_eq!(asking.join().unwrap(), Err(Status::REMOVED));
    });
    assert_eq!((end.by_user, end.engines), (Ok(true), 2));
}

#[test]
fn those_that_wait_go_to_the_next_engine() {
    let setup = Setup::new(|_, asked| match asked {
        "read /d/a" => {
            thread::sleep(Duration::from_millis(300));
            fault()
        }
        _ => Does::Answers,
    });
    let ((), end) = drive(setup, |user| {
        let other = user.clone();
        let asking = thread::spawn(move || read(&other, "\\d\\a"));
        thread::sleep(Duration::from_millis(100));
        assert_eq!(read(user, "\\z"), Ok(b"last".to_vec()));
        assert_eq!(asking.join().unwrap(), Err(BAD));
    });
    assert_eq!((end.by_user, end.engines), (Ok(true), 2));
}

fn bytes(said: &Said) -> Vec<u8> {
    let mut to = Vec::new();
    said.write(&mut to).unwrap();
    to
}

#[test]
fn an_answer_that_cannot_be_right_ends_the_engine_as_a_crash() {
    let entry = |name: &str| winfsp::Entry {
        name: wide(name),
        info: FileInfo::default(),
    };
    let page = |names: &[&str]| {
        let entries = names.iter().map(|n| entry(n)).collect();
        bytes(&Said::Page(Page {
            entries,
            last: true,
        }))
    };
    let lies = [
        ("read /z", b"printed by something else\n".to_vec()),
        ("read /z", bytes(&Said::Data(vec![0; 5]))),
        ("read /z", bytes(&Said::Data(vec![0; 3]))),
        ("read /z", bytes(&Said::Refused(Status::NAME_NOT_FOUND))),
        ("read /z", bytes(&Said::NoMore)),
        ("read /z", bytes(&Said::Ready(FACTS))),
        ("read /z", bytes(&Said::NeedsPassphrase)),
        ("open /z", bytes(&Said::Data(Vec::new()))),
        ("open /z", page(&["a"])),
        ("list /d", page(&["b", "a"])),
        ("list /d", page(&["a", "a"])),
        ("list /d", page(&["a", "."])),
        ("list /d", bytes(&Said::Data(Vec::new()))),
    ];
    for (nth, (at, lie)) in lies.into_iter().enumerate() {
        let setup = Setup::new(move |engine, asked| match engine == 0 && asked == at {
            true => Does::Says(lie.clone()),
            false => Does::Answers,
        });
        let ((), end) = drive(setup, |user| {
            let first = [
                user.attributes(&wide("\\z")).is_err(),
                read(user, "\\z").is_err(),
                list(user, "\\d").is_err(),
            ];
            assert!(first.contains(&true));
            assert_eq!(read(user, "\\s\\one"), Ok(b"1".to_vec()));
        });
        assert_eq!((end.by_user, end.engines), (Ok(true), 2), "{nth}");
        let why = "For a report of the fault: an answer that was not understood.";
        assert!(end.said.contains(why), "{nth}: {}", end.said);
    }
}

#[test]
fn what_an_engine_noted_is_neither_lost_nor_said_twice() {
    let mut setup = Setup::new(|nth, asked| match (nth, asked) {
        (0, "read /z") => fault(),
        _ => Does::Answers,
    });
    // the second one meets less damage: only a mark of an old one
    setup.damage = |nth, _| match nth {
        0 => Some(Damage::of_btrees(&["dirents"])),
        _ => Damage::of_numbers([1, 0, 0, 0]),
    };
    let ((), end) = drive(setup, |user| {
        assert!(list(user, "\\d").is_ok());
        assert_eq!(read(user, "\\z"), Err(BAD));
        assert!(list(user, "\\d").is_ok());
    });
    assert_eq!(end.engines, 2);
    assert_eq!(end.left_out, 1);
    assert_eq!(end.said.matches(": /d/link: ").count(), 1, "{}", end.said);
    assert_eq!(end.said.matches("not read: /d/gone: ").count(), 1);
    assert!(
        end.said.contains("bcw: not read, in all: 1."),
        "{}",
        end.said
    );
    let index = "Part of the disk's index is damaged, and files may be missing.";
    assert_eq!(end.said.matches(index).count(), 1, "{}", end.said);
}

#[test]
fn notes_are_kept_and_named_only_up_to_a_size() {
    let note = |nth: u8, what| {
        let mut name = vec![b'n'; 1_000_000];
        name[0] = nth;
        let (path, why) = (format!("/{nth}"), "a test".into());
        let of = ((1, 1), Some(name));
        bytes(&Said::Note(Note {
            what,
            of,
            path,
            why,
        }))
    };
    let mut says: Vec<u8> = (0..70).flat_map(|n| note(n, What::Unread)).collect();
    says.extend((70..80).flat_map(|n| note(n, What::LeftOut)));
    // what is kept is known again
    says.extend(note(0, What::Unread));
    says.extend(bytes(&Said::Refused(BAD)));
    let setup = Setup::new(move |_, asked| match asked {
        "open /z" => Does::Says(says.clone()),
        _ => Does::Answers,
    });
    let (z, end) = drive(setup, |user| user.attributes(&wide("\\z")));
    assert_eq!((z, end.by_user, end.engines), (Err(BAD), Ok(true), 1));
    assert_eq!(end.said.matches("not read: /").count(), 67);
    assert_eq!(end.said.matches("only counted from here on").count(), 1);
    assert!(end.said.contains("not read, in all: 70."), "{}", end.said);
    assert_eq!(end.left_out, 10);
}

#[test]
fn damage_that_is_found_at_the_end_is_said() {
    let mut setup = Setup::new(|_, _| Does::Answers);
    setup.damage = |_, looked| (looked == 1).then(|| Damage::of_btrees(&["dirents"]));
    let ((), end) = drive(setup, |_| ());
    let index = "Part of the disk's index is damaged, and files may be missing.";
    assert!(end.said.contains(index), "{}", end.said);
}

#[test]
fn a_file_that_is_another_one_after_a_new_start_is_not_read() {
    let other = FileInfo {
        attributes: ATTRIBUTE_NORMAL,
        file_size: 3,
        ..FileInfo::default()
    };
    let other = bytes(&Said::Opened(1, other));
    let setup = Setup::new(move |nth, asked| match (nth, asked) {
        (0, "read /z") => fault(),
        (1, "open /d/b") => Does::Says(other.clone()),
        _ => Does::Answers,
    });
    let ((), end) = drive(setup, |user| {
        let (b, _) = user.open(&wide("\\d\\b")).unwrap();
        assert_eq!(read(user, "\\z"), Err(BAD));
        assert_eq!(user.read(b, 0, 4), Err(BAD));
        assert!(list(user, "\\d").is_ok());
    });
    // and that was no crash
    assert_eq!((end.by_user, end.engines), (Ok(true), 2));
    assert_eq!(end.all_read, not_read("/z"));
}

#[test]
fn two_files_never_have_one_number_whatever_engine_told_it() {
    let setup = Setup::new(|nth, asked| match (nth, asked) {
        (0, "read /z") => fault(),
        _ => Does::Answers,
    });
    let ((), _) = drive(setup, |user| {
        let number = |path: &str| user.open(&wide(path)).unwrap().1.index_number;
        let (one, z) = (number("\\s\\one"), number("\\z"));
        assert!(read(user, "\\z").is_err());
        // the first that this engine has a number for
        let two = number("\\s\\two");
        assert_ne!(one, two);
        assert_eq!(number("\\z"), z);
        let dir = user.open(&wide("\\s")).unwrap().0;
        let page = user.list(dir, None, 4096).unwrap();
        let listed = page.entries.iter().find(|e| e.name == wide("two"));
        assert_eq!(listed.unwrap().info.index_number, two);
    });
}

#[test]
fn a_disk_that_does_not_open_makes_no_drive() {
    let mut setup = Setup::new(|_, _| Does::Ends(End::Ours(4)));
    setup.patience = Duration::from_secs(1);
    let mut start = || setup.engine(0);
    let mut err = Vec::new();
    let mut front = Front::new(&mut start, Report::new(&mut err), PATIENCE);
    let Err(NotOpened::Ended(end)) = front.open(&mut || Given::Ended) else {
        panic!("it opened");
    };
    assert_eq!(end, End::Ours(4));
}

#[test]
fn a_passphrase_goes_from_the_user_to_the_engine() {
    let mut start = || {
        let ((front_from, mut to), (mut from, front_to)) = (pipe()?, pipe()?);
        let made = Made::default();
        let its = made.clone();
        thread::spawn(move || {
            for _ in 0..2 {
                Said::NeedsPassphrase.write(&mut to).unwrap();
                let got = Question::read(&mut from);
                let Ok(Some(Question::Passphrase(Given::Line(line, true)))) = got else {
                    return its.ends(End::Panicked);
                };
                if *line == b"right" {
                    Said::Ready(FACTS).write(&mut to).unwrap();
                }
            }
            assert_eq!(Question::read(&mut from).err(), None::<Wrong>);
            its.ends(End::Ours(0));
        });
        Ok(Engine {
            to: Box::new(front_to),
            from: Box::new(front_from),
            process: Box::new(made),
        })
    };
    let mut err = Vec::new();
    let mut front = Front::new(&mut start, Report::new(&mut err), PATIENCE);
    let mut typed = vec!["right", "wrong"];
    let mut ask_user = || {
        let line = typed.pop().unwrap().as_bytes().to_vec();
        Given::Line(line.into(), true)
    };
    assert_eq!(front.open(&mut ask_user).ok(), Some(FACTS));
    let served = front.give_up(Error::new(Class::HostIo, "a test"));
    served.wait();
    assert_eq!(served.by_user.unwrap_err().msg, "a test");
}

#[test]
fn a_page_goes_on_after_the_name_it_was_asked_from() {
    let page = |names: &[&str]| Page {
        entries: names
            .iter()
            .map(|name| winfsp::Entry {
                name: wide(name),
                info: FileInfo::default(),
            })
            .collect(),
        last: true,
    };
    let after = |name: &str| Some(wide(name));
    assert!(in_order(&None, &page(&[".", "..", "!", "a"])));
    assert!(in_order(&after(".."), &page(&["!", "a"])));
    assert!(in_order(&after("a"), &page(&[])));
    assert!(!in_order(&after("a"), &page(&["a", "b"])));
    assert!(!in_order(&after("a"), &page(&["."])));
}

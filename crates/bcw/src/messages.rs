// SPDX-License-Identifier: GPL-2.0
//! What the two processes of a drive say to each other, over the stdin and stdout of the one
//! with the engine. That one reads what may be a manipulated disk, so nothing it says is
//! believed here: no memory is taken for what has not come, and what is not exactly a
//! message is [`Wrong::NotUnderstood`]. So is anything else that is printed there.

use crate::damage::Damage;
use std::io::{self, Read, Write};
use winfsp::{ATTRIBUTE_DIRECTORY, ATTRIBUTE_NORMAL, Entry, FileInfo, Page, Status, entry_size};
use zeroize::{Zeroize, Zeroizing};

/// The first bytes of each message.
const MAGIC: [u8; 4] = *b"\x1dbcw";
/// Those, its kind and its length.
const HEADER: usize = 9;

/// The most bytes of a question: Windows' longest path has 32767 units.
const MAX_QUESTION: usize = 1 << 17;
/// The most bytes of a note: such a path, each byte of it escaped, and why.
const MAX_NOTE: usize = 1 << 20;
/// How much memory is taken at once for what is still to come.
const AT_ONCE: usize = 1 << 20;
/// The most units of a name.
const MAX_NAME: usize = 255;

/// An inode of a subvolume: a SubvolInum that can be a key.
pub type Id = (u32, u64);

/// A file is the number that open gave for it.
pub enum Question {
    /// The answer to Said::NeedsPassphrase.
    Passphrase(Given),
    Attributes(Vec<u16>),
    Open(Vec<u16>),
    /// Without an answer.
    Close(u64),
    Read {
        file: u64,
        at: u64,
        len: u32,
    },
    List {
        file: u64,
        after: Option<Vec<u16>>,
        room: usize,
    },
    /// What is known of damage by now: Said::Damage, and Said::NoMore.
    Damage,
}

/// What came of asking the user for a passphrase.
pub enum Given {
    /// This one; whether another may be asked for if it is wrong.
    Line(Zeroizing<Vec<u8>>, bool),
    /// The input ended.
    Ended,
    /// Nobody could be asked, for this reason.
    Failed(String),
}

/// What the engine knows of a disk that it has opened.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Facts {
    /// Of all its files together, in bytes.
    pub size: u64,
    pub serial: u32,
    /// A passphrase was needed.
    pub locked: bool,
    pub cut_off: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum What {
    Unread,
    /// Not all that is in a directory may be known.
    UnreadFolder,
    LeftOut,
}

/// Something that the user is to hear of, once.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Note {
    pub what: What,
    /// It is of this file or directory; of the name in the directory, if there is one.
    pub of: (Id, Option<Vec<u8>>),
    pub path: String,
    pub why: String,
}

pub enum Said {
    NeedsPassphrase,
    Ready(Facts),
    /// These two come before the answer to a question.
    Note(Note),
    Damage(Damage),
    /// From here on answers to questions.
    Refused(Status),
    Attributes(u32),
    Opened(u64, FileInfo),
    Data(Vec<u8>),
    Page(Page),
    NoMore,
}

/// Why there is no message.
#[derive(Debug, PartialEq, Eq)]
pub enum Wrong {
    /// The other process has closed its end, perhaps within a message.
    Ended,
    NotUnderstood,
}

type Understood<T> = Result<T, Wrong>;

impl Question {
    /// The most bytes that the answer may have.
    pub fn room(&self) -> usize {
        match self {
            Question::Read { len, .. } => *len as usize,
            Question::List { room, .. } => *room,
            _ => 0,
        }
    }

    pub fn has_answer(&self) -> bool {
        !matches!(self, Question::Passphrase(_) | Question::Close(_))
    }

    pub fn write(&self, to: &mut dyn Write) -> io::Result<()> {
        let mut m = Message::new();
        let kind = match self {
            Question::Passphrase(Given::Line(line, again)) => {
                m.byte(u8::from(*again)).bytes(line);
                1
            }
            Question::Passphrase(Given::Ended) => 2,
            Question::Passphrase(Given::Failed(why)) => {
                m.bytes(why.as_bytes());
                3
            }
            Question::Attributes(path) => {
                m.units(path);
                4
            }
            Question::Open(path) => {
                m.units(path);
                5
            }
            Question::Close(file) => {
                m.number(*file);
                6
            }
            Question::Read { file, at, len } => {
                m.number(*file).number(*at).number((*len).into());
                7
            }
            Question::List { file, after, room } => {
                m.number(*file).number(*room as u64);
                m.byte(u8::from(after.is_some()));
                m.units(after.as_deref().unwrap_or_default());
                8
            }
            Question::Damage => 9,
        };
        let sent = m.send(kind, to);
        if matches!(self, Question::Passphrase(_)) {
            m.0.zeroize();
        }
        sent
    }

    /// The next one; None if there is no other.
    pub fn read(from: &mut dyn Read) -> Understood<Option<Question>> {
        let (kind, body) = match message(from, |_| MAX_QUESTION) {
            Err(Wrong::Ended) => return Ok(None),
            m => m?,
        };
        let mut b = Body(&body);
        let question = match kind {
            1 => {
                let again = b.flag()?;
                Question::Passphrase(Given::Line(Zeroizing::new(b.rest().to_vec()), again))
            }
            2 => Question::Passphrase(Given::Ended),
            3 => Question::Passphrase(Given::Failed(b.text_to_end()?)),
            4 => Question::Attributes(b.units_to_end()?),
            5 => Question::Open(b.units_to_end()?),
            6 => Question::Close(b.number()?),
            7 => Question::Read {
                file: b.number()?,
                at: b.number()?,
                len: b.small()?,
            },
            8 => {
                let (file, room) = (b.number()?, b.small()? as usize);
                let after = b.flag()?.then(|| b.units_to_end()).transpose()?;
                Question::List { file, after, room }
            }
            9 => Question::Damage,
            _ => return Err(Wrong::NotUnderstood),
        };
        b.end()?;
        Ok(Some(question))
    }
}

/// What an answer can refuse with: anything else, success above all, would tell Windows
/// something that is not so.
const REFUSALS: [Status; 7] = [
    Status::IO_ERROR,
    Status::NAME_NOT_FOUND,
    Status::PATH_NOT_FOUND,
    Status::NOT_A_DIRECTORY,
    Status::INVALID_DEVICE_REQUEST,
    Status::BUFFER_OVERFLOW,
    Status::INVALID_HANDLE,
];

impl Said {
    /// In one piece, so that nothing gets into it that another thread prints.
    pub fn write(&self, to: &mut dyn Write) -> io::Result<()> {
        let mut m = Message::new();
        let kind = match self {
            Said::NeedsPassphrase => 33,
            Said::Ready(facts) => {
                m.number(facts.size).number(facts.serial.into());
                m.byte(u8::from(facts.locked)).byte(u8::from(facts.cut_off));
                34
            }
            Said::Note(note) => {
                let ((subvol, inum), name) = &note.of;
                m.byte(match note.what {
                    What::Unread => 0,
                    What::UnreadFolder => 1,
                    What::LeftOut => 2,
                });
                m.number((*subvol).into()).number(*inum);
                m.byte(u8::from(name.is_some()));
                m.part(name.as_deref().unwrap_or_default());
                m.part(note.path.as_bytes()).part(note.why.as_bytes());
                35
            }
            Said::Damage(damage) => {
                damage.numbers().iter().for_each(|&n| {
                    m.number(n);
                });
                36
            }
            Said::Refused(why) => {
                // one that is not in the list is a disk error too
                let nth = REFUSALS.iter().position(|r| r == why).unwrap_or(0);
                m.byte(nth as u8);
                37
            }
            Said::Attributes(attributes) => {
                m.byte(u8::from(*attributes == ATTRIBUTE_DIRECTORY));
                38
            }
            Said::Opened(file, info) => {
                m.number(*file).info(info);
                39
            }
            Said::Data(data) => {
                m.bytes(data);
                40
            }
            Said::Page(page) => {
                m.byte(u8::from(page.last));
                for e in &page.entries {
                    m.byte(e.name.len() as u8).units(&e.name).info(&e.info);
                }
                41
            }
            Said::NoMore => 42,
        };
        m.send(kind, to)
    }

    /// The next one, whose data or entries have at most @room bytes, an entry as Windows
    /// counts it.
    pub fn read(from: &mut dyn Read, room: usize) -> Understood<Said> {
        let (kind, mut body) = message(from, |kind| match kind {
            35 => MAX_NOTE,
            40 => room,
            41 => room.saturating_add(1),
            _ => 128,
        })?;
        if kind == 40 {
            return Ok(Said::Data(std::mem::take(&mut *body)));
        }
        let mut b = Body(&body);
        let said = match kind {
            33 => Said::NeedsPassphrase,
            34 => Said::Ready(Facts {
                size: b.number()?,
                serial: b.small()?,
                locked: b.flag()?,
                cut_off: b.flag()?,
            }),
            35 => Said::Note(b.note()?),
            36 => {
                let numbers = [b.number()?, b.number()?, b.number()?, b.number()?];
                Said::Damage(Damage::of_numbers(numbers).ok_or(Wrong::NotUnderstood)?)
            }
            37 => {
                let why = REFUSALS.get(usize::from(b.byte()?));
                Said::Refused(*why.ok_or(Wrong::NotUnderstood)?)
            }
            38 => Said::Attributes(b.attributes()?),
            39 => Said::Opened(b.number()?, b.info()?),
            41 => Said::Page(b.page(room)?),
            42 => Said::NoMore,
            _ => return Err(Wrong::NotUnderstood),
        };
        b.end()?;
        Ok(said)
    }
}

/// The kind of the next message and what is in it: at most as many bytes as @most says for
/// its kind.
fn message(
    from: &mut dyn Read,
    most: impl Fn(u8) -> usize,
) -> Understood<(u8, Zeroizing<Vec<u8>>)> {
    let mut header = [0; HEADER];
    exactly(from, &mut header)?;
    let [m0, m1, m2, m3, kind, len @ ..] = header;
    let len = u32::from_le_bytes(len) as usize;
    if [m0, m1, m2, m3] != MAGIC || len > most(kind) {
        return Err(Wrong::NotUnderstood);
    }
    let mut body = Zeroizing::new(Vec::new());
    while body.len() < len {
        let (at, more) = (body.len(), AT_ONCE.min(len - body.len()));
        body.resize(at + more, 0);
        exactly(from, &mut body[at..])?;
    }
    Ok((kind, body))
}

fn exactly(from: &mut dyn Read, to: &mut [u8]) -> Understood<()> {
    // that a pipe is broken is how Windows says that its other end is closed
    from.read_exact(to).map_err(|_| Wrong::Ended)
}

/// One that is being written.
struct Message(Vec<u8>);

impl Message {
    fn new() -> Self {
        Message(vec![0; HEADER])
    }

    fn bytes(&mut self, bytes: &[u8]) -> &mut Self {
        // or it would grow by copies that nobody wipes
        self.0.reserve_exact(bytes.len());
        self.0.extend_from_slice(bytes);
        self
    }

    fn byte(&mut self, byte: u8) -> &mut Self {
        self.0.push(byte);
        self
    }

    fn number(&mut self, number: u64) -> &mut Self {
        self.0.extend_from_slice(&number.to_le_bytes());
        self
    }

    fn units(&mut self, units: &[u16]) -> &mut Self {
        self.0.extend(units.iter().flat_map(|u| u.to_le_bytes()));
        self
    }

    /// Bytes that something else follows.
    fn part(&mut self, bytes: &[u8]) -> &mut Self {
        self.number(bytes.len() as u64).bytes(bytes)
    }

    fn info(&mut self, info: &FileInfo) -> &mut Self {
        self.byte(u8::from(info.attributes == ATTRIBUTE_DIRECTORY));
        for n in [
            info.allocation_size,
            info.file_size,
            info.creation_time,
            info.last_access_time,
            info.last_write_time,
            info.change_time,
            info.index_number,
        ] {
            self.number(n);
        }
        self
    }

    fn send(&mut self, kind: u8, to: &mut dyn Write) -> io::Result<()> {
        let len = u32::try_from(self.0.len() - HEADER).map_err(io::Error::other)?;
        self.0[..4].copy_from_slice(&MAGIC);
        self.0[4] = kind;
        self.0[5..HEADER].copy_from_slice(&len.to_le_bytes());
        to.write_all(&self.0)?;
        to.flush()
    }
}

/// What is left of a message that is being read.
struct Body<'a>(&'a [u8]);

impl<'a> Body<'a> {
    fn take(&mut self, len: usize) -> Understood<&'a [u8]> {
        let (taken, rest) = self.0.split_at_checked(len).ok_or(Wrong::NotUnderstood)?;
        self.0 = rest;
        Ok(taken)
    }

    fn rest(&mut self) -> &'a [u8] {
        std::mem::take(&mut self.0)
    }

    fn end(&self) -> Understood<()> {
        self.0.is_empty().then_some(()).ok_or(Wrong::NotUnderstood)
    }

    fn byte(&mut self) -> Understood<u8> {
        self.take(1).map(|b| b[0])
    }

    fn flag(&mut self) -> Understood<bool> {
        match self.byte()? {
            0 => Ok(false),
            1 => Ok(true),
            _ => Err(Wrong::NotUnderstood),
        }
    }

    fn number(&mut self) -> Understood<u64> {
        let bytes = self.take(8)?.try_into();
        bytes
            .map(u64::from_le_bytes)
            .map_err(|_| Wrong::NotUnderstood)
    }

    fn small(&mut self) -> Understood<u32> {
        u32::try_from(self.number()?).map_err(|_| Wrong::NotUnderstood)
    }

    fn part(&mut self) -> Understood<&'a [u8]> {
        let len = self.small()? as usize;
        self.take(len)
    }

    fn units_to_end(&mut self) -> Understood<Vec<u16>> {
        let (units, odd) = self.rest().as_chunks::<2>();
        match odd {
            [] => Ok(units.iter().map(|&u| u16::from_le_bytes(u)).collect()),
            _ => Err(Wrong::NotUnderstood),
        }
    }

    fn text_to_end(&mut self) -> Understood<String> {
        text(self.rest())
    }

    fn note(&mut self) -> Understood<Note> {
        let what = match self.byte()? {
            0 => What::Unread,
            1 => What::UnreadFolder,
            2 => What::LeftOut,
            _ => return Err(Wrong::NotUnderstood),
        };
        let id = (self.small()?, self.number()?);
        let named = self.flag()?;
        let name = self.part()?;
        Ok(Note {
            what,
            of: (id, named.then(|| name.to_vec())),
            path: text(self.part()?)?,
            why: text(self.part()?)?,
        })
    }

    fn attributes(&mut self) -> Understood<u32> {
        Ok(match self.flag()? {
            true => ATTRIBUTE_DIRECTORY,
            false => ATTRIBUTE_NORMAL,
        })
    }

    fn info(&mut self) -> Understood<FileInfo> {
        let info = FileInfo {
            attributes: self.attributes()?,
            allocation_size: self.number()?,
            file_size: self.number()?,
            creation_time: self.number()?,
            last_access_time: self.number()?,
            last_write_time: self.number()?,
            change_time: self.number()?,
            index_number: self.number()?,
            ..FileInfo::default()
        };
        // Windows counts these with a sign
        let signed = [
            info.allocation_size,
            info.file_size,
            info.creation_time,
            info.last_access_time,
            info.last_write_time,
            info.change_time,
        ];
        match signed.iter().all(|&n| i64::try_from(n).is_ok()) {
            true => Ok(info),
            false => Err(Wrong::NotUnderstood),
        }
    }

    fn page(&mut self, room: usize) -> Understood<Page> {
        let last = self.flag()?;
        let (mut entries, mut left) = (Vec::new(), room);
        while !self.0.is_empty() {
            let units = usize::from(self.byte()?);
            let mut name = Body(self.take(2 * units)?);
            let name = name.units_to_end()?;
            let separates = |&u: &u16| [0, b'/'.into(), b'\\'.into()].contains(&u);
            let Some(rest) = left.checked_sub(entry_size(units)) else {
                return Err(Wrong::NotUnderstood);
            };
            if !(1..=MAX_NAME).contains(&units) || name.iter().any(separates) {
                return Err(Wrong::NotUnderstood);
            }
            left = rest;
            let info = self.info()?;
            entries.push(Entry { name, info });
        }
        // Windows would take it for the end of the directory
        if entries.is_empty() && !last {
            return Err(Wrong::NotUnderstood);
        }
        Ok(Page { entries, last })
    }
}

fn text(bytes: &[u8]) -> Understood<String> {
    String::from_utf8(bytes.to_vec()).map_err(|_| Wrong::NotUnderstood)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().collect()
    }

    fn info() -> FileInfo {
        FileInfo {
            attributes: ATTRIBUTE_NORMAL,
            allocation_size: 8192,
            file_size: 5000,
            creation_time: 1,
            last_access_time: 2,
            last_write_time: 3,
            change_time: 4,
            index_number: u64::MAX,
            ..FileInfo::default()
        }
    }

    fn page(names: &[&str], last: bool) -> Page {
        let entry = |name: &&str| Entry {
            name: wide(name),
            info: info(),
        };
        Page {
            entries: names.iter().map(entry).collect(),
            last,
        }
    }

    const ROOM: usize = 400;

    fn questions() -> Vec<Question> {
        let read = Question::Read {
            file: 7,
            at: 1 << 40,
            len: u32::MAX,
        };
        let list = |after: Option<&str>| Question::List {
            file: 1,
            after: after.map(wide),
            room: ROOM,
        };
        let line = |text: &[u8], again| Given::Line(Zeroizing::new(text.to_vec()), again);
        vec![
            Question::Passphrase(line(b"secret", true)),
            Question::Passphrase(line(b"", false)),
            Question::Passphrase(Given::Ended),
            Question::Passphrase(Given::Failed("why".into())),
            Question::Attributes(wide("\\")),
            Question::Open(vec![0x5c, 0xd800]),
            Question::Close(3),
            read,
            list(None),
            list(Some("")),
            list(Some("a")),
            Question::Damage,
        ]
    }

    fn answers() -> Vec<Said> {
        let facts = Facts {
            size: 1,
            serial: u32::MAX,
            locked: true,
            cut_off: false,
        };
        let note = |what, name: Option<&[u8]>| {
            Said::Note(Note {
                what,
                of: ((1, 4096), name.map(<[u8]>::to_vec)),
                path: "/é".into(),
                why: "damaged".into(),
            })
        };
        vec![
            Said::NeedsPassphrase,
            Said::Ready(facts),
            note(What::Unread, None),
            note(What::UnreadFolder, None),
            note(What::LeftOut, Some(b"\xff")),
            Said::Damage(Damage::of_btrees(&["dirents"])),
            Said::Refused(Status::NAME_NOT_FOUND),
            Said::Attributes(ATTRIBUTE_DIRECTORY),
            Said::Opened(9, info()),
            Said::Data(b"data".to_vec()),
            Said::Page(page(&[".", "ab"], false)),
            Said::Page(page(&[], true)),
            Said::NoMore,
        ]
    }

    fn asked(q: &Question) -> Vec<u8> {
        let mut to = Vec::new();
        q.write(&mut to).unwrap();
        to
    }

    fn said(s: &Said) -> Vec<u8> {
        let mut to = Vec::new();
        s.write(&mut to).unwrap();
        to
    }

    #[test]
    fn a_message_comes_as_it_was_sent_and_the_next_one_after_it() {
        for q in questions() {
            let bytes = asked(&q);
            let two = [&bytes[..], &bytes].concat();
            let mut from = &two[..];
            for _ in 0..2 {
                let got = Question::read(&mut from).unwrap().unwrap();
                assert_eq!(asked(&got), bytes);
            }
            assert!(Question::read(&mut from).unwrap().is_none());
        }
        for s in answers() {
            let bytes = said(&s);
            let two = [&bytes[..], &bytes].concat();
            let mut from = &two[..];
            for _ in 0..2 {
                assert_eq!(said(&Said::read(&mut from, ROOM).unwrap()), bytes);
            }
            assert_eq!(Said::read(&mut from, ROOM).err(), Some(Wrong::Ended));
        }
    }

    #[test]
    fn a_message_that_is_cut_anywhere_is_none() {
        for s in answers() {
            let bytes = said(&s);
            for len in 0..bytes.len() {
                let got = Said::read(&mut &bytes[..len], ROOM);
                assert_eq!(got.err(), Some(Wrong::Ended), "{len}");
            }
        }
        for q in questions() {
            let bytes = asked(&q);
            for len in 0..bytes.len() {
                assert!(Question::read(&mut &bytes[..len]).unwrap().is_none());
            }
        }
    }

    /// @bytes, a message, with @body in place of its own.
    fn with_body(bytes: &[u8], body: &[u8]) -> Vec<u8> {
        let len = (body.len() as u32).to_le_bytes();
        [&bytes[..5], &len, body].concat()
    }

    #[test]
    fn a_body_that_is_too_short_or_too_long_is_not_understood() {
        for s in answers() {
            let bytes = said(&s);
            let body = &bytes[HEADER..];
            // all of data is data, and entries can be fewer
            if matches!(s, Said::Data(_) | Said::Page(_)) {
                continue;
            }
            for cut in 0..body.len() {
                let short = with_body(&bytes, &body[..cut]);
                let got = Said::read(&mut &short[..], ROOM);
                assert_eq!(got.err(), Some(Wrong::NotUnderstood), "{cut}");
            }
            let long = with_body(&bytes, &[body, b"\0"].concat());
            let got = Said::read(&mut &long[..], ROOM);
            assert_eq!(got.err(), Some(Wrong::NotUnderstood));
        }
    }

    #[test]
    fn a_length_is_not_believed_and_takes_no_memory() {
        // no more than was asked for, whatever comes
        let data = said(&Said::Data(vec![7; 11]));
        assert!(Said::read(&mut &data[..], 11).is_ok());
        assert_eq!(
            Said::read(&mut &data[..], 10).err(),
            Some(Wrong::NotUnderstood)
        );
        let pages = Said::Page(page(&["ab", "cd"], true));
        let room = 2 * entry_size(2);
        assert!(Said::read(&mut &said(&pages)[..], room).is_ok());
        let got = Said::read(&mut &said(&pages)[..], room - 1);
        assert_eq!(got.err(), Some(Wrong::NotUnderstood));
        // every kind with the largest length there is
        for kind in 0..=u8::MAX {
            let header = [&MAGIC[..], &[kind], &u32::MAX.to_le_bytes()].concat();
            let got = Said::read(&mut &header[..], ROOM);
            assert_eq!(got.err(), Some(Wrong::NotUnderstood), "{kind}");
            assert!(Question::read(&mut &header[..]).is_err());
        }

        /// It fails if more is asked of it at once than may be taken.
        struct Little(Vec<u8>);
        impl Read for Little {
            fn read(&mut self, to: &mut [u8]) -> io::Result<usize> {
                assert!(to.len() <= AT_ONCE);
                let n = to.len().min(self.0.len());
                to[..n].copy_from_slice(&self.0[..n]);
                self.0.drain(..n);
                Ok(n)
            }
        }
        let claimed = [&MAGIC[..], &[40], &u32::MAX.to_le_bytes(), b"little"].concat();
        let got = Said::read(&mut Little(claimed), usize::MAX);
        assert_eq!(got.err(), Some(Wrong::Ended));
    }

    #[test]
    fn what_windows_must_not_be_told_is_not_understood() {
        let wrong =
            |s: &Said| Said::read(&mut &said(s)[..], ROOM).err() == Some(Wrong::NotUnderstood);
        let names = ["a\\b", "a/b", "a\0", ""];
        for name in names {
            assert!(wrong(&Said::Page(page(&[name], true))), "{name:?}");
        }
        assert!(wrong(&Said::Page(page(&[], false))));
        let huge = FileInfo {
            file_size: 1 << 63,
            ..info()
        };
        assert!(wrong(&Said::Opened(1, huge)));
        // that nothing went wrong is no reason to refuse
        let refused = said(&Said::Refused(Status::IO_ERROR));
        for nth in 0..=u8::MAX {
            match Said::read(&mut &with_body(&refused, &[nth])[..], ROOM) {
                Ok(Said::Refused(why)) => assert_eq!(why, REFUSALS[usize::from(nth)]),
                got => assert_eq!(got.err(), Some(Wrong::NotUnderstood)),
            }
        }
        assert!(!REFUSALS.contains(&Status::SUCCESS));
    }

    #[test]
    fn what_something_else_printed_is_not_understood() {
        let good = said(&Said::NoMore);
        for stray in ["a line of upstream's\n", "\n", "b", "\x1dbcw is here\n\n\n"] {
            let bytes = [stray.as_bytes(), &good].concat();
            let got = Said::read(&mut &bytes[..], ROOM);
            assert_eq!(got.err(), Some(Wrong::NotUnderstood), "{stray:?}");
        }
    }

    #[test]
    fn garbage_leads_to_no_panic() {
        // xorshift: the same bytes each time
        let mut x = 0x2545_f491_4f6c_dd1du64;
        let mut byte = || {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            (x >> 32) as u8
        };
        let all: Vec<Vec<u8>> = answers().iter().map(said).collect();
        let asked: Vec<Vec<u8>> = questions().iter().map(asked).collect();
        for nth in 0..100_000 {
            let mut bytes = all[nth % all.len()].clone();
            let at = usize::from(byte()) % bytes.len();
            bytes[at] = byte();
            let _ = Said::read(&mut &bytes[..], ROOM);
            let mut bytes = asked[nth % asked.len()].clone();
            let at = usize::from(byte()) % bytes.len();
            bytes[at] = byte();
            let _ = Question::read(&mut &bytes[..]);
            let body: Vec<u8> = (0..byte() % 100).map(|_| byte()).collect();
            let kind = 33 + byte() % 10;
            let len = (body.len() as u32).to_le_bytes();
            let bytes = [&MAGIC[..], &[kind], &len, &body].concat();
            let _ = Said::read(&mut &bytes[..], ROOM);
        }
    }
}

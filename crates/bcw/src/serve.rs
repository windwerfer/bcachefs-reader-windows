// SPDX-License-Identifier: GPL-2.0
//! The half of a drive that has the engine: opens the disk and answers the questions of
//! front.rs, one after the other, until nobody asks any more.

use crate::damage::Damage;
use crate::drive::Drive;
use crate::engine::Image;
use crate::host;
use crate::messages::{Facts, Given, Note, Question, Said, What, Wrong};
use crate::sieve;
use crate::walk::Tree;
use bcw_core::cli::Source;
use bcw_core::error::{Class, Error, Result};
use std::cell::RefCell;
use std::io::{self, Read, Write};

/// The two ends that this process has.
pub struct Ends<'a> {
    pub from: &'a mut dyn Read,
    pub to: &'a mut dyn Write,
}

/// @source's filesystem for whoever is at the other @ends.
pub fn serve(source: &Source, ends: Ends<'_>) -> Result<()> {
    let Ends { from, to } = ends;
    let img = Image::open_asking(source, Some(&mut || passphrase(from, to)))?;
    let facts = img.facts(source);
    let mut news = |all: bool| match all {
        true => img.damage(),
        false => img.new_damage(),
    };
    answer(&img, facts, &mut news, Ends { from, to })
}

fn passphrase(from: &mut dyn Read, to: &mut dyn Write) -> Given {
    if let Err(why) = Said::NeedsPassphrase.write(to) {
        return Given::Failed(why.to_string());
    }
    match Question::read(from) {
        Ok(Some(Question::Passphrase(given))) => given,
        _ => Given::Ended,
    }
}

/// Answers from @img. @news gives what is known of damage, or None if that is what it was
/// when it was last asked; asked for all, it looks everywhere.
pub fn answer(
    img: &dyn Tree,
    facts: Facts,
    news: &mut dyn FnMut(bool) -> Option<Damage>,
    ends: Ends<'_>,
) -> Result<()> {
    let to = RefCell::new(ends.to);
    let say = |said: &Said| said.write(&mut **to.borrow_mut());
    // if it cannot be said the answer after it cannot either
    let mut note = |note: Note| {
        if note.what != What::LeftOut {
            sieve::lost();
        }
        let _ = say(&Said::Note(note));
    };
    let mut damage = None;
    let mut tell_damage = |all: bool| -> io::Result<()> {
        let found = news(all);
        if found.is_some() && found != damage {
            if found.as_ref().is_some_and(Damage::is_error) {
                sieve::lost();
            }
            damage.clone_from(&found);
            found.map_or(Ok(()), |d| say(&Said::Damage(d)))?;
        }
        Ok(())
    };
    let gone = |e: io::Error| host("the other part of bcw", &e);

    let mut drive = Drive::new(img, &mut note);
    tell_damage(true).map_err(gone)?;
    say(&Said::Ready(facts)).map_err(gone)?;
    loop {
        let question = match Question::read(ends.from) {
            Ok(Some(question)) => question,
            Ok(None) => return Ok(()),
            Err(Wrong::Ended | Wrong::NotUnderstood) => {
                let why = "the two parts of bcw do not understand each other";
                return Err(Error::new(Class::HostIo, why));
            }
        };
        #[cfg(debug_assertions)]
        crate::parts::crash::at(&question, &drive);
        let Some(answer) = answered(&mut drive, question) else {
            continue;
        };
        tell_damage(matches!(answer, Said::NoMore)).map_err(gone)?;
        say(&answer).map_err(gone)?;
    }
}

fn answered(drive: &mut Drive<'_>, question: Question) -> Option<Said> {
    let answer = match question {
        Question::Open(path) => drive
            .open(&path)
            .map(|(file, info)| Said::Opened(file, info)),
        Question::Close(file) => {
            drive.close(file);
            return None;
        }
        Question::Refuse(path) => {
            drive.refuse(&path);
            return None;
        }
        Question::Read { file, at, len } => drive.read(file, at, len).map(Said::Data),
        Question::List { file, after, room } => {
            drive.list(file, after.as_deref(), room).map(Said::Page)
        }
        Question::Damage => Ok(Said::NoMore),
        Question::Passphrase(_) => return None,
    };
    Some(answer.unwrap_or_else(Said::Refused))
}

// SPDX-License-Identifier: GPL-2.0
//! Failures, each with an exit code that stays stable: scripts and the
//! corpus tests tell a refusal from a crash by it.

use std::fmt;

/// What kind of failure ended a command. The code is the process exit code.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Class {
    /// Wrong arguments: read the usage line.
    Usage,
    /// The host side failed: the image file cannot be read, or the export
    /// directory cannot be written.
    HostIo,
    /// The image is not a filesystem this build reads: damaged, a future
    /// version, or a feature not supported yet.
    Open,
    /// A path inside the image does not exist.
    NotFound,
    /// The filesystem opened, but reading metadata or data failed; or all of
    /// it was read, but part of what it was read from is damaged, or a disk
    /// of it was not given, so files may be missing or wrong.
    Read,
    /// A name inside the image cannot be represented on Windows, and none was to
    /// be changed; nothing was written.
    Name,
}

impl Class {
    pub fn exit_code(self) -> i32 {
        match self {
            Class::Usage => 2,
            Class::HostIo => 3,
            Class::Open => 4,
            Class::NotFound => 5,
            Class::Read => 6,
            Class::Name => 7,
        }
    }

    /// Every code a clean failure may exit with: anything else is a crash.
    pub const CODES: [i32; 6] = [2, 3, 4, 5, 6, 7];

    /// The kind of failure that ends with @code.
    pub fn of_code(code: i32) -> Option<Class> {
        let all = [
            Class::Usage,
            Class::HostIo,
            Class::Open,
            Class::NotFound,
            Class::Read,
            Class::Name,
        ];
        all.into_iter().find(|class| class.exit_code() == code)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Error {
    pub class: Class,
    pub msg: String,
}

impl Error {
    pub fn new(class: Class, msg: impl Into<String>) -> Self {
        Error {
            class,
            msg: msg.into(),
        }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.msg)
    }
}

impl std::error::Error for Error {}

pub type Result<T> = std::result::Result<T, Error>;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes_are_stable_and_distinct() {
        let all = [
            Class::Usage,
            Class::HostIo,
            Class::Open,
            Class::NotFound,
            Class::Read,
            Class::Name,
        ];
        let codes: Vec<i32> = all.iter().map(|c| c.exit_code()).collect();
        assert_eq!(codes, Class::CODES);
        assert!(!codes.contains(&0) && !codes.contains(&1) && !codes.contains(&101));
    }

    #[test]
    fn displays_its_message() {
        let e = Error::new(Class::Open, "image.img: not a bcachefs filesystem");
        assert_eq!(e.to_string(), "image.img: not a bcachefs filesystem");
        assert_eq!(e.class, Class::Open);
    }

    #[test]
    fn each_code_has_its_kind_and_no_other_has_one() {
        for code in Class::CODES {
            assert_eq!(Class::of_code(code).map(Class::exit_code), Some(code));
        }
        for code in [0, 1, 8, 101, -1] {
            assert_eq!(Class::of_code(code), None);
        }
    }
}

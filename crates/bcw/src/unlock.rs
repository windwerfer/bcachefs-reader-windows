// SPDX-License-Identifier: GPL-2.0
//! The key of a passphrase-locked filesystem. Asking for the passphrase is
//! fs/'s: without a key, its open does (request_key()). Here are the
//! passphrase file, as upstream's `mount --passphrase-file` reads one, the same
//! question for an engine whose stdin is not the user's, and the bound on what a
//! damaged superblock may have scrypt do.

use crate::engine::engine_error;
use crate::host;
use crate::messages::Given;
use crate::walk::host_shown;
use bcachefs_kernel::errcode::{BchError, Errcode};
use bcachefs_kernel::format::Key;
use bcachefs_kernel::opts::OptsGiven;
use bcachefs_kernel::sb::io::read_super_silent;
use bcachefs_kernel::util::prompt::without_line_ending;
use bcw_core::error::{Class, Error, Result};
use std::ffi::CString;
use std::path::Path;
use zeroize::Zeroizing;

/// scrypt's memory, N * r * 128 bytes, as a power of two: 1 GiB. Upstream's
/// format asks for 16 MiB.
const KDF_MEMORY_LOG2_MAX: u32 = 30;
/// scrypt's work, N * r * p, as a power of two: 32 times that of upstream's
/// format.
const KDF_WORK_LOG2_MAX: u32 = 26;

/// Asks the user for a passphrase, in place of fs/.
pub type Ask<'a> = &'a mut dyn FnMut() -> Given;

/// Where a passphrase comes from.
pub enum From<'a> {
    File(&'a Path),
    User(Ask<'a>),
    /// fs/ asks.
    Engine,
}

/// The key for the filesystem on @devs, if it is locked and @from is not fs/ itself; and whether
/// it is locked. @opts are those of the open to come, and @not_opened says its errors.
pub fn user_key(
    devs: &[CString],
    opts: &OptsGiven,
    mut from: From<'_>,
    not_opened: &dyn Fn(BchError) -> Error,
) -> Result<(Option<Key>, bool)> {
    let (mut key, mut locked) = (None, false);
    for dev in devs {
        // what is wrong with a superblock, the open says
        let Ok(handle) = read_super_silent(dev, &mut opts.clone()) else {
            continue;
        };
        let sb = handle.sb();
        let Some(crypt) = sb.crypt().filter(|c| c.key().is_encrypted()) else {
            continue;
        };
        check_kdf(crypt.scrypt_n(), crypt.scrypt_r(), crypt.scrypt_p())?;
        locked = true;
        if key.is_some() {
            continue;
        }

        // None: it is the wrong one
        let derived = |passphrase: &[u8]| {
            let derived = crypt.derive_passphrase(passphrase)?;
            let mut sb_key = crypt.key().clone();
            sb_key.chacha20(&derived, sb.nonce());
            Ok((!sb_key.is_encrypted()).then_some(derived))
        };
        key = match &mut from {
            From::Engine => None,
            From::User(ask) => Some(asked(ask, &derived).map_err(not_opened)?),
            From::File(file) => {
                let found = derived(without_line_ending(read(file)?.as_bytes()))
                    .map_err(|e: BchError| engine_error(Class::Open, "the passphrase's key", &e))?;
                let wrong = || format!("{}: incorrect passphrase", host_shown(file));
                Some(found.ok_or_else(|| Error::new(Class::Open, wrong()))?)
            }
        };
    }
    Ok((key, locked))
}

/// The key that a passphrase gives, or None if it is the wrong one.
type Derive<'a> = &'a dyn Fn(&[u8]) -> std::result::Result<Option<Key>, BchError>;

/// The key @derived gives for what @ask says, with the words and errors of fs/'s
/// passphrase_key().
fn asked(
    ask: &mut dyn FnMut() -> Given,
    derived: Derive<'_>,
) -> std::result::Result<Key, BchError> {
    let why = loop {
        match ask() {
            Given::Line(line, again) => match derived(&line)? {
                Some(key) => return Ok(key),
                None if again => {}
                None => return Err(Errcode::ENOKEY_passphrase_rejected.into()),
            },
            Given::Ended => break "no passphrase read: end of file on stdin".into(),
            Given::Failed(why) => break format!("error reading passphrase: {why}"),
        }
    };
    eprintln!("{why}");
    Err(Errcode::no_encryption_key.into())
}

fn read(file: &Path) -> Result<Zeroizing<String>> {
    std::fs::read_to_string(file)
        .map(Zeroizing::new)
        .map_err(|e| host(host_shown(file), &e))
}

/// The parameters are the superblock's, as powers of two: an allocation that
/// fails aborts the process, and a derivation can take years.
fn check_kdf(n: u16, r: u16, p: u16) -> Result<()> {
    let [n, r, p] = [n, r, p].map(u32::from);
    if n + r + 7 > KDF_MEMORY_LOG2_MAX || n + r + p > KDF_WORK_LOG2_MAX {
        return Err(Error::new(
            Class::Open,
            format!(
                "the superblock's scrypt parameters (N=2^{n}, r=2^{r}, p=2^{p}) are far beyond \
                 what bcachefs uses: damaged, or made to exhaust this machine"
            ),
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_user_is_asked_until_the_passphrase_is_right_and_a_pipe_once() {
        let line = |text: &[u8], again| Given::Line(Zeroizing::new(text.to_vec()), again);
        let asked = |mut answers: Vec<Given>| {
            let got = asked(&mut || answers.remove(0), &|passphrase| {
                Ok((passphrase == b"right").then(Key::default))
            });
            (got.map(drop).map_err(|e| e.to_string()), answers.len())
        };
        let console = vec![line(b"", true), line(b"wrong", true), line(b"right", true)];
        assert_eq!(asked(console), (Ok(()), 0));
        let pipe = vec![line(b"wrong", false), line(b"right", false)];
        let (got, left) = asked(pipe);
        assert!(got.unwrap_err().contains("ENOKEY_passphrase_rejected"));
        assert_eq!(left, 1);
        for none in [Given::Ended, Given::Failed("nobody".into())] {
            let (got, _) = asked(vec![line(b"wrong", true), none]);
            assert!(got.unwrap_err().contains("no_encryption_key"));
        }
    }

    #[test]
    fn only_affordable_key_derivations_run() {
        // upstream's kdf_init()
        assert!(check_kdf(14, 3, 4).is_ok());
        // never set: fs/ says so
        assert!(check_kdf(0, 0, 0).is_ok());
        for (n, r, p) in [(40, 3, 0), (14, 3, 12), (0, 0, 29), (65535, 65535, 65535)] {
            assert_eq!(check_kdf(n, r, p).unwrap_err().class, Class::Open);
        }
    }
}

// SPDX-License-Identifier: GPL-2.0
//! The program as its two processes, where the second one crashes or is stopped. A build for
//! tests crashes when BCW_TEST_CRASH asks for it; a release build does not know that.
#![cfg(debug_assertions)]

use std::path::PathBuf;
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

const CRASHED: &str = "bcw: The part that reads the disk has stopped unexpectedly. ";
const MAY: &str = "The disk may be damaged, or this is a fault in the program. Nothing on the disk \
                   was changed.";
const REPORT: &str = "bcw: The next lines are for a report of the fault:\n";

fn bcw(how: &str, args: &[&str]) -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_bcw"));
    c.args(args).env("BCW_TEST_CRASH", how).stdin(Stdio::null());
    c
}

fn said(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).replace("\r\n", "\n")
}

fn ended(how: &str, args: &[&str]) -> (Option<i32>, String) {
    let out = bcw(how, args).output().unwrap();
    assert_eq!(out.stdout, b"");
    (out.status.code(), said(&out))
}

struct Scratch(PathBuf);

impl Scratch {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("bcw-parts-{}-{name}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        Scratch(dir)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn a_panic_of_any_thread_is_said_in_plain_words_after_its_own() {
    for how in ["panic", "thread"] {
        let (code, said) = ended(how, &["list", "no.img"]);
        assert_eq!(code, Some(6), "{said}");
        let (before, after) = said.split_once(REPORT).unwrap();
        assert_eq!((before, after.matches(" panicked at ").count()), ("\n", 1));
        assert!(said.ends_with(&format!("\n{CRASHED}{MAY}\n")), "{said}");
    }
}

#[test]
fn a_panic_ends_the_process_while_the_main_thread_has_stdout_and_the_engine_works() {
    let to = Scratch::new("work");
    let (img, err) = (to.0.join("no.img"), to.0.join("err"));
    std::fs::write(&img, vec![0; 1 << 20]).unwrap();
    let mut first = bcw("work", &["list", img.to_str().unwrap()])
        .stderr(std::fs::File::create(&err).unwrap())
        .spawn()
        .unwrap();
    let until = Instant::now() + Duration::from_secs(60);
    let status = loop {
        if let Some(status) = first.try_wait().unwrap() {
            break status;
        }
        if Instant::now() > until {
            first.kill().unwrap();
            panic!("no end: {}", std::fs::read_to_string(&err).unwrap());
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    let said = std::fs::read_to_string(&err).unwrap();
    assert_eq!(status.code(), Some(6), "{said}");
    assert!(said.contains(REPORT) && said.contains(CRASHED), "{said}");
}

#[test]
fn a_failed_allocation_is_not_called_damage() {
    let (code, said) = ended("memory", &["check", "no.img"]);
    assert_eq!(code, Some(6), "{said}");
    assert!(said.contains(CRASHED), "{said}");
    assert!(said.contains(" there was not enough memory, "), "{said}");
    assert!(!said.contains("damaged"), "{said}");
}

#[test]
fn a_full_stack_is_a_crash() {
    let (code, said) = ended("stack", &["subvolumes", "no.img"]);
    assert_eq!(code, Some(6), "{said}");
    assert!(said.contains(CRASHED), "{said}");
}

#[test]
fn an_export_that_crashed_says_what_is_there() {
    const LEFT: &str = " but the list of the skipped files is missing. Another export needs a new \
                        folder.";
    let to = Scratch::new("export");
    let args = ["export", "no.img", to.0.to_str().unwrap()];
    let (code, said) = ended("panic", &args);
    assert_eq!((code, said.contains(LEFT)), (Some(6), false), "{said}");
    std::fs::write(to.0.join("a"), b"1").unwrap();
    let (code, said) = ended("panic", &args);
    assert_eq!((code, said.contains(LEFT)), (Some(6), true), "{said}");
}

#[test]
fn a_check_that_crashed_calls_its_list_not_complete() {
    let to = Scratch::new("check");
    let list = to.0.join("bad.txt");
    std::fs::write(&list, b"").unwrap();
    let args = ["check", "no.img", "--list", list.to_str().unwrap()];
    let (code, said) = ended("panic", &args);
    assert_eq!(code, Some(6));
    assert!(said.ends_with("bad.txt is not complete.\n"), "{said}");
}

#[test]
fn the_second_process_has_the_exit_code_and_the_words_of_one() {
    let (code, said) = ended("", &["list", "surely-no-such.img"]);
    assert_eq!(code, Some(3), "{said}");
    assert!(said.starts_with("bcw: surely-no-such.img: "), "{said}");
    assert_eq!(said.lines().count(), 1, "{said}");
}

#[test]
fn the_engine_s_log_is_shown_only_if_something_is_lost() {
    const LOG: &str = "a line of the log\n";
    let to = Scratch::new("log");
    let img = to.0.join("empty.img");
    std::fs::write(&img, vec![0; 1 << 20]).unwrap();
    // nothing of a disk was read, and the image is refused
    for (img, code, shown) in [("no.img", 3, false), (img.to_str().unwrap(), 4, true)] {
        let args = ["list", img];
        let (got, said) = ended("log", &args);
        assert_eq!((got, said.contains(LOG)), (Some(code), shown), "{said}");
        assert!(said.lines().last().unwrap().starts_with("bcw: "), "{said}");
        assert!(!said.contains('\u{1e}'), "{said}");
        let all = bcw("log", &args)
            .env("BCW_ENGINE_LOG", "1")
            .output()
            .unwrap();
        assert!(self::said(&all).starts_with(LOG));
    }
}

#[test]
fn what_reads_no_image_needs_no_second_process() {
    for (args, code) in [
        (&["help"][..], 0),
        (&["version"], 0),
        (&["nonsense"], 2),
        (&["list"], 2),
    ] {
        let out = bcw("panic", args).output().unwrap();
        assert_eq!(out.status.code(), Some(code), "{}", said(&out));
    }
}

#[test]
fn the_second_process_starts_no_third() {
    let out = bcw("panic", &["--engine-part", "list", "no.img"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(101));
    let again = ["--engine-part", "--engine-part", "list", "no.img"];
    let out = bcw("", &again).output().unwrap();
    assert_eq!(out.status.code(), Some(2), "{}", said(&out));
}

#[cfg(unix)]
mod stopped {
    use super::*;
    use std::io::{BufRead, BufReader};
    use std::os::unix::process::{CommandExt, ExitStatusExt};
    use std::process::{Child, ChildStderr};

    /// bcw in a process group of its own, as a shell starts it, and its second process.
    fn waiting() -> (Child, BufReader<ChildStderr>, String) {
        let mut c = bcw("wait", &["list", "no.img"]);
        let mut first = c.process_group(0).stderr(Stdio::piped()).spawn().unwrap();
        let mut err = BufReader::new(first.stderr.take().unwrap());
        let mut line = String::new();
        err.read_line(&mut line).unwrap();
        let second = line.trim().strip_prefix("waiting: ").unwrap().to_owned();
        assert_ne!(second, first.id().to_string());
        (first, err, second)
    }

    fn kill(signal: &str, whom: &str) {
        let sent = Command::new("kill").args([signal, "--", whom]).status();
        assert!(sent.unwrap().success());
    }

    #[test]
    fn ctrl_c_ends_both() {
        let (mut first, mut err, second) = waiting();
        kill("-INT", &format!("-{}", first.id()));
        let status = first.wait().unwrap();
        assert!(status.signal() == Some(2) || status.code() == Some(130));
        // its end closes stderr
        let mut rest = String::new();
        std::io::Read::read_to_string(&mut err, &mut rest).unwrap();
        assert!(rest.is_empty() || rest == "bcw: stopped\n", "{rest}");
        let until = Instant::now() + Duration::from_secs(10);
        while std::path::Path::new("/proc").join(&second).exists() {
            assert!(Instant::now() < until, "{second} is still there");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// Where SIGCHLD is ignored nobody can wait for a process.
    #[test]
    fn a_second_process_whose_end_is_not_known_is_not_run_again() {
        const UNKNOWN: &str = "bcw: Nobody knows how the part that reads the disk has ended (";
        let ended = |how: &str| {
            let out = Command::new("env")
                .args(["--ignore-signal=CHLD", env!("CARGO_BIN_EXE_bcw")])
                .args(["list", "no.img"])
                .env("BCW_TEST_CRASH", how)
                .output()
                .unwrap();
            (out.status.code(), said(&out))
        };
        let (code, said) = ended("");
        assert_eq!(code, Some(3), "{said}");
        assert_eq!(said.matches("bcw: no.img: ").count(), 1, "{said}");
        assert!(said.lines().last().unwrap().starts_with(UNKNOWN), "{said}");
        let (code, said) = ended("panic");
        assert_eq!(code, Some(3), "{said}");
        assert_eq!(said.matches(" panicked at ").count(), 1, "{said}");
        assert!(said.lines().last().unwrap().starts_with(UNKNOWN), "{said}");
    }

    #[test]
    fn a_second_process_that_was_killed_is_no_crash() {
        for (signal, code) in [("-KILL", 137), ("-TERM", 143)] {
            let (mut first, mut err, second) = waiting();
            kill(signal, &second);
            assert_eq!(first.wait().unwrap().code(), Some(code));
            let mut rest = String::new();
            std::io::Read::read_to_string(&mut err, &mut rest).unwrap();
            assert_eq!(rest, "bcw: stopped\n");
        }
    }
}

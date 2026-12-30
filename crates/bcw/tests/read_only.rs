// SPDX-License-Identifier: GPL-2.0
//! bcw stays a reader: its sources call none of fs/'s namespace writes or
//! commits, and open nothing read-write. The fixture writer, which does, is
//! bc-fixture in bcachefs-test-images (fixture/, pinned by CORPUS).

const SOURCES: [(&str, &str); 35] = [
    ("asked.rs", include_str!("../src/asked.rs")),
    ("check.rs", include_str!("../src/check.rs")),
    ("damage.rs", include_str!("../src/damage.rs")),
    ("doubt.rs", include_str!("../src/doubt.rs")),
    ("drive.rs", include_str!("../src/drive.rs")),
    ("ending.rs", include_str!("../src/ending.rs")),
    ("engine.rs", include_str!("../src/engine.rs")),
    ("export.rs", include_str!("../src/export.rs")),
    ("folders.rs", include_str!("../src/folders.rs")),
    ("front.rs", include_str!("../src/front.rs")),
    ("front_tests.rs", include_str!("../src/front_tests.rs")),
    ("journal.rs", include_str!("../src/journal.rs")),
    ("judge.rs", include_str!("../src/judge.rs")),
    ("kept.rs", include_str!("../src/kept.rs")),
    ("left.rs", include_str!("../src/left.rs")),
    ("lib.rs", include_str!("../src/lib.rs")),
    ("lost.rs", include_str!("../src/lost.rs")),
    ("main.rs", include_str!("../src/main.rs")),
    ("messages.rs", include_str!("../src/messages.rs")),
    ("mount.rs", include_str!("../src/mount.rs")),
    ("origin.rs", include_str!("../src/origin.rs")),
    ("out.rs", include_str!("../src/out.rs")),
    ("parts.rs", include_str!("../src/parts.rs")),
    ("place.rs", include_str!("../src/place.rs")),
    ("renamed.rs", include_str!("../src/renamed.rs")),
    ("report.rs", include_str!("../src/report.rs")),
    ("rescue.rs", include_str!("../src/rescue.rs")),
    ("search.rs", include_str!("../src/search.rs")),
    ("second.rs", include_str!("../src/second.rs")),
    ("serve.rs", include_str!("../src/serve.rs")),
    ("sieve.rs", include_str!("../src/sieve.rs")),
    ("test_tree.rs", include_str!("../src/test_tree.rs")),
    ("unfinished.rs", include_str!("../src/unfinished.rs")),
    ("unlock.rs", include_str!("../src/unlock.rs")),
    ("walk.rs", include_str!("../src/walk.rs")),
];

const WRITES: [&str; 8] = [
    "create_trans",
    "link_trans",
    "unlink_trans",
    "rename_trans",
    "trans_commit_do",
    "inode::rm(",
    "set_read_only(false)",
    "set_nochanges(false)",
];

/// Lookups that can give an older state of an inode (docs/gaps.md, G7).
const OLD_INODE: [&str; 6] = [
    "find_by_inum(fs",
    "find_by_inum(self",
    "find_by_inum_trans(",
    "find_by_inum_nowarn_trans(",
    "find_by_inum_in_snapshot(",
    "BtreeIterFlags::CACHED",
];

fn none_mentions(words: &[&str]) {
    for (file, text) in SOURCES {
        for w in words {
            assert!(!text.contains(w), "crates/bcw/src/{file} mentions {w}");
        }
    }
}

#[test]
fn no_source_calls_a_write() {
    none_mentions(&WRITES);
}

#[test]
fn no_source_may_get_an_old_inode() {
    none_mentions(&OLD_INODE);
}

/// Every source file is one SOURCES checks; read from the tree, so only where
/// the tree is the host's.
#[cfg(not(windows))]
#[test]
fn every_source_is_checked() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut found: Vec<String> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    found.sort();
    let listed: Vec<&str> = SOURCES.iter().map(|(f, _)| *f).collect();
    assert_eq!(found, listed);
}

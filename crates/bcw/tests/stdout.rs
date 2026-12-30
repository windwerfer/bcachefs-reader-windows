// SPDX-License-Identifier: GPL-2.0
//! The stdout of the process that has a drive's engine holds its answers, so nothing in fs/ or
//! the OS ports may print there.
#![cfg(not(windows))]

use std::fs;
use std::path::Path;

/// Known ones: of the build, the unused print of a vendored crate, the prompt, which is not in
/// the Windows build, and exit(), which only flushes.
const KNOWN: [&str; 6] = [
    "fs/build.rs",
    "fs/build_config.rs",
    "fs/util/prompt/userspace.rs",
    "fs/vendor/bch_builtins/specialized_div_rem/binary_long.rs",
    "os/linux_user/shim/build.rs",
    "os/windows_user/process.rs",
];
const PRINTS: [&str; 6] = [
    "print!(",
    "println!(",
    "printf(",
    "puts(",
    "putchar(",
    "stdout()",
];

/// Whether @line has one of PRINTS as a word of its own, outside a comment.
fn prints(line: &str) -> bool {
    let code = line.split("//").next().unwrap_or_default();
    PRINTS.iter().any(|word| {
        code.match_indices(word).any(|(at, _)| {
            let before = code[..at].chars().next_back();
            !before.is_some_and(|c| c.is_alphanumeric() || c == '_')
        })
    })
}

fn search(dir: &Path, root: &Path, found: &mut Vec<String>) {
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        let kind = path.extension().and_then(|e| e.to_str());
        if path.is_dir() {
            search(&path, root, found);
        } else if matches!(kind, Some("rs" | "c" | "h")) {
            let text = String::from_utf8_lossy(&fs::read(&path).unwrap()).into_owned();
            if text.lines().any(prints) {
                let name = path.strip_prefix(root).unwrap();
                found.push(name.to_string_lossy().into_owned());
            }
        }
    }
}

#[test]
fn nothing_in_the_engine_prints_to_stdout() {
    assert!(prints("    println!(\"x\");") && prints("printf(\"x\")"));
    assert!(!prints("eprintln!(\"x\")") && !prints("snprintf(a)") && !prints("// println!("));
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../bcachefs-tools");
    let mut found = Vec::new();
    for dir in ["fs", "os/linux_user", "os/windows_user"] {
        search(&root.join(dir), &root, &mut found);
    }
    found.sort();
    assert_eq!(found, KNOWN);
}

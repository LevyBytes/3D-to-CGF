//! The owner's rules that a program can check, checked where the work is done: every
//! `cargo test` fails when a change breaks one. Each failure names the rule's ID and quotes it.
//!
//! Paths are relative to the package folder, where `cargo test` runs integration tests.

use std::path::{Path, PathBuf};

use threedimensionstocgf::crc::crc32;

/// Folders that hold build output or downloaded packages, not the repository's own files.
const SKIPPED: [&str; 4] = ["target", "node_modules", "dist", ".git"];

fn files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().to_string();
        if path.is_dir() {
            if !SKIPPED.contains(&name.as_str()) {
                files(&path, out);
            }
        } else {
            out.push(path);
        }
    }
}

/// Every text file of the repository with its text; a file holding a zero byte is binary.
fn text_files() -> Vec<(PathBuf, String)> {
    let mut all = Vec::new();
    files(Path::new("."), &mut all);
    all.into_iter()
        .filter_map(|p| {
            let bytes = std::fs::read(&p).ok()?;
            if bytes.contains(&0) {
                return None;
            }
            Some((p, String::from_utf8(bytes).ok()?))
        })
        .collect()
}

fn read(path: &str) -> String {
    std::fs::read_to_string(path).unwrap_or_else(|e| panic!("{path}: {e}"))
}

#[test]
fn text_files_use_lf_line_endings() {
    let crlf: Vec<_> = text_files().into_iter().filter(|(_, t)| t.contains('\r')).map(|(p, _)| p).collect();
    assert!(crlf.is_empty(), "rule e679b0a59b49, \"All text files use LF line endings.\", is broken by {crlf:#?}");
}

#[test]
fn the_code_reads_no_environment_variables() {
    // Written in pieces so this file does not match itself.
    let rust = [concat!("env", "::var"), concat!("var", "_os("), concat!("option", "_env!")];
    let script = [concat!("process", ".env"), concat!("import.meta", ".env")];
    let mut found = Vec::new();
    for (path, text) in text_files() {
        let ending = path.extension().and_then(|e| e.to_str()).unwrap_or("");
        let words: &[&str] = match ending {
            "rs" => &rust,
            "ts" | "tsx" | "js" | "mjs" => &script,
            _ => continue,
        };
        for (number, line) in text.lines().enumerate() {
            // The build's own version number is fixed when the program is compiled, not read
            // at run time: env!("CARGO_PKG_VERSION") stays allowed.
            if words.iter().any(|w| line.contains(w)) || (line.contains(concat!("env", "!(")) && !line.contains("CARGO_PKG_")) {
                found.push(format!("{}:{}: {}", path.display(), number + 1, line.trim()));
            }
        }
    }
    assert!(
        found.is_empty(),
        "the owner did not authorize environment variables (\"I did not authorize you to make environmental \
         variables for this project.\"); inputs go in as arguments. Found:\n{}",
        found.join("\n")
    );
}

#[test]
fn every_manifest_carries_the_published_identity() {
    // (file, exact text it must hold, the rule)
    let wanted = [
        ("Cargo.toml", "version = \"0.1.0\"", "44f870dcdc0a"),
        ("app/src-tauri/Cargo.toml", "version = \"0.1.0\"", "44f870dcdc0a"),
        ("app/src-tauri/tauri.conf.json", "\"version\": \"0.1.0\"", "44f870dcdc0a"),
        ("app/package.json", "\"version\": \"0.1.0\"", "44f870dcdc0a"),
        ("app/src-tauri/tauri.conf.json", "\"identifier\": \"levybytes.3dtocgf\"", "7c0147ebbc90"),
        ("app/src-tauri/tauri.conf.json", "\"productName\": \"3dtocgf\"", "7d70b1c7be5d"),
        ("app/src-tauri/tauri.conf.json", "\"title\": \"3D to CGF\"", "7d70b1c7be5d"),
        ("app/src-tauri/Cargo.toml", "[[bin]]\nname = \"3dtocgf\"", "7d70b1c7be5d"),
        ("app/index.html", "<title>3D to CGF</title>", "7d70b1c7be5d"),
        ("README.md", "# 3D to CGF", "7d70b1c7be5d"),
    ];
    let rules = [
        ("44f870dcdc0a", "The version of the first public release is 0.1.0, in every manifest and in what the program reports."),
        ("7c0147ebbc90", "The application identifier is levybytes.3dtocgf."),
        (
            "7d70b1c7be5d",
            "In prose the program and project are named \"3D to CGF\"; the executable on Windows and Linux, its command and its file names are 3dtocgf, matching the repository.",
        ),
    ];
    let mut broken = Vec::new();
    for (file, text, rule) in wanted {
        if !read(file).contains(text) {
            let words = rules.iter().find(|r| r.0 == rule).unwrap().1;
            broken.push(format!("{file} lacks {text:?}: rule {rule}, \"{words}\""));
        }
    }
    assert!(broken.is_empty(), "{}", broken.join("\n"));
    assert_eq!(env!("CARGO_PKG_VERSION"), "0.1.0", "rule 44f870dcdc0a: what the program reports");
}

#[test]
fn links_to_the_repository_use_its_exact_name() {
    let mut wrong = Vec::new();
    for (path, text) in text_files() {
        let link = concat!("github.com/", "LevyBytes/");
        for (at, _) in text.match_indices(link) {
            let rest = &text[at + link.len()..];
            let name: String = rest.chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_' || *c == '.').collect();
            if name != "3D-to-CGF" {
                wrong.push(format!("{}: {name}", path.display()));
            }
        }
    }
    assert!(
        wrong.is_empty(),
        "rule b65f879e9af8, \"The GitHub repository is LevyBytes/3D-to-CGF, and links to it use that exact name.\", is broken by {wrong:#?}"
    );
}

#[test]
fn the_repository_never_names_the_game() {
    // CRC-32 of the words, lower case with spaces removed, so this file does not publish them.
    const NEVER: [u32; 4] = [0xa9531729, 0x62b76ba1, 0x0a955a9d, 0x074c4593];
    let mut found = Vec::new();
    for (path, text) in text_files() {
        let named = format!("{}\n{}", path.display(), text).to_lowercase();
        let words: Vec<&str> = named.split(|c: char| !c.is_ascii_alphanumeric()).filter(|w| !w.is_empty()).collect();
        for i in 0..words.len() {
            // A name may be written as one word or as two or three in a row.
            let mut joined = String::new();
            for w in &words[i..words.len().min(i + 3)] {
                joined.push_str(w);
                if NEVER.contains(&crc32(joined.as_bytes())) {
                    found.push(format!("{}: {joined}", path.display()));
                }
            }
        }
    }
    found.dedup();
    assert!(
        found.is_empty(),
        "rule 82edf5e018c9, \"The repository and anything published from it never name the game the files are for or \
         advertise that purpose; the formats are described by their own names.\", is broken by {found:#?}"
    );
}

//! What the provider knows about the `svn` client without running it: how a
//! path is passed, how its errors map to the contract's codes, and how its
//! `--xml` output becomes contract replies. Everything here is pure, so it is
//! tested against recorded output (`test/fixtures/`) on machines without svn.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use lithe_plugin_sdk::vcs_codes;
use serde_json::{json, Value};

use crate::xml::{self, Element};

/// Longest failure message passed to the host, in bytes.
const MAX_MESSAGE_BYTES: usize = 4000;

/// A working-copy path as an svn target. svn reads the text after the last
/// `@` as a peg revision, so a trailing `@` keeps `a@b.txt` a file name. A
/// move or copy destination is not a target and is passed as it is.
pub fn target(path: &str) -> String {
    format!("{path}@")
}

/// Error and warning codes (`E155004`, `W150002`) svn printed, in order.
pub fn svn_codes(stderr: &str) -> Vec<&str> {
    stderr
        .lines()
        .filter_map(|line| {
            let rest = line.strip_prefix("svn: ")?;
            let rest = rest.strip_prefix("warning: ").unwrap_or(rest);
            let code = rest.get(..7)?;
            let bytes = code.as_bytes();
            let valid = (bytes[0] == b'E' || bytes[0] == b'W')
                && bytes[1..].iter().all(u8::is_ascii_digit)
                && rest[7..].starts_with(':');
            valid.then_some(code)
        })
        .collect()
}

/// The contract code of an svn error code. The first listed code svn printed
/// decides, so the outermost cause wins over the wrapper errors around it.
fn contract_code(code: &str) -> Option<&'static str> {
    Some(match code {
        // Working copy locked; previous operation not finished.
        "E155004" | "E155037" => vcs_codes::WORKING_COPY_LOCKED,
        // Format too old for this client; client too old for this format.
        "E155036" | "E155021" => vcs_codes::WORKING_COPY_UNSUPPORTED,
        // Out of date in the working copy, the repository, or the RA layer;
        // a conflict found while the server merged the commit.
        "E155011" | "E160028" | "E160024" | "E170004" => vcs_codes::OUT_OF_DATE,
        // A conflicted path is part of the operation.
        "E155015" => vcs_codes::CONFLICT,
        // Authorization failed; no credentials left to try; certificate not trusted.
        "E170001" | "E215004" | "E230001" => vcs_codes::AUTHENTICATION_FAILED,
        _ => return None,
    })
}

/// The error of a failed svn command: a contract code, or `None` for a
/// failure the host shows as a generic provider error, and the message.
pub fn classify_failure(stderr: &str) -> (Option<&'static str>, String) {
    let code = svn_codes(stderr).into_iter().find_map(contract_code);
    let trimmed = stderr.trim();
    let message = if trimmed.is_empty() {
        "svn failed without an error message."
    } else {
        trimmed
    };
    (code, truncate(message, MAX_MESSAGE_BYTES))
}

/// `text` cut to at most `bytes` bytes on a character boundary, with `...`.
fn truncate(text: &str, bytes: usize) -> String {
    if text.len() <= bytes {
        return text.to_owned();
    }
    let mut end = bytes - 3;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}...", &text[..end])
}

/// Whether svn said the path has no base to read: unversioned, added, or replaced.
pub fn lacks_base(stderr: &str) -> bool {
    let codes = svn_codes(stderr);
    codes
        .iter()
        .any(|code| matches!(*code, "W200005" | "W155010" | "E155010" | "E195002"))
        || stderr.contains("has no pristine version")
}

/// Whether svn said the path has no committed history yet (log, blame).
pub fn lacks_history(stderr: &str) -> bool {
    svn_codes(stderr)
        .iter()
        .any(|code| matches!(*code, "E195002" | "W155010" | "E155010"))
}

/// Whether `svn add` only skipped targets that were already versioned, which
/// still makes it exit with an error after adding the others.
pub fn only_already_versioned(stderr: &str) -> bool {
    let codes = svn_codes(stderr);
    codes.contains(&"W150002")
        && codes
            .iter()
            .all(|code| *code == "W150002" || *code == "E200009")
}

/// svn prints `W155007` and exits 0 when the root is not a working copy.
pub fn not_working_copy(stderr: &str) -> bool {
    svn_codes(stderr).contains(&"W155007")
}

/// A revision ID as the contract presents it.
pub fn revision_of(id: Option<&str>) -> Value {
    match id {
        Some(id) => json!({ "id": id, "display": format!("r{id}"), "kind": "number" }),
        None => Value::Null,
    }
}

/// Whether `value` is a revision number svn accepts.
pub fn is_revision_number(value: &str) -> bool {
    let bytes = value.as_bytes();
    !bytes.is_empty()
        && bytes.len() <= 16
        && bytes.iter().all(u8::is_ascii_digit)
        && (bytes[0] != b'0' || bytes.len() == 1)
}

/// A path svn printed, as a root-relative contract path. svn prints local
/// style, so Windows separators become `/`; the root itself is `None`.
pub fn relative_path(path: &str, windows: bool) -> Option<String> {
    let portable = if windows {
        path.replace('\\', "/")
    } else {
        path.to_owned()
    };
    if portable.is_empty() || portable == "." {
        return None;
    }
    Some(
        portable
            .strip_prefix("./")
            .map(str::to_owned)
            .unwrap_or(portable),
    )
}

/// What `svn info --xml` says about a root.
#[derive(Debug, PartialEq, Eq)]
pub struct Info {
    /// Its working revision.
    pub revision: Option<String>,
    pub url: Option<String>,
    /// The repository path history entries are relative to.
    pub repository_path: Option<String>,
}

impl Info {
    /// The location shown beside the working revision in the status panel:
    /// `url` with a readable path.
    ///
    /// Core reads the location as a URL: it drops user info, query, and
    /// fragment and rejects control characters. So only the path is decoded,
    /// and `?`, `#`, and control characters in it stay escaped.
    pub fn display_location(&self) -> Option<String> {
        let url = self.url.as_deref()?;
        let path = url
            .find("://")
            .map(|scheme| scheme + 3)
            .and_then(|authority| url[authority..].find('/').map(|slash| authority + slash))
            .unwrap_or(url.len());
        let mut location = url[..path].to_owned();
        for character in percent_decode(&url[path..]).chars() {
            if matches!(character, '?' | '#') || character.is_control() {
                for byte in character.encode_utf8(&mut [0; 4]).bytes() {
                    location.push_str(&format!("%{byte:02X}"));
                }
            } else {
                location.push(character);
            }
        }
        Some(location)
    }
}

/// Decodes `%XX` escapes of a URL path.
fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' && index + 2 < bytes.len() {
            let hex = std::str::from_utf8(&bytes[index + 1..index + 3]).unwrap_or("");
            if let Ok(byte) = u8::from_str_radix(hex, 16) {
                decoded.push(byte);
                index += 3;
                continue;
            }
        }
        decoded.push(bytes[index]);
        index += 1;
    }
    String::from_utf8_lossy(&decoded).into_owned()
}

/// `svn info --xml` of a root.
pub fn parse_info(source: &str) -> Result<Info, String> {
    let document = xml::parse(source)?;
    let entry = document
        .child("entry")
        .ok_or_else(|| "svn info printed no entry.".to_owned())?;
    let url = entry.text_of("url").map(str::to_owned);
    let repository_root = entry.child("repository").and_then(|r| r.text_of("root"));
    let relative_url = entry.text_of("relative-url");
    let repository_path = match (relative_url, &url, repository_root) {
        (Some(relative), _, _) if relative.starts_with("^/") => {
            Some(percent_decode(&relative[1..]))
        }
        (_, Some(url), Some(root)) if url.starts_with(root) => {
            let path = percent_decode(&url[root.len()..]);
            Some(if path.is_empty() {
                "/".to_owned()
            } else {
                path
            })
        }
        _ => None,
    };
    let revision = entry
        .attribute("revision")
        .filter(|revision| is_revision_number(revision))
        .map(str::to_owned);
    Ok(Info {
        revision,
        url,
        repository_path,
    })
}

/// One entry of `svn status --xml`, with what the operations need beyond the
/// reply: the svn item and both ends of a move.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StatusEntry {
    pub item: String,
    pub props: String,
    pub moved_from: Option<String>,
    pub moved_to: Option<String>,
    pub copied: bool,
    pub switched: bool,
    pub tree_conflicted: bool,
    pub locked: bool,
}

impl StatusEntry {
    /// Whether the entry is in a text, property, or tree conflict.
    pub fn is_conflicted(&self) -> bool {
        self.item == "conflicted" || self.props == "conflicted" || self.tree_conflicted
    }
}

/// Status entries by root-relative path, in the order svn printed them.
#[derive(Debug, Default)]
pub struct StatusEntries {
    entries: Vec<(String, StatusEntry)>,
    index: HashMap<String, usize>,
}

impl StatusEntries {
    pub fn get(&self, path: &str) -> Option<&StatusEntry> {
        self.index.get(path).map(|index| &self.entries[*index].1)
    }

    pub fn iter(&self) -> impl Iterator<Item = (&str, &StatusEntry)> {
        self.entries
            .iter()
            .map(|(path, entry)| (path.as_str(), entry))
    }

    fn insert(&mut self, path: String, entry: StatusEntry) {
        match self.index.get(&path) {
            Some(index) => self.entries[*index].1 = entry,
            None => {
                self.index.insert(path.clone(), self.entries.len());
                self.entries.push((path, entry));
            }
        }
    }
}

/// Every entry of `svn status --xml`. svn lists a path that belongs to a
/// changelist under that changelist, after the target, so both are read.
pub fn parse_status(source: &str, windows: bool) -> Result<StatusEntries, String> {
    let document = xml::parse(source)?;
    let mut entries = StatusEntries::default();
    for group in document.all("target").chain(document.all("changelist")) {
        for entry in group.all("entry") {
            let path = relative_path(entry.attribute("path").unwrap_or(""), windows);
            // The root itself has no contract path; its property changes are
            // not reported.
            let (Some(path), Some(status)) = (path, entry.child("wc-status")) else {
                continue;
            };
            let attribute = |name: &str| status.attribute(name);
            entries.insert(
                path,
                StatusEntry {
                    item: attribute("item").unwrap_or("none").to_owned(),
                    props: attribute("props").unwrap_or("none").to_owned(),
                    moved_from: attribute("moved-from").and_then(|p| relative_path(p, windows)),
                    moved_to: attribute("moved-to").and_then(|p| relative_path(p, windows)),
                    copied: attribute("copied") == Some("true"),
                    switched: attribute("switched") == Some("true"),
                    tree_conflicted: attribute("tree-conflicted") == Some("true"),
                    locked: status.child("lock").is_some(),
                },
            );
        }
    }
    Ok(entries)
}

fn change(path: &str, status: &str, old_path: Option<&str>, flags: Vec<&str>) -> Value {
    json!({ "path": path, "oldPath": old_path, "status": status, "flags": flags })
}

/// The contract change of one status entry, or `None` for an entry that is
/// not a change: unmodified, an externals definition (its working copy is a
/// root of its own), or incomplete after an interrupted update.
pub fn change_of(path: &str, entry: &StatusEntry) -> Option<Value> {
    let mut flags = Vec::new();
    if entry.props == "modified" {
        flags.push("propertiesModified");
    }
    if entry.locked {
        flags.push("locked");
    }
    if entry.tree_conflicted {
        flags.push("treeConflict");
    }
    let with =
        |status: &str, old_path: Option<&str>| Some(change(path, status, old_path, flags.clone()));
    if entry.is_conflicted() {
        return with("conflicted", None);
    }
    match entry.item.as_str() {
        "modified" | "merged" => with("modified", None),
        "added" => match &entry.moved_from {
            Some(from) => with("renamed", Some(from)),
            None => with(if entry.copied { "copied" } else { "added" }, None),
        },
        // The source of a move is reported by its destination, as a rename.
        "deleted" if entry.moved_to.is_some() => None,
        "deleted" => with("deleted", None),
        "replaced" => with("replaced", None),
        "missing" => with("missing", None),
        "obstructed" => with("typeChanged", None),
        "unversioned" => with("unversioned", None),
        "ignored" => with("ignored", None),
        "normal" | "none" if entry.switched => with("switched", None),
        "normal" | "none" if entry.props == "modified" => with("modified", None),
        _ => None,
    }
}

/// The changes of a status snapshot, in svn's order; Core sorts them.
pub fn status_changes(entries: &StatusEntries) -> Vec<Value> {
    entries
        .iter()
        .filter_map(|(path, entry)| change_of(path, entry))
        .collect()
}

/// Paths a status snapshot reports as conflicted, for an update reply.
pub fn conflicted_paths(entries: &StatusEntries) -> Vec<String> {
    entries
        .iter()
        .filter(|(_, entry)| entry.is_conflicted())
        .map(|(path, _)| path.to_owned())
        .collect()
}

/// A repository path (`/trunk/src/a.txt`) relative to the root's repository path.
fn under_root<'a>(repository_path: &'a str, root_path: Option<&str>) -> Option<&'a str> {
    match root_path? {
        "/" => (repository_path.len() > 1).then(|| &repository_path[1..]),
        root => repository_path
            .strip_prefix(root)
            .and_then(|rest| rest.strip_prefix('/')),
    }
}

/// The changes of one revision inside the root. A path copied from a path
/// the same revision deleted is a rename; paths outside the root are left
/// out, since the contract only has root-relative paths.
fn log_changes(paths: &[&Element], root_path: Option<&str>) -> Vec<Value> {
    let items: Vec<(&str, &str, Option<&str>)> = paths
        .iter()
        .map(|element| {
            (
                element.text.as_str(),
                element.attribute("action").unwrap_or(""),
                element.attribute("copyfrom-path"),
            )
        })
        .collect();
    let deleted: BTreeSet<&str> = items
        .iter()
        .filter(|(_, action, _)| *action == "D")
        .map(|(path, _, _)| *path)
        .collect();
    let renamed_from: BTreeSet<&str> = items
        .iter()
        .filter_map(|(_, action, from)| match from {
            Some(from) if *action == "A" && deleted.contains(from) => Some(*from),
            _ => None,
        })
        .collect();
    let mut changes = Vec::new();
    for (repository_path, action, from) in &items {
        let Some(path) = under_root(repository_path, root_path) else {
            continue;
        };
        if *action == "D" && renamed_from.contains(repository_path) {
            continue;
        }
        let mut status = match *action {
            "A" => "added",
            "D" => "deleted",
            "R" => "replaced",
            _ => "modified",
        };
        if let (Some(from), "A") = (from, *action) {
            status = if renamed_from.contains(from) {
                "renamed"
            } else {
                "copied"
            };
        }
        let old_path = match (status, from) {
            ("renamed" | "copied", Some(from)) => under_root(from, root_path),
            _ => None,
        };
        changes.push(change(path, status, old_path, Vec::new()));
    }
    changes
}

/// One history entry, before it is sent.
#[derive(Debug, Clone, PartialEq)]
pub struct LogEntry {
    pub revision: Option<String>,
    pub author: Option<String>,
    pub date: Option<String>,
    pub message: String,
    pub changes: Vec<Value>,
}

impl LogEntry {
    pub fn to_json(&self, changes_truncated: bool) -> Value {
        json!({
            "revision": revision_of(self.revision.as_deref()),
            "author": self.author,
            "date": self.date,
            "message": self.message,
            "changes": self.changes,
            "changesTruncated": changes_truncated,
        })
    }
}

/// `svn log --xml [--verbose]` as history entries, newest first. Without
/// `--verbose` an entry lists no changes. `root_path` is the repository path
/// of the root, from `svn info`.
pub fn parse_log(source: &str, root_path: Option<&str>) -> Result<Vec<LogEntry>, String> {
    let document = xml::parse(source)?;
    Ok(document
        .all("logentry")
        .map(|entry| {
            let paths: Vec<&Element> = entry
                .child("paths")
                .map(|paths| paths.all("path").collect())
                .unwrap_or_default();
            LogEntry {
                revision: entry.attribute("revision").map(str::to_owned),
                author: entry.text_of("author").map(str::to_owned),
                date: entry.text_of("date").map(str::to_owned),
                // The repository keeps log messages with LF; on Windows svn
                // prints them with CRLF.
                message: entry.text_of("msg").unwrap_or("").replace("\r\n", "\n"),
                changes: log_changes(&paths, root_path),
            }
        })
        .collect())
}

/// One blamed revision.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlamedRevision {
    pub author: Option<String>,
    pub date: Option<String>,
    pub message: Option<String>,
}

/// `svn blame --xml` of one file.
#[derive(Debug, Default)]
pub struct Blame {
    /// Per line the revision it comes from, `None` for a line changed locally.
    pub lines: Vec<Option<String>>,
    /// Each revision once, in order of first appearance.
    pub revisions: Vec<(String, BlamedRevision)>,
}

impl Blame {
    /// The reply's `revisions`.
    pub fn revisions_json(&self) -> Vec<Value> {
        self.revisions
            .iter()
            .map(|(id, blamed)| {
                json!({
                    "revision": revision_of(Some(id)),
                    "author": blamed.author,
                    "date": blamed.date,
                    "message": blamed.message,
                })
            })
            .collect()
    }
}

pub fn parse_blame(source: &str) -> Result<Blame, String> {
    let document = xml::parse(source)?;
    let target = document
        .child("target")
        .ok_or_else(|| "svn blame printed no target.".to_owned())?;
    let mut blame = Blame::default();
    let mut seen = BTreeMap::new();
    for entry in target.all("entry") {
        let commit = entry.child("commit");
        let id = commit
            .and_then(|commit| commit.attribute("revision"))
            .filter(|id| is_revision_number(id));
        let (Some(commit), Some(id)) = (commit, id) else {
            blame.lines.push(None);
            continue;
        };
        if seen.insert(id.to_owned(), ()).is_none() {
            blame.revisions.push((
                id.to_owned(),
                BlamedRevision {
                    author: commit.text_of("author").map(str::to_owned),
                    date: commit.text_of("date").map(str::to_owned),
                    message: None,
                },
            ));
        }
        blame.lines.push(Some(id.to_owned()));
    }
    Ok(blame)
}

/// The revision `svn commit` reports, or `None` when nothing was committed.
pub fn committed_revision(stdout: &str) -> Option<String> {
    stdout.lines().find_map(|line| {
        let number = line
            .trim_end_matches('\r')
            .strip_prefix("Committed revision ")?
            .strip_suffix('.')?;
        (!number.is_empty() && number.bytes().all(|b| b.is_ascii_digit()))
            .then(|| number.to_owned())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn fixture(name: &str) -> String {
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../test/fixtures")
            .join(name);
        // A Windows checkout may have CRLF line ends; svn's output is read as printed.
        std::fs::read_to_string(&path)
            .unwrap_or_else(|error| panic!("{}: {error}", path.display()))
            .replace("\r\n", "\n")
    }

    fn revision(id: &str) -> Value {
        revision_of(Some(id))
    }

    fn ch(path: &str, status: &str) -> Value {
        change(path, status, None, Vec::new())
    }

    #[test]
    fn a_target_ends_with_at() {
        assert_eq!(target("a@b.txt"), "a@b.txt@");
        assert_eq!(target("src/main.c"), "src/main.c@");
    }

    #[test]
    fn failures_map_to_contract_codes_from_the_outermost_svn_code() {
        for (name, code) in [
            ("update-locked.txt", Some(vcs_codes::WORKING_COPY_LOCKED)),
            ("commit-out-of-date.txt", Some(vcs_codes::OUT_OF_DATE)),
            ("move-unversioned.txt", None),
            ("cat-unversioned.txt", None),
        ] {
            assert_eq!(
                classify_failure(&fixture(&format!("errors/{name}"))).0,
                code,
                "{name}"
            );
        }
        for (stderr, code) in [
            ("svn: E155036: The working copy at '/w' is too old (format 10) to work with client version '1.15.0'", Some(vcs_codes::WORKING_COPY_UNSUPPORTED)),
            ("svn: E170001: Authorization failed", Some(vcs_codes::AUTHENTICATION_FAILED)),
            ("svn: E230001: Server SSL certificate verification failed: issuer is not trusted", Some(vcs_codes::AUTHENTICATION_FAILED)),
            ("svn: E215004: No more credentials or we tried too many times.\nsvn: E170001: Authentication failed", Some(vcs_codes::AUTHENTICATION_FAILED)),
            ("svn: E155015: Aborting commit: '/w/a.txt' remains in conflict", Some(vcs_codes::CONFLICT)),
            ("svn: E170013: Unable to connect to a repository", None),
            ("svn: E155004: Working copy locked\r\n", Some(vcs_codes::WORKING_COPY_LOCKED)),
        ] {
            assert_eq!(classify_failure(stderr).0, code, "{stderr}");
        }
        assert_eq!(
            svn_codes(&fixture("errors/cat-unversioned.txt")),
            ["W200005", "E200009", "E200009"]
        );
        assert!(classify_failure("").1.contains("without an error message"));
        let long = format!("svn: E170013: {}", "é".repeat(3000));
        let message = classify_failure(&long).1;
        assert!(message.len() <= 4000 && message.ends_with("..."));
    }

    #[test]
    fn a_path_without_a_base_or_history_is_told_apart_from_a_failure() {
        assert!(lacks_base(&fixture("errors/cat-added.txt")));
        assert!(lacks_base(&fixture("errors/cat-unversioned.txt")));
        assert!(lacks_base(&fixture("errors/move-unversioned.txt")));
        assert!(!lacks_base(&fixture("errors/update-locked.txt")));
        assert!(lacks_history(&fixture("errors/log-added.txt")));
        assert!(lacks_history(&fixture("errors/blame-added.txt")));
        assert!(!lacks_history(&fixture("errors/commit-out-of-date.txt")));
        assert!(only_already_versioned(&fixture("errors/add-versioned.txt")));
        assert!(!only_already_versioned(&fixture(
            "errors/cat-unversioned.txt"
        )));
        assert!(not_working_copy(&fixture("errors/status-outside.txt")));
        assert!(!not_working_copy(""));
    }

    #[test]
    fn status_decodes_the_location_once_and_keeps_the_original_url() {
        let url = "https://svn.simple.com/svn/%E4%B8%AD%E6%96%87%E7%9B%AE%E5%BD%95%2F%E4%B8%AD%E6%96%87-%E4%BA%8C%E7%BA%A7%E7%9B%AE%E5%BD%95";
        let info = parse_info(&format!("<info><entry><url>{url}</url></entry></info>")).unwrap();
        assert_eq!(
            info.display_location().as_deref(),
            Some("https://svn.simple.com/svn/中文目录/中文-二级目录")
        );
        assert_eq!(info.url.as_deref(), Some(url));

        let literal = parse_info("<info><entry><url>https://h/%252F</url></entry></info>").unwrap();
        assert_eq!(literal.display_location().as_deref(), Some("https://h/%2F"));
    }

    #[test]
    fn the_location_keeps_escapes_core_would_read_as_url_syntax() {
        let location = |url: &str| {
            parse_info(&format!("<info><entry><url>{url}</url></entry></info>"))
                .unwrap()
                .display_location()
                .unwrap()
        };
        assert_eq!(
            location("https://h/svn/C%23/a%3Fb/%E4%B8%AD"),
            "https://h/svn/C%23/a%3Fb/中"
        );
        assert_eq!(location("https://h/a%0Ab%C2%85"), "https://h/a%0Ab%C2%85");
        // A decoded `/` in the user info would hide it from Core.
        assert_eq!(
            location("https://corp%2Fme@h/%E4%B8%AD"),
            "https://corp%2Fme@h/中"
        );
        assert_eq!(location("svn://h"), "svn://h");
    }

    #[test]
    fn info_names_the_working_revision_url_and_repository_path() {
        assert_eq!(
            parse_info(&fixture("info.xml")).unwrap(),
            Info {
                revision: Some("12".into()),
                url: Some("file:///tmp/lab/repo/trunk".into()),
                repository_path: Some("/trunk".into()),
            }
        );
        // svn before 1.8 printed no relative URL; the repository path is derived.
        assert_eq!(
            parse_info(
                "<info><entry revision=\"3\"><url>https://h/r/branches/my%20fix</url>\
                 <repository><root>https://h/r</root></repository></entry></info>"
            )
            .unwrap()
            .repository_path
            .as_deref(),
            Some("/branches/my fix")
        );
        assert_eq!(
            parse_info("<info><entry revision=\"1\"><url>https://h/r</url><relative-url>^/</relative-url></entry></info>")
                .unwrap()
                .repository_path
                .as_deref(),
            Some("/")
        );
        assert_eq!(
            parse_info("<info><entry><relative-url>^/%E4%B8%AD%</relative-url></entry></info>")
                .unwrap()
                .repository_path
                .as_deref(),
            Some("/中%")
        );
        assert!(parse_info("<info></info>")
            .unwrap_err()
            .contains("no entry"));
    }

    fn recorded_changes() -> Vec<Value> {
        vec![
            ch("a@b.txt", "modified"),
            ch("added.txt", "added"),
            ch("copied.txt", "copied"),
            ch("copy-of-template.txt", "deleted"),
            change("docs/readme.txt", "conflicted", None, vec!["treeConflict"]),
            ch("lib", "switched"),
            ch("lost.txt", "missing"),
            change("moved.txt", "renamed", Some("after.txt"), vec![]),
            ch("replaced.txt", "replaced"),
            ch("src/main.c", "modified"),
            ch("src/util.c", "conflicted"),
            ch("src/util.c.mine", "unversioned"),
            ch("src/util.c.r10", "unversioned"),
            ch("src/util.c.r12", "unversioned"),
            ch("unversioned.txt", "unversioned"),
            change(
                "with space.txt",
                "modified",
                None,
                vec!["propertiesModified"],
            ),
            ch("ünïcödé.txt", "modified"),
        ]
    }

    #[test]
    fn status_maps_every_recorded_working_copy_state() {
        let entries = parse_status(&fixture("status.xml"), false).unwrap();
        assert_eq!(status_changes(&entries), recorded_changes());
        assert_eq!(
            entries.get("after.txt").unwrap().moved_to.as_deref(),
            Some("moved.txt")
        );
        assert!(entries.get("locked.txt").unwrap().locked);
        assert_eq!(entries.get("vendor-docs").unwrap().item, "external");
        assert_eq!(
            conflicted_paths(&entries),
            ["docs/readme.txt", "src/util.c"]
        );
    }

    fn sorted(mut changes: Vec<Value>) -> Vec<Value> {
        changes.sort_by(|a, b| a["path"].as_str().cmp(&b["path"].as_str()));
        changes
    }

    #[test]
    fn status_reads_paths_in_a_changelist() {
        let source = fixture("status-changelist.xml");
        assert!(source.contains("name=\"review\""));
        assert_eq!(
            sorted(status_changes(&parse_status(&source, false).unwrap())),
            sorted(recorded_changes())
        );
    }

    #[test]
    fn status_with_ignored_files_adds_them_as_ignored() {
        let changes =
            status_changes(&parse_status(&fixture("status-no-ignore.xml"), false).unwrap());
        let ignored: Vec<_> = changes
            .iter()
            .filter(|c| c["status"] == "ignored")
            .cloned()
            .collect();
        assert_eq!(ignored, [ch("build.log", "ignored")]);
        assert_eq!(changes.len(), recorded_changes().len() + 1);
    }

    #[test]
    fn status_leaves_out_the_root_and_converts_windows_separators() {
        let source = r#"<status><target path=".">
    <entry path="."><wc-status item="normal" props="modified"/></entry>
    <entry path="src\a.txt"><wc-status item="modified" props="modified" moved-from="old\a.txt"><lock><owner>a</owner></lock></wc-status></entry>
    <entry path="src\b.txt"><wc-status item="added" props="none" moved-from="old\b.txt"/></entry>
    <entry path="incomplete"><wc-status item="incomplete" props="none"/></entry>
    <entry path="obstructed"><wc-status item="obstructed" props="none"/></entry>
    <entry path="merged.txt"><wc-status item="merged" props="none"/></entry>
    <entry path="props.txt"><wc-status item="normal" props="conflicted"/></entry>
  </target></status>"#;
        assert_eq!(
            status_changes(&parse_status(source, true).unwrap()),
            [
                change(
                    "src/a.txt",
                    "modified",
                    None,
                    vec!["propertiesModified", "locked"]
                ),
                change("src/b.txt", "renamed", Some("old/b.txt"), vec![]),
                ch("obstructed", "typeChanged"),
                ch("merged.txt", "modified"),
                ch("props.txt", "conflicted"),
            ]
        );
        assert_eq!(
            relative_path("src\\a.txt", false).as_deref(),
            Some("src\\a.txt")
        );
        assert_eq!(relative_path(".", false), None);
        assert_eq!(relative_path("./x", false).as_deref(), Some("x"));
    }

    #[test]
    fn an_unknown_svn_item_is_not_a_change() {
        let entry = StatusEntry {
            item: "future".into(),
            props: "none".into(),
            ..StatusEntry::default()
        };
        assert_eq!(change_of("x", &entry), None);
    }

    #[test]
    fn root_history_maps_repository_paths_and_recognizes_a_move() {
        let entries = parse_log(&fixture("log-root.xml"), Some("/trunk")).unwrap();
        let ids: Vec<_> = entries
            .iter()
            .map(|e| e.revision.clone().unwrap())
            .collect();
        assert_eq!(ids, ["12", "11", "10", "8", "6", "5", "4", "3", "2", "1"]);
        let by_id = |id: &str| {
            entries
                .iter()
                .find(|e| e.revision.as_deref() == Some(id))
                .unwrap()
        };
        let four = by_id("4");
        assert_eq!(four.author.as_deref(), Some("alice"));
        assert_eq!(four.message, "Rename, copy, and set a property");
        assert_eq!(
            four.changes,
            [
                change("after.txt", "renamed", Some("before.txt"), vec![]),
                change(
                    "copy-of-template.txt",
                    "copied",
                    Some("template.txt"),
                    vec![]
                ),
                ch("keep.txt", "modified"),
            ]
        );
        assert!(four.date.as_deref().unwrap().contains('T'));
        let json = four.to_json(false);
        assert_eq!(json["revision"], revision("4"));
        assert_eq!(json["changesTruncated"], false);
        assert_eq!(by_id("6").changes, [ch("replaced.txt", "replaced")]);
        assert_eq!(by_id("5").changes, [ch("gone.txt", "deleted")]);
        assert_eq!(by_id("8").message, "");
        assert!(by_id("10").changes.is_empty());
        assert_eq!(
            by_id("2").message,
            "Add sources\n\nSecond paragraph with <markup> & \"quotes\"."
        );
        assert!(by_id("2")
            .changes
            .iter()
            .any(|c| c["path"] == "a@b.txt" && c["status"] == "added"));
    }

    #[test]
    fn file_history_follows_the_file_through_its_rename() {
        let entries = parse_log(&fixture("log-file.xml"), Some("/trunk")).unwrap();
        let ids: Vec<_> = entries
            .iter()
            .map(|e| e.revision.clone().unwrap())
            .collect();
        assert_eq!(ids, ["4", "2"]);
    }

    #[test]
    fn history_leaves_out_paths_outside_the_root() {
        let source = r#"<log><logentry revision="9"><author>a</author>
    <paths>
      <path action="A" copyfrom-path="/branches/x/a.txt" copyfrom-rev="8">/trunk/a.txt</path>
      <path action="M">/branches/x/b.txt</path>
      <path action="M">/trunk-other/c.txt</path>
      <path action="A" copyfrom-path="/trunk/old" copyfrom-rev="8">/trunk/new</path>
      <path action="D">/trunk/old</path>
    </paths></logentry>
    <logentry revision="8"/></log>"#;
        let entries = parse_log(source, Some("/trunk")).unwrap();
        assert_eq!(
            entries[0].changes,
            [
                ch("a.txt", "copied"),
                change("new", "renamed", Some("old"), vec![])
            ]
        );
        assert_eq!(
            entries[1].to_json(false),
            json!({ "revision": revision("8"), "author": null, "date": null, "message": "", "changes": [], "changesTruncated": false })
        );
        let paths: Vec<_> = parse_log(source, Some("/")).unwrap()[0]
            .changes
            .iter()
            .map(|c| c["path"].as_str().unwrap().to_owned())
            .collect();
        assert_eq!(
            paths,
            [
                "trunk/a.txt",
                "branches/x/b.txt",
                "trunk-other/c.txt",
                "trunk/new"
            ]
        );
        assert!(parse_log(source, None).unwrap()[0].changes.is_empty());
    }

    #[test]
    fn windows_line_endings_in_messages_become_lf() {
        let source =
            "<log><logentry revision=\"4\"><msg>Second\r\n\r\nWith a body.</msg></logentry></log>";
        assert_eq!(
            parse_log(source, None).unwrap()[0].message,
            "Second\n\nWith a body."
        );
    }

    #[test]
    fn blame_names_a_revision_per_line_and_each_revision_once() {
        let blame = parse_blame(&fixture("blame-local.xml")).unwrap();
        let lines: Vec<_> = blame.lines.iter().map(|l| l.as_deref()).collect();
        assert_eq!(lines, [Some("2"), Some("3"), Some("2"), Some("3"), None]);
        let ids: Vec<_> = blame.revisions.iter().map(|(id, _)| id.as_str()).collect();
        assert_eq!(ids, ["2", "3"]);
        assert_eq!(blame.revisions[1].1.author.as_deref(), Some("bob"));
        assert_eq!(blame.revisions_json()[1]["message"], Value::Null);
        assert_eq!(blame.revisions_json()[1]["revision"], revision("3"));
        let lines = parse_blame(&fixture("blame.xml")).unwrap().lines;
        assert_eq!(lines, [Some("2".to_owned()), Some("8".to_owned())]);
        assert!(parse_blame("<blame/>").unwrap_err().contains("no target"));
    }

    #[test]
    fn commit_output_names_the_new_revision() {
        assert_eq!(
            committed_revision(&fixture("commit.txt")).as_deref(),
            Some("14")
        );
        assert_eq!(
            committed_revision("Sending a\r\nCommitted revision 7.\r\n").as_deref(),
            Some("7")
        );
        assert_eq!(committed_revision(""), None);
    }

    #[test]
    fn revision_numbers_are_plain_non_negative_integers() {
        for value in ["0", "1", "1234567"] {
            assert!(is_revision_number(value), "{value}");
        }
        for value in ["", "01", "-1", "HEAD", "1:2", "1.5", "12345678901234567"] {
            assert!(!is_revision_number(value), "{value}");
        }
    }
}

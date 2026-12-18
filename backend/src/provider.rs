//! The Subversion provider answers Lithe's VCS provider contract (see the
//! README) by running the user's `svn` client in the working copy root and
//! reading its `--xml` output. Parsing lives in `svn_output`; this file
//! decides which commands an operation runs.
//!
//! Every command runs with `--non-interactive`, so svn answers from its own
//! credential cache or fails; the provider never sees a password. Commands
//! that change the working copy or the repository are reported to the
//! host's console; reads are not.

use std::collections::BTreeSet;
use std::ffi::{OsStr, OsString};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use lithe_plugin_sdk::{
    vcs_codes, FunctionError, PluginError, ProcessOutput, RunError, RunOptions, VcsContext,
    VcsOperation, VcsProvider,
};
use serde_json::{json, Value};

use crate::svn_output::{self as out, StatusEntries};

/// Largest base content the contract carries.
const BASE_CONTENT_LIMIT: usize = 32 * 1024 * 1024;
/// Captured `--xml` output; status of a large tree and long blames fit.
const XML_OUTPUT_LIMIT: usize = 256 * 1024 * 1024;
/// Output of commands whose output is not parsed whole.
const DEFAULT_OUTPUT_LIMIT: usize = 16 * 1024 * 1024;
/// Changes one history entry may list.
const MAX_ENTRY_CHANGES: usize = 10_000;
/// Windows command lines end at 32767 UTF-16 units; paths passed inline stay
/// well below, leaving room for the executable, the root, and other options.
#[cfg(windows)]
const INLINE_TARGETS_LIMIT: usize = 24_000;

const TOOL_MISSING: &str =
    "Subversion (svn) was not found or could not run. Install Subversion 1.8 or newer.";

type Reply = Result<Value, FunctionError>;

/// The provider with every operation it implements.
pub fn provider() -> VcsProvider {
    VcsProvider::new("svn")
        .on(VcsOperation::Status, |p, c| Call::new(&p, c)?.status())
        .on(VcsOperation::BaseContent, |p, c| {
            Call::new(&p, c)?.base_content()
        })
        .on(VcsOperation::History, |p, c| {
            Call::new(&p, c)?.log_page(None)
        })
        .on(VcsOperation::FileHistory, |p, c| {
            let call = Call::new(&p, c)?;
            let path = call.string("path")?;
            call.log_page(Some(&path))
        })
        .on(VcsOperation::Annotate, |p, c| Call::new(&p, c)?.annotate())
        .on(VcsOperation::Checkin, |p, c| Call::new(&p, c)?.checkin())
        .on(VcsOperation::Rollback, |p, c| Call::new(&p, c)?.rollback())
        .on(VcsOperation::Update, |p, c| Call::new(&p, c)?.update())
        .on(VcsOperation::FileOperation, |p, c| {
            Call::new(&p, c)?.file_operation()
        })
        .on(VcsOperation::Resolve, |p, c| Call::new(&p, c)?.resolve())
        .on(VcsOperation::Cleanup, |p, c| Call::new(&p, c)?.cleanup())
}

fn invalid(message: impl Into<String>) -> FunctionError {
    FunctionError::internal(message.into())
}

fn plugin(code: &str, message: impl Into<String>) -> FunctionError {
    PluginError::new(code, message).into()
}

fn tool_missing() -> FunctionError {
    plugin(vcs_codes::TOOL_UNAVAILABLE, TOOL_MISSING)
}

/// How svn is told to run one command: options, then the arguments.
#[derive(Clone, Copy)]
struct Run {
    report: bool,
    max_output_bytes: usize,
}

const XML: Run = Run {
    report: false,
    max_output_bytes: XML_OUTPUT_LIMIT,
};
const CHANGE: Run = Run {
    report: true,
    max_output_bytes: DEFAULT_OUTPUT_LIMIT,
};

fn args<I, S>(items: I) -> Vec<OsString>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    items
        .into_iter()
        .map(|item| item.as_ref().to_os_string())
        .collect()
}

/// One request: its parameters, the root, and the `svn` Core resolved.
struct Call<'a> {
    params: &'a Value,
    context: &'a VcsContext,
    root: PathBuf,
    tool: Option<String>,
}

impl<'a> Call<'a> {
    fn new(params: &'a Value, context: &'a VcsContext) -> Result<Self, FunctionError> {
        let root = params["root"]["path"]
            .as_str()
            .ok_or_else(|| invalid("The request names no root."))?;
        let tool = params["tool"]["executable"].as_str().map(str::to_owned);
        Ok(Self {
            params,
            context,
            root: PathBuf::from(plain_path(root)),
            tool,
        })
    }

    fn string(&self, name: &str) -> Result<String, FunctionError> {
        self.params[name]
            .as_str()
            .map(str::to_owned)
            .ok_or_else(|| invalid(format!("The request has no string \"{name}\".")))
    }

    fn paths(&self) -> Result<Vec<String>, FunctionError> {
        self.params["paths"]
            .as_array()
            .and_then(|paths| {
                paths
                    .iter()
                    .map(|path| path.as_str().map(str::to_owned))
                    .collect::<Option<Vec<_>>>()
            })
            .ok_or_else(|| invalid("The request has no list of paths."))
    }

    fn path_of(&self, relative: &str) -> PathBuf {
        self.root.join(relative)
    }

    /// Runs `svn` in the root. A missing or unrunnable client is the
    /// contract's `toolUnavailable`; any exit status returns for the caller
    /// to judge.
    fn svn(&self, arguments: Vec<OsString>, run: Run) -> Result<ProcessOutput, FunctionError> {
        let tool = self.tool.as_deref().ok_or_else(tool_missing)?;
        let mut all = vec![OsString::from("--non-interactive")];
        all.extend(arguments);
        let options = RunOptions::new()
            .cwd(&self.root)
            .env_remove("LC_ALL")
            .env_remove("LANGUAGE")
            .env("LC_MESSAGES", "C")
            .env(
                "LC_CTYPE",
                if cfg!(target_os = "macos") {
                    "UTF-8"
                } else {
                    "C.UTF-8"
                },
            )
            .max_output_bytes(run.max_output_bytes)
            .report(run.report);
        match self.context.run(tool, &all, options) {
            Ok(output) => Ok(output),
            Err(RunError::Start(_)) => Err(tool_missing()),
            Err(error) => Err(error.into()),
        }
    }

    /// The error of a failed command. svn names local paths absolutely;
    /// inside the root they are shown relative to it, as the host shows them.
    fn failure(&self, stderr: &[u8]) -> FunctionError {
        let mut text = String::from_utf8_lossy(stderr).into_owned();
        for root in root_spellings(&self.root) {
            for separator in ["/", "\\"] {
                text = text.replace(&format!("{root}{separator}"), "");
            }
        }
        let (code, message) = out::classify_failure(&text);
        plugin(code.unwrap_or("svn.command.failed"), message)
    }

    /// The result of a command that must succeed.
    fn succeeded(&self, output: ProcessOutput) -> Result<ProcessOutput, FunctionError> {
        if !output.success() || out::not_working_copy(&output.stderr_text()) {
            return Err(self.failure(&output.stderr));
        }
        Ok(output)
    }

    /// The output of a command that must succeed and whose output is parsed whole.
    fn complete(&self, output: ProcessOutput) -> Result<String, FunctionError> {
        let output = self.succeeded(output)?;
        if output.truncated {
            return Err(plugin(
                "svn.output.tooLarge",
                "svn printed more output than Lithe reads.",
            ));
        }
        Ok(output.stdout_text())
    }

    fn root_info(&self) -> Result<out::Info, FunctionError> {
        let run = Run {
            report: false,
            max_output_bytes: 1 << 20,
        };
        let output = self.svn(args(["info", "--xml"]), run)?;
        out::parse_info(&self.complete(output)?).map_err(invalid)
    }

    /// Every status entry of the root, externals left to their own roots.
    fn status_entries(&self, include_ignored: bool) -> Result<StatusEntries, FunctionError> {
        let mut arguments = args(["status", "--xml", "--ignore-externals"]);
        if include_ignored {
            arguments.push("--no-ignore".into());
        }
        let source = self.complete(self.svn(arguments, XML)?)?;
        out::parse_status(&source, cfg!(windows)).map_err(invalid)
    }

    fn status(&self) -> Reply {
        self.context.suppress_success_diagnostics();
        let info = self.root_info()?;
        let entries = self.status_entries(self.params["includeIgnored"] == true)?;
        Ok(json!({
            "head": {
                "revision": out::revision_of(info.revision.as_deref()),
                "branch": null,
                "location": info.display_location(),
            },
            "changes": out::status_changes(&entries),
            "truncated": false,
        }))
    }

    fn base_content(&self) -> Reply {
        self.context.suppress_success_diagnostics();
        let path = self.string("path")?;
        let run = Run {
            report: false,
            max_output_bytes: BASE_CONTENT_LIMIT + 1,
        };
        let output = self.svn(args(["cat", "-r", "BASE", "--", &out::target(&path)]), run)?;
        if !output.success() {
            if out::lacks_base(&output.stderr_text()) {
                return Ok(json!({ "content": null, "binary": false }));
            }
            return Err(self.failure(&output.stderr));
        }
        if output.stdout.contains(&0) {
            return Ok(json!({ "content": null, "binary": true }));
        }
        if output.truncated {
            return Err(plugin(
                "svn.baseContent.tooLarge",
                "The base version is larger than 32 MiB and is not shown.",
            ));
        }
        Ok(json!({ "content": output.stdout_text(), "binary": false }))
    }

    /// One page of `svn log`, newest first. The root's history starts at
    /// HEAD so a revision just committed is listed even though the root
    /// directory itself stays at its older revision until an update; a
    /// file's history starts at its own base, where its name is known to exist.
    fn log_page(&self, path: Option<&str>) -> Reply {
        let limit = self.params["limit"].as_u64().unwrap_or(100) as usize;
        let cursor = match &self.params["cursor"] {
            Value::Null => None,
            Value::String(cursor) if out::is_revision_number(cursor) => Some(cursor.as_str()),
            _ => {
                return Err(plugin(
                    "svn.history.invalidCursor",
                    "The history position is not a revision number.",
                ))
            }
        };
        let info = self.root_info()?;
        let start = cursor.unwrap_or(if path.is_none() { "HEAD" } else { "BASE" });
        let command = |verbose: bool| {
            let mut arguments = args(["log", "--xml"]);
            if verbose {
                arguments.push("--verbose".into());
            }
            arguments.extend(args([
                "--limit".to_owned(),
                (limit + 1).to_string(),
                "-r".to_owned(),
                format!("{start}:1"),
            ]));
            if let Some(path) = path {
                arguments.extend(args(["--".to_owned(), out::target(path)]));
            }
            arguments
        };
        let mut output = self.svn(command(true), XML)?;
        if !output.success() && path.is_some() && out::lacks_history(&output.stderr_text()) {
            return Ok(json!({ "entries": [], "nextCursor": null }));
        }
        // A page of revisions that touched huge trees is listed without changes.
        let mut verbose = true;
        if output.success() && output.truncated {
            verbose = false;
            output = self.svn(command(false), XML)?;
        }
        let source = self.complete(output)?;
        let mut entries =
            out::parse_log(&source, info.repository_path.as_deref()).map_err(invalid)?;
        let next = entries.get(limit).and_then(|entry| entry.revision.clone());
        entries.truncate(limit);
        let entries: Vec<Value> = entries
            .into_iter()
            .map(|mut entry| {
                let truncated = !verbose || entry.changes.len() > MAX_ENTRY_CHANGES;
                entry.changes.truncate(MAX_ENTRY_CHANGES);
                entry.to_json(truncated)
            })
            .collect();
        Ok(json!({ "entries": entries, "nextCursor": next }))
    }

    fn annotate(&self) -> Reply {
        let path = self.string("path")?;
        let output = self.svn(args(["blame", "--xml", "--", &out::target(&path)]), XML)?;
        if !output.success() && out::lacks_history(&output.stderr_text()) {
            // Added and not committed yet: every line is local.
            let text = std::fs::read(self.path_of(&path))?;
            let lines = vec![Value::Null; line_count(&text)];
            return Ok(json!({ "revisions": [], "lines": lines }));
        }
        let mut blame = out::parse_blame(&self.complete(output)?).map_err(invalid)?;
        self.add_messages(&path, &mut blame)?;
        Ok(json!({ "revisions": blame.revisions_json(), "lines": blame.lines }))
    }

    /// Fills in the messages of blamed revisions from one `svn log` over
    /// their range. Messages are a convenience: when the log fails, for
    /// example offline, the annotation is shown without them.
    fn add_messages(&self, path: &str, blame: &mut out::Blame) -> Result<(), FunctionError> {
        let ids: Vec<u64> = blame
            .revisions
            .iter()
            .filter_map(|(id, _)| id.parse().ok())
            .collect();
        let (Some(max), Some(min)) = (ids.iter().max(), ids.iter().min()) else {
            return Ok(());
        };
        let range = format!("{max}:{min}");
        let output = self.svn(
            args(["log", "--xml", "-r", &range, "--", &out::target(path)]),
            XML,
        )?;
        let degraded = |code: &str| {
            self.context
                .diagnostics()
                .degraded("lithe/vcs/annotate", code, None)
        };
        if !output.success() || output.truncated {
            // The annotation is usable without messages; svn output is not recorded.
            degraded(if output.truncated {
                "svn.annotation.historyTruncated"
            } else {
                "svn.annotation.historyUnavailable"
            })?;
            return Ok(());
        }
        match out::parse_log(&output.stdout_text(), None) {
            Ok(entries) => {
                for entry in entries {
                    let found = blame
                        .revisions
                        .iter_mut()
                        .find(|(id, _)| Some(id) == entry.revision.as_ref());
                    if let Some((_, blamed)) = found {
                        blamed.message = Some(entry.message);
                    }
                }
            }
            Err(_) => degraded("svn.annotation.historyInvalid")?,
        }
        Ok(())
    }

    /// Check-in commits exactly the selected changes (`--depth empty`),
    /// with what svn needs alongside them: both halves of a move, added
    /// parent directories, and a new directory's contents when the selection
    /// added it. Selected unversioned paths are added and missing ones
    /// deleted first, as IDEA does.
    fn checkin(&self) -> Reply {
        let paths = self.paths()?;
        let message = self.string("message")?;
        let mut entries = self.status_entries(false)?;
        let mut selected: BTreeSet<String> = paths.iter().cloned().collect();
        let with_item = |entries: &StatusEntries, item: &str| -> Vec<String> {
            paths
                .iter()
                .filter(|path| entries.get(path).is_some_and(|entry| entry.item == item))
                .cloned()
                .collect()
        };
        let unversioned = with_item(&entries, "unversioned");
        let missing = with_item(&entries, "missing");
        if !unversioned.is_empty() {
            self.add_paths(&unversioned)?;
        }
        if !missing.is_empty() {
            self.delete_paths(&missing)?;
        }
        if !unversioned.is_empty() || !missing.is_empty() {
            entries = self.status_entries(false)?;
            for (path, entry) in entries.iter() {
                if entry.item == "added" && inside_any(path, &unversioned) {
                    selected.insert(path.to_owned());
                }
            }
        }
        for path in selected.clone() {
            if let Some(entry) = entries.get(&path) {
                selected.extend(entry.moved_from.clone());
                selected.extend(entry.moved_to.clone());
            }
        }
        for path in selected.clone() {
            for parent in ancestors(&path) {
                let item = entries.get(parent).map(|entry| entry.item.as_str());
                if matches!(item, Some("added" | "replaced")) {
                    selected.insert(parent.to_owned());
                }
            }
        }
        let scratch = Scratch::new()?;
        let message_file = scratch.path("message");
        std::fs::write(&message_file, message)?;
        let mut arguments = args(["commit", "--depth", "empty", "--encoding", "UTF-8"]);
        arguments.push("--file".into());
        arguments.push(message_file.into_os_string());
        let selected: Vec<String> = selected.into_iter().collect();
        arguments.extend(scratch.targets(&selected)?);
        // Not `--quiet`: it also hides the committed revision, printed last.
        let run = Run {
            report: true,
            max_output_bytes: 64 * 1024 * 1024,
        };
        let output = self.succeeded(self.svn(arguments, run)?)?;
        let revision = out::committed_revision(&output.stdout_text());
        Ok(json!({ "revision": out::revision_of(revision.as_deref()) }))
    }

    /// Rollback discards local changes of the selected paths. A scheduled
    /// add, delete, or replace is reverted with everything below it, which
    /// svn requires; a modified directory reverts only its own properties.
    /// Undoing a moved file deletes the copy and restores the source; a
    /// moved directory is left on disk unversioned, since svn would delete
    /// unversioned files the user put into it.
    fn rollback(&self) -> Reply {
        let entries = self.status_entries(false)?;
        let mut moved_files = BTreeSet::new();
        let mut deep = BTreeSet::new();
        let mut shallow = BTreeSet::new();
        for path in self.paths()? {
            let Some(entry) = entries.get(&path) else {
                continue;
            };
            if entry.item == "unversioned" || entry.item == "ignored" {
                continue;
            }
            let partner = entry.moved_from.as_ref().or(entry.moved_to.as_ref());
            if let Some(partner) = partner {
                let copy = if entry.moved_from.is_some() {
                    &path
                } else {
                    partner
                };
                let group = if self.path_of(copy).is_dir() {
                    &mut deep
                } else {
                    &mut moved_files
                };
                group.insert(partner.clone());
                group.insert(path);
            } else if matches!(
                entry.item.as_str(),
                "added" | "deleted" | "replaced" | "missing"
            ) {
                deep.insert(path);
            } else {
                shallow.insert(path);
            }
        }
        self.revert(moved_files, &["--depth", "infinity", "--remove-added"])?;
        self.revert(deep, &["--depth", "infinity"])?;
        self.revert(shallow, &["--depth", "empty"])?;
        Ok(Value::Null)
    }

    fn revert(&self, paths: BTreeSet<String>, extra: &[&str]) -> Result<(), FunctionError> {
        if paths.is_empty() {
            return Ok(());
        }
        let paths: Vec<String> = paths.into_iter().collect();
        let scratch = Scratch::new()?;
        let mut arguments = args(["revert"]);
        arguments.extend(args(extra));
        arguments.extend(scratch.targets(&paths)?);
        self.succeeded(self.svn(arguments, CHANGE)?)?;
        Ok(())
    }

    fn update(&self) -> Reply {
        // Quiet: a large update prints a line per file; status reports the outcome.
        let mut arguments = args(["update", "--quiet", "--accept", "postpone"]);
        match &self.params["revision"] {
            Value::Null => {}
            Value::String(revision) if out::is_revision_number(revision) => {
                arguments.extend(args(["-r", revision]));
            }
            _ => {
                return Err(plugin(
                    "svn.update.invalidRevision",
                    "The revision to update to is not a revision number.",
                ))
            }
        }
        self.succeeded(self.svn(arguments, CHANGE)?)?;
        let info = self.root_info()?;
        let entries = self.status_entries(false)?;
        Ok(json!({
            "revision": out::revision_of(info.revision.as_deref()),
            "conflicts": out::conflicted_paths(&entries),
        }))
    }

    fn add_paths(&self, paths: &[String]) -> Result<(), FunctionError> {
        let scratch = Scratch::new()?;
        let mut arguments = args(["add", "--parents"]);
        arguments.extend(scratch.targets(paths)?);
        let output = self.svn(arguments, CHANGE)?;
        // svn adds the other targets and then fails over one already versioned.
        if !output.success() && out::only_already_versioned(&output.stderr_text()) {
            return Ok(());
        }
        self.succeeded(output)?;
        Ok(())
    }

    fn delete_paths(&self, paths: &[String]) -> Result<(), FunctionError> {
        let scratch = Scratch::new()?;
        let mut arguments = args(["delete", "--force"]);
        arguments.extend(scratch.targets(paths)?);
        self.succeeded(self.svn(arguments, CHANGE)?)?;
        Ok(())
    }

    /// Adds, deletes, or moves paths through svn so it keeps tracking them.
    /// An unversioned source is moved on disk, since svn has nothing to record.
    fn file_operation(&self) -> Reply {
        match self.params["kind"].as_str() {
            Some("add") => self.add_paths(&self.paths()?)?,
            Some("delete") => self.delete_paths(&self.paths()?)?,
            _ => {
                let from = self.string("from")?;
                let to = self.string("to")?;
                // The destination is a plain path: svn reads a trailing `@` on it literally.
                let arguments = args(["move", "--parents", "--", &out::target(&from), &to]);
                let output = self.svn(arguments, CHANGE)?;
                let source = self.path_of(&from);
                if !output.success() && out::lacks_base(&output.stderr_text()) && exists(&source) {
                    move_on_disk(&source, &self.path_of(&to), &to)?;
                } else {
                    self.succeeded(output)?;
                }
            }
        }
        Ok(Value::Null)
    }

    fn resolve(&self) -> Reply {
        let scratch = Scratch::new()?;
        let mut arguments = args(["resolve", "--accept", "working", "--depth", "empty"]);
        arguments.extend(scratch.targets(&self.paths()?)?);
        self.succeeded(self.svn(arguments, CHANGE)?)?;
        Ok(Value::Null)
    }

    fn cleanup(&self) -> Reply {
        self.succeeded(self.svn(args(["cleanup"]), CHANGE)?)?;
        Ok(Value::Null)
    }
}

/// `path` without the Windows verbatim prefix (`\\?\C:\…`, `\\?\UNC\server\…`)
/// that Core's canonical paths carry on Windows. svn never prints it, so the
/// provider runs svn and compares its output with the ordinary spelling.
fn plain_path(path: &str) -> String {
    if let Some(unc) = path.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{unc}")
    } else {
        path.strip_prefix(r"\\?\").unwrap_or(path).to_owned()
    }
}

/// The root as given and as svn resolves it (`/tmp` is `/private/tmp` on
/// macOS; Windows canonical paths carry a `\\?\` prefix svn does not print).
fn root_spellings(root: &Path) -> Vec<String> {
    let given = root.to_string_lossy().into_owned();
    let mut spellings = vec![given.clone()];
    if let Ok(real) = std::fs::canonicalize(root) {
        let real = real.to_string_lossy().into_owned();
        let real = plain_path(&real);
        if real != given {
            spellings.push(real);
        }
    }
    spellings
}

/// Number of lines in `text`, as an editor counts them.
fn line_count(text: &[u8]) -> usize {
    if text.is_empty() {
        return 0;
    }
    let breaks = text.iter().filter(|byte| **byte == b'\n').count();
    if text.ends_with(b"\n") {
        breaks
    } else {
        breaks + 1
    }
}

/// Whether `path` lies inside one of `directories`.
fn inside_any(path: &str, directories: &[String]) -> bool {
    directories.iter().any(|directory| {
        path.strip_prefix(directory.as_str())
            .is_some_and(|rest| rest.starts_with('/'))
    })
}

/// Every ancestor directory of `path`, nearest first.
fn ancestors(path: &str) -> Vec<&str> {
    let mut result = Vec::new();
    let mut end = path.len();
    while let Some(index) = path[..end].rfind('/') {
        if index == 0 {
            break;
        }
        result.push(&path[..index]);
        end = index;
    }
    result
}

/// Whether anything, a dangling link included, is at `path`.
fn exists(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok()
}

/// Moves an unversioned path without replacing what is at the destination,
/// as `svn move` refuses to. `rename` alone would overwrite a file and, on
/// Unix, an empty directory.
fn move_on_disk(source: &Path, destination: &Path, shown: &str) -> Result<(), FunctionError> {
    let taken = || {
        plugin(
            "svn.move.destinationExists",
            format!("{shown} already exists."),
        )
    };
    if exists(destination) {
        return Err(taken());
    }
    if let Some(parent) = destination.parent() {
        std::fs::create_dir_all(parent)?;
    }
    if !std::fs::symlink_metadata(source)?.is_file() {
        // A directory or a symbolic link; checked again right before the move.
        if exists(destination) {
            return Err(taken());
        }
        std::fs::rename(source, destination)?;
        return Ok(());
    }
    // A hard link fails when the destination appeared meanwhile; the source
    // goes only once the destination holds the file.
    match std::fs::hard_link(source, destination) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => return Err(taken()),
        Err(error) => return Err(error.into()),
    }
    std::fs::remove_file(source)?;
    Ok(())
}

/// A private directory for one command's targets and message files,
/// removed when dropped.
struct Scratch(PathBuf);

impl Scratch {
    fn new() -> io::Result<Self> {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.subsec_nanos())
            .unwrap_or(0);
        loop {
            let count = COUNTER.fetch_add(1, Ordering::Relaxed);
            let name = format!("lithe-svn-{}-{nanos}-{count}", std::process::id());
            let directory = std::env::temp_dir().join(name);
            match std::fs::create_dir(&directory) {
                Ok(()) => return Ok(Self(directory)),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(error) => return Err(error),
            }
        }
    }

    fn path(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }

    /// The arguments that name `paths` as peg-escaped targets. A
    /// `--targets` file has no length limit, but svn on Windows reads it in
    /// the ANSI code page, so there paths go on the command line, which svn
    /// reads as Unicode, while they fit.
    fn targets(&self, paths: &[String]) -> io::Result<Vec<OsString>> {
        let targets: Vec<String> = paths.iter().map(|path| out::target(path)).collect();
        #[cfg(windows)]
        {
            let length: usize = targets.iter().map(|target| target.len() + 3).sum();
            if length <= INLINE_TARGETS_LIMIT {
                let mut arguments = vec![OsString::from("--")];
                arguments.extend(targets.into_iter().map(OsString::from));
                return Ok(arguments);
            }
        }
        let file = self.path("targets");
        let mut content = targets.join("\n");
        content.push('\n');
        std::fs::write(&file, content)?;
        Ok(vec![OsString::from("--targets"), file.into_os_string()])
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_verbatim_prefixes_are_removed() {
        assert_eq!(plain_path(r"\\?\C:\work\copy"), r"C:\work\copy");
        assert_eq!(
            plain_path(r"\\?\UNC\server\share\copy"),
            r"\\server\share\copy"
        );
        assert_eq!(plain_path(r"C:\work"), r"C:\work");
        assert_eq!(plain_path("/tmp/copy"), "/tmp/copy");
    }

    #[test]
    fn lines_are_counted_as_an_editor_counts_them() {
        assert_eq!(line_count(b""), 0);
        assert_eq!(line_count(b"a"), 1);
        assert_eq!(line_count(b"a\n"), 1);
        assert_eq!(line_count(b"a\nb"), 2);
        assert_eq!(line_count(b"\n\n"), 2);
    }

    #[test]
    fn ancestors_and_containment_use_contract_paths() {
        assert_eq!(ancestors("a/b/c.txt"), ["a/b", "a"]);
        assert!(ancestors("c.txt").is_empty());
        let directories = ["new".to_owned()];
        assert!(inside_any("new/a.txt", &directories));
        assert!(!inside_any("newer/a.txt", &directories));
        assert!(!inside_any("new", &directories));
    }

    #[test]
    fn a_scratch_directory_holds_targets_and_goes_away() {
        let scratch = Scratch::new().unwrap();
        let directory = scratch.0.clone();
        let arguments = scratch
            .targets(&["a@b.txt".to_owned(), "ü/x".to_owned()])
            .unwrap();
        if cfg!(windows) {
            assert_eq!(arguments, args(["--", "a@b.txt@", "ü/x@"]));
        } else {
            assert_eq!(arguments[0], "--targets");
            assert_eq!(
                std::fs::read_to_string(&arguments[1]).unwrap(),
                "a@b.txt@\nü/x@\n"
            );
        }
        drop(scratch);
        assert!(!directory.exists());
    }

    #[test]
    fn moving_on_disk_never_replaces_the_destination() {
        let scratch = Scratch::new().unwrap();
        let source = scratch.path("a.txt");
        std::fs::write(&source, "a").unwrap();
        let taken = scratch.path("b.txt");
        std::fs::write(&taken, "b").unwrap();
        let error = move_on_disk(&source, &taken, "b.txt").unwrap_err();
        assert!(error.to_string().contains("b.txt already exists"));
        let destination = scratch.path("deep/c.txt");
        move_on_disk(&source, &destination, "deep/c.txt").unwrap();
        assert!(!source.exists());
        assert_eq!(std::fs::read_to_string(destination).unwrap(), "a");
        std::fs::create_dir(scratch.path("dir")).unwrap();
        move_on_disk(&scratch.path("dir"), &scratch.path("moved"), "moved").unwrap();
        assert!(scratch.path("moved").is_dir());
    }
}

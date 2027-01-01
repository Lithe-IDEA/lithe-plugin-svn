# Subversion for Lithe

Subversion is a community VCS provider plugin for Lithe on macOS and Windows.
It lets Lithe's version control tool window show and commit the changes of
Subversion working copies in an open project: status, diff against the base,
history, annotate, check-in, rollback, update, conflict resolution, and moves
through svn.

The backend is a native program built with the official
[Rust plugin SDK](https://github.com/Lithe-IDEA/Lithe-core-rust/tree/main/shared/plugins/sdk/rust).
Lithe starts it straight from the package, so no runtime such as Node.js has to
be installed or found. Archives exist for macOS (one universal binary for Apple
Silicon and Intel) and for Windows x64 and ARM64.

The plugin requires a Lithe host supporting the declarative plugin contract v0
(`schemaVersion: 0`, `pluginAPIVersion: 0`, `requires: { "vcsProviders": 0 }`)
and structured plugin diagnostics (`litheLogging: 0`). The integration scenario
verifies the shipped package against Lithe Core and a real `svn` client.

## Install

Install Subversion 1.8 or newer first: for example `brew install subversion`
on macOS, or [SlikSVN](https://sliksvn.com/download/) or TortoiseSVN with its
command line tools on Windows. svn is not bundled; the plugin uses the client
you already use, with its own configuration and credential cache.

Install Subversion from [Lithe Store](https://github.com/Lithe-IDEA/Lithe-store),
or download the archive for your system from
[Releases](https://github.com/Lithe-IDEA/lithe-plugin-svn/releases)
(`svn-support-<version>-darwin.zip`, `-windows-x64.zip` or `-windows-arm64.zip`).
When installing from disk, choose Settings → Plugins → Install from Disk,
select the ZIP, and review the provider program, the svn client and its
network use. Then open a project that is, or contains, a Subversion working
copy.

## How it works

The plugin ID is `io.github.lithe-idea.svn-support`. The manifest declares a
`.svn` marker for working copy detection and `.svn/wc.db` as a metadata path.
When a compatible host needs a provider for a working copy, it starts the
packaged `bin/svn-provider` (`bin/svn-provider.exe` on Windows) and sends
operations defined by the
[Core VCS provider contract](https://github.com/Lithe-IDEA/Lithe-core-rust/blob/main/rust/contracts/vcs-provider-v1.md).
The provider runs the user's `svn` in the working copy root. Its output parser
converts XML from `status`, `info`, `log`, and `blame` into contract replies.

Every invocation uses `--non-interactive`, so only Subversion's own credential
cache answers and the provider never sees a password. It runs with a UTF-8
`LC_CTYPE` and `LC_MESSAGES=C` so non-ASCII paths work and errors can be
classified. Commands that change the working copy or the repository are shown
in Lithe's console; reads are not. Working copies older than format 1.7 (one
`.svn` per directory) are reported as unsupported.

On Windows, paths are reported with `/` separators and errors show paths
relative to the root whichever separator svn printed. Targets are passed on
the command line rather than through `--targets`, because svn reads that file
in the system's ANSI code page and would mangle non-ASCII names; only a
selection too long for one command line uses the file.

| Operation | svn | Notes |
| --- | --- | --- |
| `status` | `info`, `status --ignore-externals` | `head.revision` is the root directory's own working revision, as `svn info` shows it: after a check-in it stays at the older revision until `update` (mixed revisions). Paths in a changelist are listed like any other. Property changes of the root itself are not reported. An external is a root of its own. A move source is not listed; its destination is `renamed`. An unmodified locked file is not a change. |
| `baseContent` | `cat -r BASE` | A NUL byte makes the content binary. Added, replaced, and unversioned files have no base. Bases over 32 MiB are not shown. |
| `history`, `fileHistory` | `log --verbose` | The root's history starts at `HEAD`, so a revision just committed is listed; a file's starts at its base. A page whose changed paths exceed the output limit is returned with `changesTruncated`. |
| `annotate` | `blame`, then `log` for messages | Locally changed lines have no revision. Messages are left out when the log fails, for example offline. |
| `checkin` | `commit --depth empty` | Commits exactly the selected paths plus both halves of a move and added parent directories. Selected unversioned paths are added first, with everything below a new directory; selected missing paths are deleted. |
| `rollback` | `revert` | A scheduled add, delete, or replace is reverted with everything below it. Undoing a moved file deletes the copy and restores the source; a moved directory's copy stays on disk unversioned, because svn would delete unversioned files inside it. |
| `update` | `update --accept postpone` | Conflicts are read from status afterwards. |
| `fileOperation` | `add --parents`, `delete --force`, `move --parents` | An unversioned path is moved on disk instead, and never over an existing file or directory. |
| `resolve` | `resolve --accept working` | The user's working file is taken as the resolution. |
| `cleanup` | `cleanup` | |

Paths are passed with a trailing `@` so a name containing `@` is never read as
a peg revision; a move destination is not a target and is passed as it is.
svn errors map to contract codes by their first known code:

| svn codes | Contract error |
| --- | --- |
| `E155004`, `E155037` | `vcs.workingCopy.locked` |
| `E155036`, `E155021` | `vcs.workingCopy.unsupported` |
| `E155011`, `E160028`, `E160024`, `E170004` | `vcs.outOfDate` |
| `E155015` | `vcs.conflict` |
| `E170001`, `E215004`, `E230001` | `vcs.authentication.failed` |

A missing or unrunnable svn client is `vcs.tool.unavailable`. Any other failure
reaches Lithe as a provider failure with svn's message, with paths inside the
root shown relative to it.

Not in this version: Subversion locks, properties, changelists as groups,
branches/switch, relocate, and merge tracking.

## Diagnostic logs

The plugin requires a host offering `litheLogging: 0`. The Rust SDK sends typed
`lithe/log` notifications to the host's catalog and writer, in the current
session's `plugins/io.github.lithe-idea.svn-support/host` channel. Provider
process and protocol facts remain in `vcs/svn`. The SDK owns each request's
terminal event: meaningful success is INFO, failed operations are ERROR, and
cancelled requests are not errors. Repeated background status/base-content
successes are suppressed; their failures remain visible.

A recovered annotation-history failure records one WARN `degraded` fact with
a stable code and still returns the annotation without messages. It never
copies history XML, source, command arguments, repository addresses or credentials
into diagnostics. VCS console output remains separate from logs. The SDK does
not print raw exception messages or stack traces for failed requests.

Use Lithe's log window and diagnostic export. The plugin adds no writer, log
directory or idle task of its own.

## Development

```sh
cd backend && cargo test --locked && cd ..   # parsing and helpers, no svn needed
node scripts/build-backend.mjs darwin        # or windows-x64 / windows-arm64 using cargo-xwin on Linux or MSVC on Windows
node scripts/package.mjs --platforms darwin  # dist/ ZIP and SHA-256
```

`backend/src/svn_output.rs` and `backend/src/xml.rs` are pure and tested
against output recorded from a real svn (`test/fixtures/`). After a Subversion
upgrade, re-record with `scripts/record-fixtures.sh` and review the diff.

The backend depends on the Rust SDK by its Core commit (`rev` in
`backend/Cargo.toml`); `scripts/build-backend.mjs` writes the licenses of every
crate it links into `THIRD_PARTY_LICENSES.txt` next to the program.

The scenario test assembles the package for the current system and runs it
through Lithe Core's public JSON API, exactly as the host starts it, against a
throwaway `file://` repository. It needs svn, Rust, the built backend, and a
Core checkout. By default `prepare-core` uses `.artifacts/lithe-core` at the
Core commit the SDK is pinned to, which is what CI checks out:

```sh
node scripts/prepare-core.mjs
LITHE_SVN_INTEGRATION=1 node scripts/test.mjs
```

Locally another real Core checkout and revision can be selected:

```sh
node scripts/prepare-core.mjs --source /path/to/Lithe-core-rust --ref HEAD [--working-tree] [--target-dir /path/to/target]
```

`--working-tree` deliberately accepts uncommitted Core changes; without it,
dirty sources are rejected. The origin must be `Lithe-IDEA/Lithe-core-rust`
and HEAD must resolve to the selected ref. Preparation records the source
bytes and the harness and executable hashes, and tests reject any drift after
it. `LITHE_SVN` selects an svn client other than the first on `PATH`. Every
Core request and provider event wait is bounded, and each test stops its
provider session and Core process even when an assertion fails.

ARM64 Ubuntu cross-compiles both Windows targets with cargo-xwin and LLVM.
It also builds and signs the universal Mac binary with Zig, cargo-zigbuild and rcodesign. Ready pull requests and main run the Core
scenario with the packaged backends on macOS and Windows. Drafts run backend unit tests on Linux.
All builds, including releases, validate the archives against Lithe Store's rules.
Pushing a tag `v<version>` that matches `plugin.json` publishes them, with the
`## <version>` section of `CHANGELOG.md` as the release notes; the release
fails when that section is missing, so add it before tagging.

## License

Apache-2.0. See `LICENSE` and `NOTICE`.

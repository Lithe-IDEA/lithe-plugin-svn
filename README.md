# Subversion for Lithe (macOS)

Subversion is a community VCS provider plugin for Lithe. It lets Lithe's
version control tool window show and commit the changes of Subversion working
copies in an open project: status, diff against the base, history, annotate,
check-in, rollback, update, conflict resolution, and moves through svn.

**0.1.4 is a stable release** compatible with Lithe Desktop 0.8.20+ and eligible
for [Lithe Store](https://github.com/Lithe-IDEA/Lithe-store). This repository's
integration scenario verifies the assembled package against a compatible Lithe
Core checkout and a real `svn` client.

The plugin requires a Lithe host supporting the declarative plugin contract v0
(`schemaVersion: 0`, `pluginAPIVersion: 0`, `requires: { "vcsProviders": 0 }`)
and structured plugin diagnostics (`litheLogging: 0`). Older hosts refuse to
install it; stable Lithe 0.6.7 users should keep using 0.1.0. Windows is not
supported yet. The plugin uses the released Node.js SDK 0.5.0, pinned by tag
and SHA-256 in `sdk.lock.json`, speaking `litheLogging: 0` and `litheVcs: 0`.

## Install

Install Subversion 1.8 or newer (for example `brew install subversion`) and
Node.js 20.3 or newer first. Node runs the provider; svn is not bundled and is
the client you already use, with its own configuration and credential cache.

Install Subversion from [Lithe Store](https://github.com/Lithe-IDEA/Lithe-store),
or download `svn-support-0.1.4-darwin.zip` from
[Releases](https://github.com/Lithe-IDEA/lithe-plugin-svn/releases), or build it
with `node scripts/package.mjs`.
In Lithe, if installing from disk, choose Settings → Plugins → Install from Disk,
select the ZIP, review the provider command, the svn client and its network use,
and restart. Enable Subversion, then open a project that is, or contains, a
Subversion working copy.

In Settings → Build, Execution, Deployment → Toolchains, select **Node.js**
declared by **Subversion** to check or choose an installation. The directory
should contain `bin/node`. Automatic discovery checks the shell's `node`,
mise's default `latest` link, and the standard macOS Homebrew locations.

## How it works

The plugin ID is `io.github.lithe-idea.svn-support`. The manifest declares a
`.svn` marker for working copy detection and `.svn/wc.db` as a metadata path.
When a compatible host needs a provider for a working copy, it starts
`node provider/svn-provider.mjs --stdio` and sends operations defined by the
[Core VCS provider contract](https://github.com/Lithe-IDEA/Lithe-core-rust/blob/main/rust/contracts/vcs-provider-v1.md).
The provider runs the user's `svn` in the working copy root. Its output parser
converts XML from `status`, `info`, `log`, and `blame` into contract replies.

Every invocation uses `--non-interactive`, so only Subversion's own credential
cache answers and the provider never sees a password. It runs with a UTF-8
`LC_CTYPE` and `LC_MESSAGES=C` so non-ASCII paths work and errors can be
classified. Commands that change the working copy or the repository are shown
in Lithe's console; reads are not. Working copies older than format 1.7 (one
`.svn` per directory) are reported as unsupported.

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

Version 0.1.4 requires a host offering `litheLogging: 0`. The vendored official
Node SDK 0.5.0 sends typed `lithe/log` notifications to the host's catalog and
writer, in the current session's `plugins/io.github.lithe-idea.svn-support/host`
channel. Provider process and protocol facts remain in `vcs/svn`. The SDK owns each request's
terminal event: meaningful success is INFO, failed operations are ERROR, and
cancelled requests are not errors. Repeated background status/base-content
successes are suppressed; their failures remain visible.

A recovered annotation-history failure records one WARN `degraded` fact with
a stable code and still returns the annotation without messages. It never
copies history XML, source, command arguments, repository addresses or credentials
into diagnostics. VCS console output remains separate from logs. The SDK does
not print raw exception messages or stack traces for failed requests.

Use Lithe's log window and diagnostic export. The vendored SDK files are
byte-identical to the released Node.js SDK 0.5.0 archive, as pinned by
`sdk.lock.json`. No plugin writer, log directory or idle task is added.
Windows still uses v1 logging; no Windows v2 acceptance is claimed.

## Development

```sh
node --test test/svn-output.test.mjs test/xml.test.mjs   # parsing, no svn needed
node scripts/verify-sdk.mjs                               # vendored SDK matches sdk.lock.json
node scripts/verify-sdk.mjs --download                    # ... and the released SDK archive
node scripts/package.mjs                                  # dist/ ZIP and SHA-256
```

`provider/svn-output.mjs` and `provider/xml.mjs` are pure and tested against
output recorded from a real svn (`test/fixtures/`). After a Subversion
upgrade, re-record with `scripts/record-fixtures.sh` and review the diff.

The scenario test runs the assembled package through Lithe Core's public JSON
API, exactly as the host starts it, against a throwaway `file://` repository.
It needs svn, Rust, and the selected Core source checked out at
`.artifacts/lithe-core`, and the Core source must offer `litheLogging: 0`. See
**Core integration source** below for strict source verification, local
unpublished working-tree validation and the full command.

```sh
node scripts/prepare-core.mjs
LITHE_SVN_INTEGRATION=1 node scripts/test.mjs
```

`LITHE_SVN` selects an svn client other than the first on `PATH`. Every Core
request and provider event wait is bounded, and each test stops its provider
session and Core process even when an assertion fails.

## Updating the SDK

The Node SDK is the released Node.js SDK 0.5.0, vendored from
[Lithe-IDEA/Lithe-core-rust](https://github.com/Lithe-IDEA/Lithe-core-rust).
`sdk.lock.json.sdk` pins its tag `sdk-node-v0.5.0`, commit, release asset URL and
SHA-256; every vendored file records its path inside the archive and its own
SHA-256, and carries no local changes. `testSupport` identifies the
test-support files taken from the Lithe host repository; `coreSource`
independently selects the integration host (see **Core integration source**
below). To update the SDK, take a newer released Node.js SDK archive, replace
the vendored files with its contents, update the `sdk` release fields and every
file hash, and run `node scripts/verify-sdk.mjs --download`, which also
downloads the release archive and requires the vendored files to match it.
Unpinned or changed vendor files are rejected before testing and packaging.

## Core integration source

CI and release verification explicitly check out `sdk.lock.json.coreSource.ref`
(`main`) from the verified Core repository (`Lithe-IDEA/Lithe-core-rust`). The
Core source must offer `litheLogging: 0`; preparation rejects a Core checkout
missing the typed operation catalog rather than attempting an old-protocol
fallback. It records the resolved commit and exact source SHA-256; this moving
test ref is not presented as a pinned release artifact. SDK vendor hashes and
the test-support source remain independently pinned.

Local validation can select a particular real Core checkout and revision:

```sh
node scripts/prepare-core.mjs --source /path/to/Lithe-core-rust --ref HEAD --working-tree --target-dir /path/to/Lithe-core-rust/rust/target
LITHE_SVN_INTEGRATION=1 node scripts/test.mjs
```

`--working-tree` is a deliberate opt-in for local unpublished host changes;
without it, dirty sources are rejected. The origin must still match the host
repository and HEAD must resolve to the selected ref. The source remains
unchanged: a test-only Rust executable links the built Core library in the
plugin's private `.artifacts/core-target/`. Preparation records tracked and
untracked `rust/` and `shared/` bytes, the harness and executable hashes;
tests reject any drift after preparation. A caller may reuse an existing
Cargo target with `--target-dir`, but never shares plugin state or log files.

## License

Apache-2.0. See `LICENSE` and `NOTICE`.

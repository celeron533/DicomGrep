# DicomGrep

## Contents

- [DicomGrep](#dicomgrep)
  - [Contents](#contents)
  - [Introduction](#introduction)
  - [Quick Start](#quick-start)
    - [Download and Run](#download-and-run)
    - [Your First Search](#your-first-search)
  - [Advanced Usage](#advanced-usage)
    - [Desktop GUI](#desktop-gui)
    - [Linux GUI Prerequisites](#linux-gui-prerequisites)
    - [Command Line](#command-line)
    - [Dictionary Lookup](#dictionary-lookup)
    - [Custom Tag Dictionaries](#custom-tag-dictionaries)
    - [Old C# Versions](#old-c-versions)
  - [Developer Guide](#developer-guide)
    - [Build and Test](#build-and-test)
    - [CLI Development](#cli-development)
    - [Desktop GUI Development](#desktop-gui-development)
    - [Updating the Project Version](#updating-the-project-version)
    - [Regenerating Dictionary Data](#regenerating-dictionary-data)
    - [GitHub Actions](#github-actions)
    - [Library Usage](#library-usage)
      - [Multi-Tag Expression Search](#multi-tag-expression-search)
    - [Behavior Preserved](#behavior-preserved)
    - [Explicit Compatibility Limits](#explicit-compatibility-limits)
    - [Source Mapping](#source-mapping)

## Introduction

DicomGrep searches local DICOM files for metadata values without uploading
files. Search by DICOM Tag, value, SOP Class UID, or a combination of these
criteria.

- Use the desktop GUI to search and inspect matching files and Tags, or the CLI
  for scripted searches and dictionary listings.
- Match values as normal text, wildcards, or regular expressions.
- Search in parallel, keep the 10 most recent distinct searches, and open
  matching files or their folders.
- Use standard and custom DICOM Tag dictionaries.

![Main Window](./README_images/01_SearchResult.png "Main Window")

The original C# project is retired. DicomGrep has been rewritten in Rust with
AI, bringing cross-platform support and better performance. The GUI, CLI, and
Rust library share the same search core.

This is a personal project inspired by the author's day-to-day use, so updates
may be infrequent and unexpected bugs may occur. Pull requests are welcome.

## Quick Start

### Download and Run

1. Open the [Releases page](https://github.com/celeron533/DicomGrep/releases)
   and download the archive for your system from the latest published release
   (`dicom-grep-windows.zip` or `dicom-grep-linux.tar.gz`).
2. Extract the archive into a writable directory, keeping the included files
   together. It contains the GUI, the CLI, and `metadata.json`.
3. Start `dicom-grep-gui` (`dicom-grep-gui.exe` on Windows) from a graphical
   desktop session.

The applications create dictionary templates beside the executables, and the
GUI saves its settings there. Linux requires extra GUI libraries; see
[Linux GUI Prerequisites](#linux-gui-prerequisites). On Windows, install the
WebView2 Runtime if it is not already present.

[![Github All Releases](https://img.shields.io/github/downloads/celeron533/DicomGrep/total.svg)](https://github.com/celeron533/DicomGrep/releases)

### Your First Search

1. In **Search path**, choose a folder containing DICOM files.
2. Enter `(0010,0010)` in **DICOM Tag** and `Smith` in **DICOM Tag value**
   to search Patient Name values containing `Smith`.
3. Select **Search**, then select a matching file to inspect its matched Tags.

By default, the search matches `*.dcm` files and ignores case. See
[Desktop GUI](#desktop-gui) for more options.

## Advanced Usage

### Desktop GUI

1. Start `dicom-grep-gui` (Windows: `dicom-grep-gui.exe`).
2. Set **Search path** or use the folder button to choose a directory. Adjust
   **File types** if you do not want the default `*.dcm` filter.
3. Optionally enter a **SOP Class UID**. Choose **Single condition** for the
   existing Tag/value search, or **Multiple conditions** to build nested
   **AND**/**OR** groups in the condition editor. Each condition can select a
   numeric or private Tag from the dictionary and enter its own value. A group
   matches when all its children match (AND) or any child matches (OR).
   Conditions are combined within each file, so separate conditions may match
   different sequence items. Empty values use the existing Tag-presence/value
   behavior. **NOT** is not supported.
4. Choose **Normal**, **Wildcard**, or **Regex** matching, and adjust
   case-sensitivity, whole-value matching, subfolder search, and thread count as
   needed.
5. Select **Search**. Select a matching file to inspect its matched Tags.
   **Search in Results** narrows the current result set; **Cancel** stops the
   search and retains completed results.

In single-condition **Regex** mode, the value is checked as you type using the
same Rust regex rules as search. Invalid expressions are marked beside the
value field and cannot be submitted. In multiple-condition mode, all condition
values are checked when applying the editor and again before search. Empty or
whitespace-only values still disable value filtering. If validation is pending
or unavailable in single-condition mode, search remains available and checks
the expression before changing the current results.

If a background search panics and unwinds, the GUI reports the failure and
discards its partial results. A new search can then be started.

The GUI also supports sorting results, exporting results or matching file
paths, resizing panes and table columns, and opening a matching file's context
menu for file and folder actions. The results export rereads matching files;
inaccessible or changed files are reported as errors. Export files may contain
sensitive data and should be handled accordingly.

Click a column header to sort; each new search returns the table to search
order. Headers remain visible while scrolling. Drag a column edge to resize it;
the focused column handle also supports Left/Right and Home. Drag the pane
dividers to resize them; when focused, use Left/Right or Up/Down respectively,
or Home/End. The progress bar shows matching files in dark blue and searched
files without matches in light blue; the remaining portion represents
unsearched files.

The native File menu provides separate text exports for result details and
matching file paths, and Exit. Export is available after a search finishes
with matches, including partial results after cancellation. The path export
uses the current search result snapshot without re-reading file contents,
including after **Search in Results**. It writes one absolute path per line,
without resolving symbolic links; order is unspecified. A dialog shows the
number of files processed and allows cancellation; cancellation discards the
temporary export without replacing an existing destination. About is available
from Help. Its **Check for updates** button checks the latest stable GitHub
Release and offers a link when a newer version is available; it does not
download or install updates.

The View menu includes language, theme, and font-size choices. The manually
selected **High contrast** theme uses a dark, high-contrast palette; when the
operating system forces its own colors, those system colors take precedence.
Native menus and title bars remain subject to the operating system. Language follows
the system by default; English and Simplified Chinese are available. Manual
choices, both search modes and their conditions are saved in `settings.toml`
beside the executable. The settings file also contains the most recent 10
distinct searches, including the active mode and its conditions. **Search
values, paths, and history can contain sensitive data**; protect or delete this
file as appropriate. If the settings file cannot be loaded, defaults are used,
an error is shown, and the original file is not overwritten during that
session. Settings from the former user-directory location are not migrated
automatically. The executable directory must be writable to save settings.
Dictionary entries and diagnostic details from underlying libraries remain in
their original language.

![DICOM Tag Lookup](./README_images/02_Dictionary.png "DICOM Tag Lookup")
![Tag Value Details](./README_images/03_TagDetails.png "Tag Value Details")
![About](./README_images/04_About.png "About")

### Linux GUI Prerequisites

To extract the Linux archive and start the GUI from a graphical desktop session:

```sh
tar -xzf dicom-grep-linux.tar.gz
./dicom-grep-gui
```

The CLI does not need a graphical desktop or the GUI libraries. The Linux GUI
requires a graphical desktop session and `WebKitGTK 4.1`, `GTK 3`, `Ayatana
AppIndicator`, and `librsvg` runtime libraries. On **Debian/Ubuntu** systems where
these package names are available, install them with:

```sh
sudo apt update
sudo apt install libwebkit2gtk-4.1-0 libgtk-3-0 libayatana-appindicator3-1 librsvg2-2
```

Package names and availability vary across Linux distributions and releases.
The Linux GUI binary is built in CI; GUI runtime behavior has not yet been
verified on Linux.

### Command Line

Run `dicom-grep --help` to display the built-in help. For example, search
recursively for files whose Patient Name contains `Smith`:

**Windows PowerShell**

```powershell
.\dicom-grep.exe --dir 'C:\DICOM' --recursive --tag '(0010,0010)' --value 'Smith'
```

**Linux**

```sh
./dicom-grep --dir "/data/DICOM" --recursive --tag '(0010,0010)' --value 'Smith'
```

All options:

| Option | Meaning | Default |
| --- | --- | --- |
| `-d, --dir` | Directory to search | Current directory |
| `-f, --file-type` | Filename glob to search | `*.dcm` |
| `-r, --recursive` | Include subdirectories | Off |
| `--sop` | Exact SOP Class UID filter | No filter |
| `-t, --tag` | Numeric Tag: `(GGGG,EEEE)` or `GGGGEEEE`; private selector: `(GGGG,xxEE)` or `GGGGxxEE` | All Tags |
| `--private-creator` | Creator for a private `(GGGG,xxEE)` selector | None |
| `-v, --value` | Tag value to search | No value filter |
| `-c, --case-sensitive` | Match values case-sensitively | Off |
| `-w, --whole-word` | Anchor the pattern with `^` and `$` | Off |
| `-j, --threads` | Parallel search threads; `0` selects logical CPU count | `0` |
| `--pattern` | `Normal`, `Wildcard`, or `Regex` (also `0`, `1`, `2`) | `Normal` |
| `--paths-only` | Output only absolute paths of matching files, one per line | Off |
| `-l, --lookup` | List a dictionary (`DICT`, `PRIVATE`, or `UID`) instead of searching; `0` and `1` also select `DICT` and `UID` | None |
| `-h, --help` | Show usage | |
| `-V, --version` | Show version | |

Pattern and lookup names are case-insensitive. A Tag can be written as
`(0010,0010)`, `0010,0010`, `00100010`, or `(00100010)`. A private selector such as
`0011xx01` must be paired with `--private-creator ACME`. Unlike the C# CLI's
duplicate `-t` alias, Rust reserves `-t` for Tag and uses `-j` for thread
count.

Normal mode treats the value as a literal substring. Wildcard mode uses `*` for
any sequence and `?` for one character. Regex mode accepts Rust regex syntax;
it does not support .NET look-around or backreferences. Matching is
case-insensitive by default. `--whole-word` adds `^` and `$` anchors to the
pattern; it is not a word-boundary search.

Search output includes the criteria, file count, matched filenames, and a
completion message. File and directory errors go to stderr. Matching filenames
are printed when the search finishes, in unspecified order. Ctrl+C requests
cancellation and prints partial results after in-progress files finish.

With `--paths-only`, stdout contains only matching absolute paths, one per
line; zero matches produce empty stdout. Warnings and errors remain on stderr,
and exit codes are unchanged. This option cannot be combined with `--lookup`.
Both the CLI path output and GUI path export use UTF-8 with LF line endings,
deduplicate paths, and fail if a path contains a carriage return or newline or
cannot be represented as UTF-8. Symbolic links are not resolved.

Exit codes: `0` for successful search (including zero matches), lookup, help,
or version; `1` for invalid directories/expressions or file/directory read
errors; `2` for invalid CLI arguments; `130` for cancellation.

### Dictionary Lookup

List the embedded and custom dictionaries without searching:

```powershell
.\dicom-grep.exe --lookup DICT
.\dicom-grep.exe --lookup PRIVATE
.\dicom-grep.exe --lookup UID
```

Lookup prints pipe-delimited records and a final count. CSV quoting is used
when a field contains the separator, quotes, or newlines. The output columns
are:

- DICT: `Tag|Name|Keyword|VR|VM|IsRetired`.
- PRIVATE: `PrivateCreator|Tag|Name|Keyword|VR|VM|IsRetired`.
- UID: `UID|Name|Keyword|Type|IsRetired`.

The embedded lookup snapshot is generated from DICOM PS3.6 tables 6-1, 7-1,
8-1, and A-1. Repeating Tag ranges retain `xx` notation. The lookup snapshot
and the DICOM-rs parser dictionary have independent versions. The
fo-dicom-specific `IsImageStorage`, `IsVolumeStorage`, and `StorageCategory`
fields are not reproduced. Custom C# XML dictionaries are not loaded.

### Custom Tag Dictionaries

On normal CLI or GUI startup, each executable creates missing files beside
itself, without overwriting existing files:

- `DICOM Dictionary.csv`: `Tag,Name,Keyword,VR,VM,IsRetired`
- `Private Dictionary.csv`: `PrivateCreator,Tag,Name,Keyword,VR,VM,IsRetired`

These are UTF-8 comma-separated CSV files; quote fields containing commas or
quotes. Each template contains a real example row: the standard Patient Name
entry and an illustrative private ACME entry. The examples take effect until
removed or edited. Changes are loaded on the next program start. CLI and GUI
in different executable directories have separate dictionaries. CLI help and
version do not create files. Installed or read-only directories may not permit
creation: a warning identifies the path, and the application continues.

Example standard entry:

```csv
Tag,Name,Keyword,VR,VM,IsRetired
"(0010,0010)","Patient's Name",PatientName,PN,1,false
```

Example private entry:

```csv
PrivateCreator,Tag,Name,Keyword,VR,VM,IsRetired
ACME,"(0011,xx01)",Example Private Tag,ExamplePrivateTag,LO,1,false
```

Custom standard entries override embedded entries, including ranges using `x`;
within custom entries the most specific match wins. Private entries use an odd
group, an exact creator, and the low byte of the element, not a fixed block.
The creator is matched case-sensitively after removing DICOM trailing padding.
An invalid or ambiguous file is ignored in full with a warning; the other file
and built-in entries remain available. `--lookup DICT` preserves its column
format and includes custom standard entries; `--lookup PRIVATE` lists private
entries. The GUI lookup permits selecting a private entry for creator-relative
search. Each nested dataset resolves its own creator blocks independently.

These dictionaries affect lookup and displayed metadata, **not DICOM
decoding**. In particular, an implicit-VR private element may still be decoded
as `UN` and searched with the existing ASCII fallback. In the GUI details
window, users can temporarily reinterpret a displayed primitive value as any
standard DICOM VR; this changes only its display, not file decoding or search
results. Invalid byte lengths and sequence values cannot be reinterpreted.

### Old C# Versions

Download binary:

<https://github.com/celeron533/DicomGrep/releases/tag/v1.6.8>

Source code branch:

<https://github.com/celeron533/DicomGrep/tree/Retired_CSharp>

## Developer Guide

### Build and Test

Run from the repository root with a stable Rust toolchain supporting edition
2024:

```powershell
cargo test
cargo run --example search -- 'C:\DICOM' 'Smith'
```

The example recursively searches `*.dcm` files for Patient Name values
containing `Smith`, ignoring case. Omit the text to search for nonempty Patient
Name values.

### CLI Development

Build the release CLI with `cargo build --release --bin dicom-grep`. The
executable is `target/release/dicom-grep.exe` on Windows and
`target/release/dicom-grep` on Linux/macOS. It can be run directly without
Cargo.

### Desktop GUI Development

The Tauri 2 and Vue GUI uses the same Rust search core as the CLI. Install
Node.js 22.12 or newer and the
[Tauri 2 prerequisites](https://v2.tauri.app/start/prerequisites/), including
WebView2 on Windows. On Debian/Ubuntu, GUI builds require `pkg-config`,
`libwebkit2gtk-4.1-dev`, `libayatana-appindicator3-dev`, `librsvg2-dev`, and
`patchelf`; running the GUI also requires a graphical desktop session. macOS
requires the Xcode command line tools. From the repository root:

```powershell
npm ci
cargo test --manifest-path src-tauri/Cargo.toml --locked
npm run tauri -- dev
npm run tauri -- build --no-bundle -- --locked
```

For isolated development testing, set `DICOM_GREP_TEST_SETTINGS_PATH` to an
absolute settings file path before running the debug application. Release
builds ignore this variable.

The release executable is `target/release/dicom-grep-gui.exe` on
Windows and `target/release/dicom-grep-gui` on Linux/macOS. The GUI
has not yet been verified on Linux or macOS. Tauri uses the operating system's
webview and installed fonts.

The CLI/core and GUI are members of one Cargo workspace and share the root
`Cargo.lock` and `target` directory. Plain `cargo test` tests the core and CLI;
use `cargo test --workspace --locked` to test both packages. Builds may use
different dependency artifacts for different profiles or enabled features. Both
packages use the release profile configured in the root `Cargo.toml`.
If migrating from an older checkout, copy any settings or custom dictionaries
you want to keep from `src-tauri/target/{debug,release}` to the corresponding
root `target` directory; they are not migrated automatically. Inspect the old
directory before removing it.

### Updating the Project Version

With Node.js, npm, and Cargo available, run from the repository root:

```powershell
npm run version:sync -- 2.1.0
npm run version:check
```

The synchronization command updates the CLI, desktop, Tauri, and npm versions
and their lockfiles. It accepts release versions and prereleases such as
`2.1.0-rc.1`, but not build metadata. Cargo runs offline, so its dependencies
must already be cached. The command does not create Git commits or tags or
upgrade third-party dependencies; on failure it restores the original files.
The check command reports mismatched project versions without changing files.

### Regenerating Dictionary Data

Install Node.js 22.12 or newer and run `npm ci`, then regenerate the checked-in
CSV data (requires network access):

```powershell
npm run dictionary:update
```

Use `--source-path` to supply a downloaded official Part 6 XML document and
`--output-directory` to write elsewhere:

```powershell
npm run dictionary:update -- --source-path 'C:\DICOM\part06.xml' --output-directory 'C:\DICOM\output'
```

For a local XML source, the recorded time is the generation time, not the
download time. Run `npm run test:dictionary` to test generation using local
fixtures. Add `--update-if-changed` to preserve the existing files and
generation time when the dictionary CSVs and edition are unchanged.
Regeneration is explicit, never part of the build.

### GitHub Actions

- **Update DICOM dictionaries** runs weekly on Monday at 02:17 UTC or manually.
  It generates data against the default branch and creates or updates a PR
  when the CSV contents or DICOM edition differ from that branch. The
  automation branch is reset to the generated result when it differs, so do not
  add manual commits to it. If the generated data matches the default branch,
  an existing automation PR is closed. The repository must allow GitHub Actions
  to create pull requests and grant the workflow the configured write
  permissions.
- **Build** runs on pushes, pull requests, and manual dispatch for Windows and
  Linux. Its jobs test the core and desktop backend and upload CLI and Tauri GUI
  binaries with the snapshot metadata. On version tag pushes, it collects both
  platform artifacts and creates a draft GitHub Release with generated release
  notes; a maintainer must publish the draft. The Linux archive is a tarball to
  preserve executable permissions. Builds use the dictionary in the
  checked-out commit.

The dictionary workflow uses the default `GITHUB_TOKEN`, so its PR does not
automatically trigger other workflows. Manually run the build workflow on the
PR branch to validate it before merging; after a human merge, the push builds
use the updated snapshot. Manual dispatch requires the workflow to exist on
the default branch.

### Library Usage

```rust
use dicom_grep_core::{CancellationToken, SearchCriteria, SearchService, Tag};

let mut service = SearchService::default();
let cancellation = CancellationToken::default();
let mut criteria = SearchCriteria {
    search_path: "C:/DICOM".into(),
    search_tag: Some(Tag(0x0010, 0x0010)),
    search_text: "Smith".into(),
    include_subfolders: true,
    ..Default::default()
};
let report = service.search(&criteria, &cancellation)?;
for result in &report.matches {
  println!("{}", result.full_filename.display());
}

criteria.search_in_results = true;
criteria.search_text = "John".into();
let narrowed = service.search(&criteria, &CancellationToken::default())?;
# Ok::<(), dicom_grep_core::SearchError>(())
```

#### Multi-Tag Expression Search

The library also supports nested `AND` and `OR` expressions. Each leaf checks a
numeric or private Tag, and leaves in the same expression can match different
elements or different sequence items in one file:

```rust
use dicom_grep_core::{
    CancellationToken, SearchCriteria, SearchService, Tag, TagCondition,
    TagExpression, TagSelector,
};

let expression = TagExpression::And(vec![
    TagExpression::Condition(TagCondition {
        selector: TagSelector::Numeric(Tag(0x0010, 0x0010)),
        value: "Smith".into(),
    }),
    TagExpression::Or(vec![
        TagExpression::Condition(TagCondition {
            selector: TagSelector::Numeric(Tag(0x0008, 0x0060)),
            value: "CT".into(),
        }),
        TagExpression::Condition(TagCondition {
            selector: TagSelector::Numeric(Tag(0x0008, 0x0060)),
            value: "MR".into(),
        }),
    ]),
]);
let criteria = SearchCriteria {
    search_path: "C:/DICOM".into(),
    include_subfolders: true,
    ..Default::default()
};
let report = SearchService::default().search_expression(
    &criteria,
    &expression,
    &CancellationToken::default(),
)?;
# Ok::<(), dicom_grep_core::SearchError>(())
```

Expression searches use the criteria's global value matching options
(`match_pattern`, `case_sensitive`, and `whole_word`); each leaf supplies its
own value and Tag selector. Search path, file type, SOP Class UID, threading,
and search-in-results settings continue to come from `SearchCriteria`; its
single-Tag selector and value fields are ignored by expression searches.
Empty `AND`/`OR` groups and invalid regex values return errors. When a file
matches, result details include elements matched by any leaf condition, with
each element reported once even if multiple leaves match it. Streaming
expression searches and `inspect_file_expression` follow the same rules.
The GUI supports both multiple-condition
expressions and the existing single-Tag mode; the CLI still supports only
single-Tag search.

`search` blocks until complete. Clone the cancellation token and call `cancel()`
from another thread to stop scanning or prevent additional files from starting.
An in-progress file read/match is allowed to finish, as in the C# implementation.
Use a fresh token for each new search. A cancelled search retains its partial
matches for a subsequent search within results. A `SearchService` reuses its
worker pool across searches until the effective thread count changes or the
service is dropped.

`search_with_events` accepts an `Fn(SearchEvent) + Sync` callback for file
lists, file loads, per-file completion counts, and the final report. Load
callbacks can run concurrently on worker threads; completion callbacks are
serialized on a separate dispatcher thread. Completed files wait in a bounded
queue, so slow callbacks eventually apply backpressure. In parallel searches,
files already in progress or queued when cancellation is requested may still
complete. Keep callbacks short and nonblocking. Results and errors are
borrowed during callbacks; clone them when needed beyond the callback. No UI
framework is required.

`search_streaming_with_options` accepts an `is_summary` flag. When true, each
matching file has an empty `items` list and its `match_count` reports the number
of matches, without constructing item details. Use `inspect_file` to read
details on demand; the file may have changed since the search. With the flag
set to false, or with `search_streaming_with_events`, `items` contains all
matches and `match_count` equals its length.

### Behavior Preserved

- Collect candidate filenames first, optionally including subdirectories.
- Match a single filename glob (`*.dcm` by default); matching is
  case-insensitive on Windows. Directory symlinks are not followed.
- Parallel file search: `search_threads = 0` uses logical CPU parallelism.
- Exact SOP Class UID and Tag filters, combined with value matching using AND.
- A blank SOP filter is ignored. As in C#, a missing Dataset SOP Class UID does
  not trigger rejection by the SOP filter.
- When a SOP filter is specified, files with a nonmatching Dataset SOP Class UID
  are rejected before the rest of the Dataset is read. Errors later in those
  files may therefore not be reported; this early check assumes standard Tag
  ordering and may behave differently for out-of-order or duplicate Tags.
- Search both file meta information and the Dataset, recursively entering SQ
  items even when the parent sequence Tag does not match the requested Tag.
- In the GUI's multiple-condition mode, evaluate nested AND/OR groups at the
  file level. Matching details include elements matched by any leaf condition;
  an element matched by multiple conditions appears only once. Searches,
  on-demand inspection and detail exports use the same search-condition
  snapshot.
- With an empty search text, matching SQ elements report `Count = N`; an SQ's
  count string is not searched when value text is supplied.
- Skip OB, OF, OW, and encapsulated pixel values; skip zero-value primitives.
- Guess UN values longer than one byte as ASCII, replacing non-ASCII bytes with
  `?`, consistent with the original ASCII fallback.
- Match any individual component of a multi-valued element. Return all matched
  elements with values joined by a backslash.
- Normal mode escapes regex metacharacters. Wildcards translate `*` to `.*`
  and `?` to one character. Default value matching is case-insensitive and
  substring-based. Dots in patterns match newlines.
- `whole_word` preserves the C# implementation's addition of `^` and `$` to
  the pattern; it is not a word-boundary search.
- An all-whitespace search text disables primitive value filtering; unlike an
  empty string, it does not cause SQ count entries to be returned.
- Detected bad files and inaccessible paths appear in `SearchReport.issues`
  without aborting other files. Matching filenames are retained by the service
  for `search_in_results`; complete results are owned by the returned report.

### Explicit Compatibility Limits

- Rust's `regex` syntax does not support .NET look-around or backreferences.
  Invalid/unsupported expressions return `SearchError` before searching.
- Search criteria support numeric Tags and private-creator-relative Tags; the
  C# custom XML dictionaries are not implemented in this port.
- The result `buffer` contains the decoded primitive's bytes from DICOM-rs:
  text is UTF-8 and binary numbers use native byte order. It is not guaranteed
  to be the original on-disk byte sequence or original character encoding.
- Files not rejected by the SOP prefilter are loaded completely into memory,
  including pixel data, without decoding pixels. This does not reproduce
  fo-dicom's lazy large-value loading.
- Supported transfer syntaxes and character sets depend on DICOM-rs. Tests
  cover explicit/implicit little endian, explicit big endian, deflated
  explicit little endian, and UTF-8 text; exhaustive fo-dicom parity is not
  claimed.
- Files without Part 10 file meta information can be searched as raw data
  sets. Their transfer syntax is inferred from the first element: implicit VR
  little endian or explicit VR (little endian by default, big endian when
  the first group indicates it). Without a transfer syntax UID this inference
  can be ambiguous, and deflated data sets cannot be detected. File meta
  Tags are not available for these files.
- Safe parallel collection replaces the original shared mutable filename
  list. Results are not guaranteed to be sorted.

### Source Mapping

- `src/criteria.rs`: C# `SearchCriteria`, `MatchPatternEnum`, `CompareString`.
- `src/search.rs`: C# `SearchService`, result entities, cancellation, and events.
- `src/search/reader.rs`: DICOM file reading and transfer-syntax detection.
- `src/search/dataset.rs`: recursive dataset and value matching.
- `src/search/charset.rs`: DICOM character-set handling and text decoding.
- `src/search/value.rs`: primitive value reinterpretation.
- `src/main.rs`: C# CLI search arguments and command dispatch.
- `src-tauri/`: independent Tauri desktop executable and configuration.
- `src-tauri/src/backend/`: desktop settings, search, dictionary, export, and system commands.
- `ui/`: Vue desktop interface.
- `src/dictionary.rs`: custom Tag dictionaries, templates, and lookup.
- `src/lookup.rs`: offline CLI dictionary listing.
- `data/*.csv`: generated standard dictionary records.
- `data/metadata.json`: dictionary edition, generation time, and XML source.
- `scripts/update-dictionaries.mjs`: reproducible dictionary data generation.
- `tests/search/`: synthetic DICOM fixtures and search, decoding, and CLI tests.
- `examples/search.rs`: minimal library invocation separate from the CLI.

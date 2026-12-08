# DicomGrep

DicomGrep searches local DICOM files for metadata values. The same Rust search
core powers a desktop GUI, a command-line application, and a Rust library.
Search by DICOM Tag, value, SOP Class UID, or a combination of these criteria.
The application does not upload files.

## Features

1. 🔎 Search DICOM by specific SOP Class, DICOM Tag and/or Tag value.
2. When searching the Tag value, you can use also use Wildcard or Regex.
3. Retain 10 search criteria. 📚
4. Multi-thread search (depend on logic CPU numbers)
5. Simple file operations 📄 (open directory, open file, etc.)

![Main Window](./README_images/01_SearchResult.png "Main Window")
![DICOM Tag Lookup](./README_images/02_Dictionary.png "DICOM Tag Lookup")
![Tag Value Details](./README_images/03_TagDetails.png "Tag Value Details")
![About](./README_images/04_About.png "About")

The original C# project is retired. DicomGrep has been rewritten in Rust with
AI, bringing cross-platform support and better performance.

This is a personal project inspired by the author's day-to-day use, so updates
may be infrequent and unexpected bugs may occur. Pull requests are welcome.

## 1. Project Overview

The GUI is intended for interactive searches and reviewing matching files and
Tags. The CLI is useful for scripted searches and dictionary listings. Both
applications support standard and custom DICOM Tag dictionaries.

## 2. User Guide

### Download

Windows and Linux binaries are available from the
[GitHub Releases page](https://github.com/celeron533/DicomGrep/releases):

1. Open the Releases page and select the latest published release.
2. Download the Windows archive (`dicom-grep-windows.zip`) or the Linux archive
   (`dicom-grep-linux.tar.gz`).

[![Github All Releases](https://img.shields.io/github/downloads/celeron533/DicomGrep/total.svg)](https://github.com/celeron533/DicomGrep/releases)

Each version tag's successful **Build** workflow creates a draft release with
generated release notes. A maintainer must publish the draft before it appears
as a public download.

The Windows archive contains `dicom-grep-gui.exe`, `dicom-grep.exe`, and
`metadata.json`. Extract the files into a writable directory. Double-click
`dicom-grep-gui.exe` to start the GUI, or open PowerShell in that directory to
run the CLI.

The Linux release is a tarball. Extract it into a directory:

```sh
tar -xzf dicom-grep-linux.tar.gz
```

It contains `dicom-grep-gui`, `dicom-grep`, and `metadata.json`. Run the GUI
from a graphical desktop session, or use the CLI from a terminal:

```sh
./dicom-grep-gui
./dicom-grep --help
```

Keep the executables in a writable directory: the applications create
dictionary templates beside themselves on first normal startup, and the GUI
saves its settings there.

### Linux GUI prerequisites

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

On Windows, the GUI uses WebView2. Install the WebView2 Runtime if it is not
already present on your system.

### Desktop GUI

1. Start `dicom-grep-gui` (Windows: `dicom-grep-gui.exe`).
2. Set **Search path** or use the folder button to choose a directory. Adjust
   **File types** if you do not want the default `*.dcm` filter.
3. Optionally enter a **SOP Class UID**, **DICOM Tag**, **Private creator**, and
   **DICOM Tag value**. The dictionary buttons help find SOP Classes and Tags.
4. Choose **Normal**, **Wildcard**, or **Regex** matching, and adjust
   case-sensitivity, whole-value matching, subfolder search, and thread count as
   needed.
5. Select **Search**. Select a matching file to inspect its matched Tags.
   **Search in Results** narrows the current result set; **Cancel** stops the
   search and retains completed results.

The GUI also supports sorting results, exporting matching filenames, resizing
panes and table columns, and opening a matching file's context menu for file
and folder actions. Export rereads matching files; inaccessible or changed
files are reported as errors. Export files contain patient data and should be
handled accordingly.

Click a column header to sort; each new search returns the table to search
order. Headers remain visible while scrolling. Drag a column edge to resize it;
the focused column handle also supports Left/Right and Home. Drag the pane
dividers to resize them; when focused, use Left/Right or Up/Down respectively,
or Home/End. The progress bar shows matching files in dark blue and searched
files without matches in light blue; the remaining portion represents
unsearched files.

The native File menu provides text export and Exit. Export is available after a
search finishes with matches. A dialog shows the number of files processed and
allows cancellation; cancellation waits for the current file and discards the
temporary export without replacing an existing destination. About is available
from Help (or the application menu on macOS).

The View menu includes language, theme, and font-size choices. Language follows
the system by default; English and Simplified Chinese are available. Manual
choices and search fields are saved in `settings.toml` beside the executable.
The settings file also contains the most recent 10 distinct searches. **Search
values, paths, and history can contain sensitive data**; protect or delete this
file as appropriate. If the settings file cannot be loaded, defaults are used,
an error is shown, and the original file is not overwritten during that
session. Settings from the former user-directory location are not migrated
automatically. The executable directory must be writable to save settings.
Dictionary entries and diagnostic details from underlying libraries remain in
their original language.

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
| `-t, --tag` | Numeric Tag: `(GGGG,EEEE)`, `GGGG,EEEE`, or `GGGGEEEE`; private selector: `(GGGG,xxEE)` | All Tags |
| `--private-creator` | Creator for a private `(GGGG,xxEE)` selector | None |
| `-v, --value` | Tag value to search | No value filter |
| `-c, --case-sensitive` | Match values case-sensitively | Off |
| `-w, --whole-word` | Anchor the pattern with `^` and `$` | Off |
| `-j, --threads` | Parallel search threads; `0` selects logical CPU count | `0` |
| `--pattern` | `Normal`, `Wildcard`, or `Regex` (also `0`, `1`, `2`) | `Normal` |
| `-l, --lookup` | List a dictionary (`DICT`, `PRIVATE`, or `UID`) instead of searching; `0` and `1` also select `DICT` and `UID` | None |
| `-h, --help` | Show usage | |
| `-V, --version` | Show version | |

Pattern and lookup names are case-insensitive. A Tag can be written as
`(0010,0010)`, `0010,0010`, or `00100010`. A private selector such as
`(0011,xx01)` must be paired with `--private-creator ACME`. Unlike the C# CLI's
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

Exit codes: `0` for successful search (including zero matches), lookup, help,
or version; `1` for invalid directories/expressions or file/directory read
errors; `2` for invalid CLI arguments; `130` for cancellation.

## 3. Advanced Usage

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
as `UN` and searched with the existing ASCII fallback; the supplied VR does not
convert binary values or enable private sequence decoding.

## 4. Old C# versions

Download binary:

<https://github.com/celeron533/DicomGrep/releases/tag/v1.6.8>

Source code branch:

<https://github.com/celeron533/DicomGrep/tree/Retired_CSharp>

## 5. Developer Guide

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

`search` blocks until complete. Clone the cancellation token and call `cancel()`
from another thread to stop scanning or prevent additional files from starting.
An in-progress file read/match is allowed to finish, as in the C# implementation.
Use a fresh token for each new search. A cancelled search retains its partial
matches for a subsequent search within results.

`search_with_events` accepts an `Fn(SearchEvent) + Sync` callback for file
lists, file loads, per-file completion counts, and the final report. Load
callbacks can run concurrently on worker threads; completion callbacks are
serialized. Keep callbacks short and nonblocking. Results and errors are
borrowed during callbacks; clone them when needed beyond the callback. No UI
framework is required.

### Behavior Preserved

- Collect candidate filenames first, optionally including subdirectories.
- Match a single filename glob (`*.dcm` by default); matching is
  case-insensitive on Windows. Directory symlinks are not followed.
- Parallel file search: `search_threads = 0` uses logical CPU parallelism.
- Exact SOP Class UID and Tag filters, combined with value matching using AND.
- A blank SOP filter is ignored. As in C#, a missing Dataset SOP Class UID does
  not trigger rejection by the SOP filter.
- Search both file meta information and the Dataset, recursively entering SQ
  items even when the parent sequence Tag does not match the requested Tag.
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
- Bad files and inaccessible paths appear in `SearchReport.issues` without
  aborting other files. Matching filenames are retained by the service for
  `search_in_results`; complete results are owned by the returned report.

### Explicit Compatibility Limits

- Rust's `regex` syntax does not support .NET look-around or backreferences.
  Invalid/unsupported expressions return `SearchError` before searching.
- Search criteria support numeric Tags and private-creator-relative Tags; the
  C# custom XML dictionaries are not implemented in this port.
- The result `buffer` contains the decoded primitive's bytes from DICOM-rs:
  text is UTF-8 and binary numbers use native byte order. It is not guaranteed
  to be the original on-disk byte sequence or original character encoding.
- The straightforward reader currently loads the complete file into memory,
  including pixel data, without decoding pixels. It does not reproduce
  fo-dicom's lazy large-value loading. No streaming/performance work is
  included.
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
- `src/main.rs`: C# CLI search arguments and command dispatch.
- `src-tauri/`: independent Tauri desktop executable and configuration.
- `ui/`: Vue desktop interface.
- `src/dictionary.rs`: custom Tag dictionaries, templates, and lookup.
- `src/lookup.rs`: offline CLI dictionary listing.
- `data/*.csv`: generated standard dictionary records.
- `data/metadata.json`: dictionary edition, generation time, and XML source.
- `scripts/update-dictionaries.mjs`: reproducible dictionary data generation.
- `tests/search.rs`: synthetic DICOM fixtures and end-to-end search tests.
- `examples/search.rs`: minimal library invocation separate from the CLI.

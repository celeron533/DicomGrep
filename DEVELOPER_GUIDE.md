# Developer Guide

## Build and Test

Run from the repository root with a stable Rust toolchain supporting edition
2024:

```powershell
cargo test
cargo run --example search -- 'C:\DICOM' 'Smith'
```

The example recursively searches `*.dcm` files for Patient Name values
containing `Smith`, ignoring case. Omit the text to search for nonempty Patient
Name values.

## CLI Development

Build the release CLI with `cargo build --release --bin dicom-grep`. The
executable is `target/release/dicom-grep.exe` on Windows and
`target/release/dicom-grep` on Linux/macOS. It can be run directly without
Cargo.

## Desktop GUI Development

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

## Updating the Project Version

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

## Regenerating Dictionary Data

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

## GitHub Actions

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

## Library Usage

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

### Multi-Tag Expression Search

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

## Behavior Preserved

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

## Explicit Compatibility Limits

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

## Source Mapping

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

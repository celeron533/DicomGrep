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

For build, test, and development instructions, see the
[Developer Guide](DEVELOPER_GUIDE.md).

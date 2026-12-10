use dicom_core::Tag;
use serde::Serialize;
use std::{
    collections::{HashMap, HashSet},
    fs,
    io::{self, Write},
    path::Path,
};

const PUBLIC_FILE: &str = "DICOM Dictionary.csv";
const PRIVATE_FILE: &str = "Private Dictionary.csv";
const PUBLIC_TEMPLATE: &str = "Tag,Name,Keyword,VR,VM,IsRetired\r\n\"(0010,0010)\",\"Patient's Name\",PatientName,PN,1,false\r\n";
const PRIVATE_TEMPLATE: &str = "PrivateCreator,Tag,Name,Keyword,VR,VM,IsRetired\r\nACME,\"(0011,xx01)\",Example Private Tag,ExamplePrivateTag,LO,1,false\r\n";

#[derive(Clone, Debug, Serialize)]
pub struct TagEntry {
    #[serde(rename = "Tag")]
    pub tag: String,
    #[serde(rename = "Name")]
    pub name: String,
    #[serde(rename = "Keyword")]
    pub keyword: String,
    #[serde(rename = "VR")]
    pub vr: String,
    #[serde(rename = "VM")]
    pub vm: String,
    #[serde(rename = "IsRetired")]
    pub retired: bool,
    #[serde(rename = "PrivateCreator", skip_serializing_if = "Option::is_none")]
    pub private_creator: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct TagPattern {
    value: u32,
    mask: u32,
}

impl TagPattern {
    fn parse(text: &str) -> Result<Self, String> {
        let text = text.trim();
        let text = if let Some(inner) = text.strip_prefix('(').and_then(|s| s.strip_suffix(')')) {
            inner
        } else {
            text
        };
        let (group, element) = text
            .split_once(',')
            .ok_or("Tag must have format (GGGG,EEEE)")?;
        if group.len() != 4 || element.len() != 4 || !group.is_ascii() || !element.is_ascii() {
            return Err("Tag must contain four hexadecimal digits per component".into());
        }
        let mut value = 0;
        let mut mask = 0;
        for ch in group.bytes().chain(element.bytes()) {
            value <<= 4;
            mask <<= 4;
            if ch != b'x' && ch != b'X' {
                value |= (ch as char).to_digit(16).ok_or("Invalid Tag digit")?;
                mask |= 0xf;
            }
        }
        Ok(Self { value, mask })
    }

    fn matches(self, tag: Tag) -> bool {
        let value = (u32::from(tag.group()) << 16) | u32::from(tag.element());
        value & self.mask == self.value
    }

    fn overlaps(self, other: Self) -> bool {
        (self.value ^ other.value) & self.mask & other.mask == 0
    }

    fn specificity(self) -> u32 {
        self.mask.count_ones()
    }
}

#[derive(Clone, Debug)]
struct IndexedEntry {
    pattern: TagPattern,
    entry: TagEntry,
}

#[derive(Clone, Debug)]
pub struct Dictionary {
    standard: Vec<IndexedEntry>,
    public: Vec<IndexedEntry>,
    private: Vec<IndexedEntry>,
    standard_exact: HashMap<Tag, usize>,
    standard_ranges: Vec<usize>,
    public_exact: HashMap<Tag, usize>,
    public_ranges: Vec<usize>,
    public_patterns: HashSet<TagPattern>,
    private_index: HashMap<String, HashMap<Tag, usize>>,
}

pub struct DictionaryLoad {
    pub dictionary: Dictionary,
    pub warnings: Vec<String>,
}

impl Dictionary {
    pub fn load_for_current_exe() -> Result<DictionaryLoad, String> {
        match std::env::current_exe() {
            Ok(path) => match path.parent() {
                Some(dir) => Self::load_from_dir(dir),
                None => {
                    Self::built_in_with_warning("Executable path has no parent directory".into())
                }
            },
            Err(error) => {
                Self::built_in_with_warning(format!("Could not determine executable path: {error}"))
            }
        }
    }

    fn built_in_with_warning(warning: String) -> Result<DictionaryLoad, String> {
        Ok(DictionaryLoad {
            dictionary: Self::built_in()?,
            warnings: vec![warning],
        })
    }

    pub fn load_from_dir(dir: &Path) -> Result<DictionaryLoad, String> {
        let mut dictionary = Self::built_in()?;
        let mut warnings = Vec::new();
        for (name, template, is_private) in [
            (PUBLIC_FILE, PUBLIC_TEMPLATE, false),
            (PRIVATE_FILE, PRIVATE_TEMPLATE, true),
        ] {
            let path = dir.join(name);
            let result = create_template(&path, template).and_then(|()| {
                let file = fs::File::open(&path).map_err(|e| e.to_string())?;
                read_entries(file, is_private, true)
            });
            match result {
                Ok(entries) if is_private => dictionary.set_private(entries),
                Ok(entries) => dictionary.set_public(entries),
                Err(error) => warnings.push(format!("{}: {error}", path.display())),
            }
        }
        Ok(DictionaryLoad {
            dictionary,
            warnings,
        })
    }

    pub fn built_in() -> Result<Self, String> {
        let standard = read_entries(include_bytes!("../data/tags.csv").as_slice(), false, false)
            .map_err(|e| format!("Could not load built-in Tag dictionary: {e}"))?;
        let mut standard_exact = HashMap::new();
        let mut standard_ranges = Vec::new();
        for (index, item) in standard.iter().enumerate() {
            if item.pattern.mask == u32::MAX {
                let tag = Tag((item.pattern.value >> 16) as u16, item.pattern.value as u16);
                standard_exact.entry(tag).or_insert(index);
            } else {
                standard_ranges.push(index);
            }
        }
        Ok(Self {
            standard,
            public: Vec::new(),
            private: Vec::new(),
            standard_exact,
            standard_ranges,
            public_exact: HashMap::new(),
            public_ranges: Vec::new(),
            public_patterns: HashSet::new(),
            private_index: HashMap::new(),
        })
    }

    fn set_public(&mut self, entries: Vec<IndexedEntry>) {
        self.public_exact.clear();
        self.public_ranges.clear();
        self.public_patterns.clear();
        for (index, item) in entries.iter().enumerate() {
            self.public_patterns.insert(item.pattern);
            if item.pattern.mask == u32::MAX {
                let tag = Tag((item.pattern.value >> 16) as u16, item.pattern.value as u16);
                self.public_exact.insert(tag, index);
            } else {
                self.public_ranges.push(index);
            }
        }
        self.public = entries;
    }

    fn set_private(&mut self, entries: Vec<IndexedEntry>) {
        self.private_index.clear();
        for (index, item) in entries.iter().enumerate() {
            let creator = item
                .entry
                .private_creator
                .as_ref()
                .expect("validated private entry has a creator");
            let tag = Tag((item.pattern.value >> 16) as u16, item.pattern.value as u16);
            self.private_index
                .entry(creator.clone())
                .or_default()
                .insert(tag, index);
        }
        self.private = entries;
    }

    pub fn public_entries(&self) -> Vec<TagEntry> {
        let mut entries: Vec<_> = self
            .standard
            .iter()
            .filter(|item| !self.public_patterns.contains(&item.pattern))
            .map(|item| item.entry.clone())
            .collect();
        entries.extend(self.public.iter().map(|item| item.entry.clone()));
        entries
    }

    pub fn private_entries(&self) -> Vec<TagEntry> {
        self.private.iter().map(|item| item.entry.clone()).collect()
    }

    pub fn find(&self, tag: Tag, creator: Option<&str>) -> Option<&TagEntry> {
        if tag.group() % 2 == 1 && tag.element() >= 0x1000 {
            let creator = creator?;
            let relative = Tag(tag.group(), tag.element() & 0x00ff);
            let index = self.private_index.get(creator)?.get(&relative)?;
            return Some(&self.private[*index].entry);
        }
        if tag.group() % 2 == 0 {
            if let Some(index) = self.public_exact.get(&tag) {
                return Some(&self.public[*index].entry);
            }
            if let Some(entry) = self
                .public_ranges
                .iter()
                .map(|index| &self.public[*index])
                .filter(|item| item.pattern.matches(tag))
                .max_by_key(|item| item.pattern.specificity())
            {
                return Some(&entry.entry);
            }
        }
        if let Some(index) = self.standard_exact.get(&tag) {
            return Some(&self.standard[*index].entry);
        }
        self.standard_ranges
            .iter()
            .map(|index| &self.standard[*index])
            .filter(|item| item.pattern.matches(tag))
            .max_by_key(|item| item.pattern.specificity())
            .map(|item| &item.entry)
    }
}

fn create_template(path: &Path, template: &str) -> Result<(), String> {
    if path.exists() {
        return Ok(());
    }
    let parent = path.parent().ok_or("Dictionary path has no parent")?;
    let mut temporary = tempfile::NamedTempFile::new_in(parent).map_err(|e| e.to_string())?;
    temporary
        .write_all(template.as_bytes())
        .map_err(|e| e.to_string())?;
    match temporary.persist_noclobber(path) {
        Ok(_) => Ok(()),
        Err(error) if error.error.kind() == io::ErrorKind::AlreadyExists => Ok(()),
        Err(error) => Err(error.error.to_string()),
    }
}

fn read_entries(
    reader: impl io::Read,
    private: bool,
    validate: bool,
) -> Result<Vec<IndexedEntry>, String> {
    let mut csv = csv::Reader::from_reader(reader);
    let expected: &[&str] = if private {
        &[
            "PrivateCreator",
            "Tag",
            "Name",
            "Keyword",
            "VR",
            "VM",
            "IsRetired",
        ]
    } else {
        &["Tag", "Name", "Keyword", "VR", "VM", "IsRetired"]
    };
    let headers = csv.headers().map_err(|e| e.to_string())?;
    if !headers.iter().eq(expected.iter().copied()) {
        return Err(format!("Expected CSV header: {}", expected.join(",")));
    }
    let mut entries: Vec<IndexedEntry> = Vec::new();
    let mut seen = HashSet::new();
    for (index, row) in csv.records().enumerate() {
        let row = row.map_err(|e| e.to_string())?;
        let line = row.position().map_or(index as u64 + 2, |p| p.line());
        let error = |message: &str| format!("line {line}: {message}");
        let offset = usize::from(private);
        let pattern = TagPattern::parse(&row[offset]).map_err(|e| error(&e))?;
        let creator = private.then(|| row[0].trim_end_matches([' ', '\0']).to_owned());
        if validate {
            if private {
                if creator.as_deref().is_none_or(str::is_empty) {
                    return Err(error("PrivateCreator must not be empty"));
                }
                if pattern.mask != 0xffff00ff || (pattern.value >> 16) & 1 == 0 {
                    return Err(error("Private Tag must use an odd group and (GGGG,xxEE)"));
                }
            } else if (pattern.value >> 16) & 1 != 0 {
                return Err(error("Public Tag must have an even group"));
            }
            if row[offset + 1].trim().is_empty() || row[offset + 2].trim().is_empty() {
                return Err(error("Name and Keyword must not be empty"));
            }
            if !valid_vr(&row[offset + 3]) || !valid_vm(&row[offset + 4]) {
                return Err(error("Invalid VR or VM"));
            }
            if !seen.insert((creator.clone(), pattern))
                || (!private
                    && pattern.mask != u32::MAX
                    && entries.iter().any(|existing| {
                        existing.pattern.mask != u32::MAX
                            && existing.pattern.specificity() == pattern.specificity()
                            && existing.pattern.overlaps(pattern)
                    }))
            {
                return Err(error("Duplicate or ambiguous overlapping Tag"));
            }
        }
        let retired = row[offset + 5]
            .parse::<bool>()
            .map_err(|_| error("IsRetired must be true or false"))?;
        entries.push(IndexedEntry {
            pattern,
            entry: TagEntry {
                tag: row[offset].to_owned(),
                name: row[offset + 1].to_owned(),
                keyword: row[offset + 2].to_owned(),
                vr: row[offset + 3].to_owned(),
                vm: row[offset + 4].to_owned(),
                retired,
                private_creator: creator,
            },
        });
    }
    Ok(entries)
}

fn valid_vr(value: &str) -> bool {
    const VRS: &[&str] = &[
        "AE", "AS", "AT", "CS", "DA", "DS", "DT", "FD", "FL", "IS", "LO", "LT", "OB", "OD", "OF",
        "OL", "OV", "OW", "PN", "SH", "SL", "SQ", "SS", "ST", "SV", "TM", "UC", "UI", "UL", "UN",
        "UR", "US", "UT", "UV",
    ];
    value == "See Note" || value.split(" or ").all(|vr| VRS.contains(&vr))
}

fn valid_vm(value: &str) -> bool {
    value.split(" or ").all(|part| {
        if let Some((lower, upper)) = part.split_once('-') {
            let Ok(lower) = lower.parse::<u32>() else {
                return false;
            };
            lower > 0
                && (upper == "n"
                    || upper
                        .strip_suffix('n')
                        .unwrap_or(upper)
                        .parse::<u32>()
                        .is_ok_and(|n| n >= lower))
        } else {
            part.parse::<u32>().is_ok_and(|n| n > 0)
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn templates_are_created_once_and_examples_are_loaded() {
        let dir = tempfile::tempdir().unwrap();
        let first = Dictionary::load_from_dir(dir.path()).unwrap();
        assert!(first.warnings.is_empty());
        assert_eq!(
            first
                .dictionary
                .find(Tag(0x0010, 0x0010), None)
                .unwrap()
                .keyword,
            "PatientName"
        );
        assert_eq!(
            first
                .dictionary
                .find(Tag(0x0011, 0x1201), Some("ACME"))
                .unwrap()
                .keyword,
            "ExamplePrivateTag"
        );
        assert!(
            first
                .dictionary
                .find(Tag(0x0011, 0x1201), Some("OTHER"))
                .is_none()
        );
        let path = dir.path().join(PUBLIC_FILE);
        let edited = PUBLIC_TEMPLATE.replace("Patient's Name", "Custom Name");
        fs::write(&path, &edited).unwrap();
        fs::remove_file(dir.path().join(PRIVATE_FILE)).unwrap();
        let second = Dictionary::load_from_dir(dir.path()).unwrap();
        assert!(second.warnings.is_empty());
        assert_eq!(fs::read_to_string(path).unwrap(), edited);
        assert_eq!(
            second
                .dictionary
                .find(Tag(0x0010, 0x0010), None)
                .unwrap()
                .name,
            "Custom Name"
        );
        assert!(dir.path().join(PRIVATE_FILE).exists());
    }

    #[test]
    fn custom_ranges_and_private_creator_are_resolved_without_changing_builtins() {
        let dir = tempfile::tempdir().unwrap();
        Dictionary::load_from_dir(dir.path()).unwrap();
        fs::write(dir.path().join(PUBLIC_FILE),
            "Tag,Name,Keyword,VR,VM,IsRetired\n\"(60xx,3000)\",Range,Range,OB or OW,1,false\n\"(6002,3000)\",Exact,Exact,OW,1,true\n").unwrap();
        fs::write(dir.path().join(PRIVATE_FILE),
            "PrivateCreator,Tag,Name,Keyword,VR,VM,IsRetired\nACME,\"(0011,xx01)\",\"Name, quoted\",First,LO,1,false\nOTHER,\"(0011,xx01)\",Other,Other,US,1,false\n").unwrap();
        let loaded = Dictionary::load_from_dir(dir.path()).unwrap();
        assert!(loaded.warnings.is_empty(), "{:?}", loaded.warnings);
        let dict = loaded.dictionary;
        assert_eq!(dict.find(Tag(0x6002, 0x3000), None).unwrap().name, "Exact");
        assert_eq!(dict.find(Tag(0x6004, 0x3000), None).unwrap().name, "Range");
        assert_eq!(
            dict.find(Tag(0x0011, 0x1101), Some("ACME")).unwrap().name,
            "Name, quoted"
        );
        assert_eq!(
            dict.find(Tag(0x0011, 0x1001), Some("OTHER")).unwrap().name,
            "Other"
        );
        assert_eq!(
            dict.find(Tag(0x0010, 0x0010), None).unwrap().keyword,
            "PatientName"
        );
    }

    #[test]
    fn indexed_custom_lookups_preserve_precedence_and_dictionary_listing() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(
            dir.path().join(PUBLIC_FILE),
            "Tag,Name,Keyword,VR,VM,IsRetired\n\
             \"(60xx,3000)\",Wide,Wide,OW,1,false\n\
             \"(600x,3000)\",Narrow,Narrow,OW,1,false\n\
             \"(6002,3000)\",Exact,Exact,OW,1,false\n\
             \"(0010,0010)\",Custom Patient,CustomPatient,PN,1,false\n",
        )
        .unwrap();
        fs::write(
            dir.path().join(PRIVATE_FILE),
            "PrivateCreator,Tag,Name,Keyword,VR,VM,IsRetired\n\
             ACME,\"(0011,xx01)\",First,First,LO,1,false\n\
             ACME,\"(0011,xx02)\",Second,Second,LO,1,false\n\
             OTHER,\"(0011,xx01)\",Other,Other,LO,1,false\n\
             ACME,\"(0013,xx01)\",Different Group,DifferentGroup,LO,1,false\n",
        )
        .unwrap();
        let loaded = Dictionary::load_from_dir(dir.path()).unwrap();
        assert!(loaded.warnings.is_empty(), "{:?}", loaded.warnings);
        let dict = loaded.dictionary;
        for (tag, name) in [
            (Tag(0x6002, 0x3000), "Exact"),
            (Tag(0x6004, 0x3000), "Narrow"),
            (Tag(0x6010, 0x3000), "Wide"),
            (Tag(0x0010, 0x0010), "Custom Patient"),
        ] {
            assert_eq!(dict.find(tag, None).unwrap().name, name);
        }
        for (tag, creator, name) in [
            (Tag(0x0011, 0x1001), "ACME", "First"),
            (Tag(0x0011, 0x2201), "ACME", "First"),
            (Tag(0x0011, 0x1002), "ACME", "Second"),
            (Tag(0x0011, 0x1001), "OTHER", "Other"),
            (Tag(0x0013, 0x1001), "ACME", "Different Group"),
        ] {
            assert_eq!(dict.find(tag, Some(creator)).unwrap().name, name);
        }
        assert!(dict.find(Tag(0x0011, 0x1001), None).is_none());
        assert!(dict.find(Tag(0x0011, 0x1001), Some("acme")).is_none());
        assert!(dict.find(Tag(0x0011, 0x1003), Some("ACME")).is_none());
        let entries = dict.public_entries();
        let patient: Vec<_> = entries
            .iter()
            .filter(|entry| entry.tag == "(0010,0010)")
            .collect();
        assert_eq!(patient.len(), 1);
        assert_eq!(patient[0].name, "Custom Patient");
        assert_eq!(dict.private_entries().len(), 4);
    }

    #[test]
    fn invalid_file_falls_back_independently_and_reports_line() {
        let dir = tempfile::tempdir().unwrap();
        Dictionary::load_from_dir(dir.path()).unwrap();
        fs::write(dir.path().join(PUBLIC_FILE),
            "Tag,Name,Keyword,VR,VM,IsRetired\n\"(0010,0010)\",Changed,Changed,PN,1,false\n\"(0010,0010)\",Duplicate,Duplicate,PN,1,false\n").unwrap();
        let loaded = Dictionary::load_from_dir(dir.path()).unwrap();
        assert_eq!(loaded.warnings.len(), 1);
        assert!(loaded.warnings[0].contains(PUBLIC_FILE));
        assert!(loaded.warnings[0].contains("line 3"));
        assert_eq!(
            loaded
                .dictionary
                .find(Tag(0x0010, 0x0010), None)
                .unwrap()
                .keyword,
            "PatientName"
        );
        assert_eq!(
            loaded
                .dictionary
                .find(Tag(0x0011, 0x1001), Some("ACME"))
                .unwrap()
                .keyword,
            "ExamplePrivateTag"
        );
    }

    #[test]
    fn missing_directory_and_bad_private_definition_are_reported() {
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("missing");
        let loaded = Dictionary::load_from_dir(&missing).unwrap();
        assert_eq!(loaded.warnings.len(), 2);
        assert!(loaded.dictionary.find(Tag(0x0010, 0x0010), None).is_some());

        fs::write(dir.path().join(PRIVATE_FILE),
            "PrivateCreator,Tag,Name,Keyword,VR,VM,IsRetired\nACME,\"(0010,xx01)\",Bad,Bad,LO,1,false\n").unwrap();
        let loaded = Dictionary::load_from_dir(dir.path()).unwrap();
        assert_eq!(loaded.warnings.len(), 1);
        assert!(loaded.warnings[0].contains(PRIVATE_FILE));
        assert!(loaded.dictionary.private_entries().is_empty());
    }

    #[test]
    fn ambiguous_custom_ranges_are_rejected() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join(PUBLIC_FILE),
            "Tag,Name,Keyword,VR,VM,IsRetired\n\"(60xx,3000)\",One,One,OW,1,false\n\"(600x,3x00)\",Two,Two,OW,1,false\n").unwrap();
        let loaded = Dictionary::load_from_dir(dir.path()).unwrap();
        assert_eq!(loaded.warnings.len(), 1);
        assert!(loaded.warnings[0].contains("ambiguous"));
    }

    #[test]
    fn malformed_fields_are_rejected_without_partially_loading_a_file() {
        let dir = tempfile::tempdir().unwrap();
        let header = "PrivateCreator,Tag,Name,Keyword,VR,VM,IsRetired\n";
        for row in [
            "ACME,\"(0011,1001)\",Name,Keyword,LO,1,false\n",
            ",\"(0011,xx01)\",Name,Keyword,LO,1,false\n",
            "ACME,\"(0011,xx01)\",Name,Keyword,INVALID,1,false\n",
            "ACME,\"(0011,xx01)\",Name,Keyword,LO,2-1,false\n",
            "ACME,\"(0011,xx01)\",Name,Keyword,LO,1,maybe\n",
        ] {
            fs::write(dir.path().join(PRIVATE_FILE), format!("{header}{row}")).unwrap();
            let loaded = Dictionary::load_from_dir(dir.path()).unwrap();
            assert_eq!(loaded.warnings.len(), 1, "{row}");
            assert!(loaded.warnings[0].contains("line 2"), "{row}");
            assert!(loaded.dictionary.private_entries().is_empty());
        }
    }

    #[test]
    fn simultaneous_first_start_never_reads_partial_templates() {
        use std::sync::{Arc, Barrier};
        let dir = tempfile::tempdir().unwrap();
        let barrier = Arc::new(Barrier::new(4));
        std::thread::scope(|scope| {
            for _ in 0..4 {
                let barrier = Arc::clone(&barrier);
                let path = dir.path();
                scope.spawn(move || {
                    barrier.wait();
                    let loaded = Dictionary::load_from_dir(path).unwrap();
                    assert!(loaded.warnings.is_empty(), "{:?}", loaded.warnings);
                    assert_eq!(loaded.dictionary.private_entries().len(), 1);
                });
            }
        });
        assert_eq!(
            fs::read_to_string(dir.path().join(PUBLIC_FILE)).unwrap(),
            PUBLIC_TEMPLATE
        );
        assert_eq!(
            fs::read_to_string(dir.path().join(PRIVATE_FILE)).unwrap(),
            PRIVATE_TEMPLATE
        );
    }
}

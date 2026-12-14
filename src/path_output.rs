use std::{
    collections::HashSet,
    io,
    path::{Path, PathBuf},
};

/// Resolves search results against the search directory as it was at search start.
#[derive(Clone, Debug)]
pub struct PathOutputRoot {
    original: PathBuf,
    absolute: PathBuf,
}

impl PathOutputRoot {
    pub fn new(root: &Path) -> io::Result<Self> {
        Ok(Self {
            original: root.to_path_buf(),
            absolute: std::path::absolute(root)?,
        })
    }

    /// Returns unique UTF-8 absolute paths suitable for newline-delimited output.
    pub fn format_paths(&self, paths: &[PathBuf]) -> Result<Vec<String>, String> {
        let mut seen = HashSet::new();
        let mut formatted = Vec::new();
        for path in paths {
            let relative = path.strip_prefix(&self.original).map_err(|_| {
                format!(
                    "Search result is outside its search directory: {}",
                    path.display()
                )
            })?;
            let absolute = self.absolute.join(relative);
            if !seen.insert(absolute.clone()) {
                continue;
            }
            let text = absolute
                .to_str()
                .ok_or_else(|| format!("Path is not valid UTF-8: {}", absolute.display()))?;
            if text.contains(['\r', '\n']) {
                return Err(format!("Path contains a newline: {}", absolute.display()));
            }
            formatted.push(text.to_owned());
        }
        Ok(formatted)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_absolute_unique_paths_without_reading_files() {
        let root = PathOutputRoot::new(Path::new(".")).unwrap();
        let paths = [
            PathBuf::from(".").join("missing.dcm"),
            PathBuf::from(".").join("missing.dcm"),
            PathBuf::from(".").join("other.dcm"),
        ];
        let output = root.format_paths(&paths).unwrap();
        assert_eq!(output.len(), 2);
        assert!(output.iter().all(|path| Path::new(path).is_absolute()));
        assert!(output[0].ends_with("missing.dcm"));
        assert!(root.format_paths(&[PathBuf::from("outside.dcm")]).is_err());
    }

    #[test]
    fn rejects_newlines() {
        let root = PathOutputRoot::new(Path::new(".")).unwrap();
        for name in ["line\nbreak.dcm", "line\rbreak.dcm"] {
            assert!(root.format_paths(&[PathBuf::from(".").join(name)]).is_err());
        }
    }

    #[cfg(unix)]
    #[test]
    fn rejects_non_utf8_paths() {
        use std::{ffi::OsString, os::unix::ffi::OsStringExt};
        let root = PathOutputRoot::new(Path::new(".")).unwrap();
        let name = OsString::from_vec(vec![0xff]);
        assert!(root.format_paths(&[PathBuf::from(".").join(name)]).is_err());
    }
}

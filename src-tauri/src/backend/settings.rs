use super::{Backend, Settings, lock};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
};
use tauri::State;

fn settings_path() -> Result<PathBuf, String> {
    #[cfg(debug_assertions)]
    if let Some(path) = std::env::var_os("DICOM_GREP_TEST_SETTINGS_PATH") {
        return Ok(PathBuf::from(path));
    }
    executable_settings_path()
}

fn executable_settings_path() -> Result<PathBuf, String> {
    let executable =
        std::env::current_exe().map_err(|e| format!("Could not determine executable path: {e}"))?;
    let directory = executable
        .parent()
        .ok_or("Executable path has no parent directory")?;
    Ok(directory.join("settings.toml"))
}

fn read_settings(path: &Path) -> Result<Settings, String> {
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Settings::default()),
        Err(e) => return Err(format!("Could not read settings: {e}")),
    };
    toml::from_str(&text).map_err(|e| format!("Could not parse settings: {e}"))
}

fn write_settings(path: &Path, settings: &Settings) -> Result<(), String> {
    let text = toml::to_string_pretty(settings)
        .map_err(|e| format!("Could not serialize settings: {e}"))?;
    let parent = path.parent().ok_or("Settings path has no parent")?;
    fs::create_dir_all(parent).map_err(|e| format!("Could not create settings directory: {e}"))?;
    let mut temporary = tempfile::NamedTempFile::new_in(parent)
        .map_err(|e| format!("Could not save settings: {e}"))?;
    temporary
        .write_all(text.as_bytes())
        .map_err(|e| format!("Could not save settings: {e}"))?;
    temporary
        .persist(path)
        .map_err(|e| format!("Could not save settings: {e}"))?;
    Ok(())
}

#[tauri::command]
pub fn load_settings(state: State<'_, Backend>) -> Result<Settings, String> {
    let _guard = lock(&state.settings_lock)?;
    let mut settings = read_settings(&settings_path()?)?;
    if settings.search_path.is_empty() {
        settings.search_path = ".".into();
    }
    if settings.file_types.is_empty() {
        settings.file_types = "*.dcm".into();
    }
    if settings.pattern.is_empty() {
        settings.pattern = "Normal".into();
    }
    Ok(settings)
}

#[tauri::command]
pub fn save_settings(state: State<'_, Backend>, settings: Settings) -> Result<(), String> {
    let _guard = lock(&state.settings_lock)?;
    write_settings(&settings_path()?, &settings)
}

#[cfg(test)]
mod tests {
    use super::super::{
        FontSize, GroupOperator, LanguagePreference, SearchMode, SearchNode, ThemePreference,
    };
    use super::*;

    #[test]
    fn settings_are_located_next_to_executable() {
        let executable = std::env::current_exe().unwrap();
        assert_eq!(
            executable_settings_path().unwrap(),
            executable.parent().unwrap().join("settings.toml")
        );
    }

    #[test]
    fn settings_read_old_format_and_keep_recent_distinct_searches() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.toml");
        fs::write(&path, "search_path = 'C:\\DICOM'\nfile_types = '*.dcm'\nvalue = 'Smith'\n[[history]]\nvalue = 'previous'\n").unwrap();
        let mut settings = read_settings(&path).unwrap();
        assert_eq!(settings.search_path, "C:\\DICOM");
        assert_eq!(settings.history[0].value, "previous");
        assert_eq!(settings.search_mode, SearchMode::Single);
        assert_eq!(settings.history[0].search_mode, SearchMode::Single);
        assert_eq!(settings.theme, ThemePreference::System);
        assert_eq!(settings.language, LanguagePreference::System);
        assert_eq!(settings.font_size, FontSize::Default);
        for i in 0..12 {
            settings.value = format!("{i}");
            settings.remember();
        }
        settings.remember();
        assert_eq!(settings.history.len(), 10);
        assert_eq!(settings.history[0].value, "11");
        assert_eq!(settings.history[1].value, "10");
        write_settings(&path, &settings).unwrap();
        assert_eq!(read_settings(&path).unwrap().history[0].value, "11");
        for theme in [
            ThemePreference::System,
            ThemePreference::Light,
            ThemePreference::Dark,
            ThemePreference::HighContrast,
        ] {
            settings.theme = theme;
            write_settings(&path, &settings).unwrap();
            assert_eq!(read_settings(&path).unwrap().theme, theme);
        }
        assert!(
            fs::read_to_string(&path)
                .unwrap()
                .contains("theme = \"high-contrast\"")
        );
        for language in [
            LanguagePreference::System,
            LanguagePreference::English,
            LanguagePreference::SimplifiedChinese,
        ] {
            settings.language = language;
            write_settings(&path, &settings).unwrap();
            assert_eq!(read_settings(&path).unwrap().language, language);
        }
        for (font_size, expected) in [
            (FontSize::Small, "small"),
            (FontSize::Default, "default"),
            (FontSize::Large, "large"),
            (FontSize::ExtraLarge, "extra-large"),
        ] {
            settings.font_size = font_size;
            write_settings(&path, &settings).unwrap();
            assert!(
                fs::read_to_string(&path)
                    .unwrap()
                    .contains(&format!("font_size = \"{expected}\""))
            );
            assert_eq!(read_settings(&path).unwrap().font_size, font_size);
        }
        fs::write(&path, "font_size = 'medium'").unwrap();
        assert!(read_settings(&path).unwrap_err().contains("parse"));
        fs::write(&path, "font_size = 'unknown'").unwrap();
        assert!(read_settings(&path).unwrap_err().contains("parse"));
        fs::write(&path, "language = 'unknown'").unwrap();
        assert!(read_settings(&path).unwrap_err().contains("parse"));
        fs::write(&path, "theme = 'unknown'").unwrap();
        assert!(read_settings(&path).unwrap_err().contains("parse"));
        fs::write(&path, "broken = [").unwrap();
        assert!(read_settings(&path).unwrap_err().contains("parse"));
    }

    #[test]
    fn settings_round_trip_nested_expressions_and_keep_history_distinct() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.toml");
        let mut settings = Settings {
            search_mode: SearchMode::Multiple,
            search_expression_initialized: true,
            search_expression: SearchNode::Group {
                operator: GroupOperator::And,
                children: vec![
                    SearchNode::Condition {
                        tag: "(0010,0010)".into(),
                        private_creator: String::new(),
                        value: "Smith".into(),
                    },
                    SearchNode::Group {
                        operator: GroupOperator::Or,
                        children: vec![
                            SearchNode::Condition {
                                tag: "(0008,0060)".into(),
                                private_creator: String::new(),
                                value: "CT".into(),
                            },
                            SearchNode::Condition {
                                tag: "(0008,0060)".into(),
                                private_creator: String::new(),
                                value: "MR".into(),
                            },
                        ],
                    },
                ],
            },
            ..Default::default()
        };
        settings.remember();
        settings.tag = "(0010,0010)".into();
        settings.value = "stale single-condition input".into();
        settings.remember();
        assert_eq!(settings.history.len(), 1);
        write_settings(&path, &settings).unwrap();
        let loaded = read_settings(&path).unwrap();
        assert_eq!(loaded.search_mode, SearchMode::Multiple);
        assert_eq!(loaded.search_expression, settings.search_expression);
        assert_eq!(loaded.history.len(), 1);
        assert_eq!(loaded.history[0].search_mode, SearchMode::Multiple);
        assert_eq!(
            loaded.history[0].search_expression,
            settings.search_expression
        );
    }
}

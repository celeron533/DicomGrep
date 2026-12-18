#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod backend;

use std::sync::Mutex;
use tauri::{
    Emitter,
    menu::{CheckMenuItem, Menu, MenuItem, PredefinedMenuItem, Submenu},
};

struct ExportMenu {
    details: MenuItem<tauri::Wry>,
    paths: MenuItem<tauri::Wry>,
}
struct ThemeMenu {
    system: CheckMenuItem<tauri::Wry>,
    light: CheckMenuItem<tauri::Wry>,
    dark: CheckMenuItem<tauri::Wry>,
    high_contrast: CheckMenuItem<tauri::Wry>,
}
struct LanguageMenu {
    system: CheckMenuItem<tauri::Wry>,
    english: CheckMenuItem<tauri::Wry>,
    chinese: CheckMenuItem<tauri::Wry>,
}
struct FontSizeMenu {
    submenu: Submenu<tauri::Wry>,
    small: CheckMenuItem<tauri::Wry>,
    default: CheckMenuItem<tauri::Wry>,
    large: CheckMenuItem<tauri::Wry>,
    extra_large: CheckMenuItem<tauri::Wry>,
}
#[derive(Default)]
struct ResultMenu(Mutex<Option<Menu<tauri::Wry>>>);

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct ResultMenuLabels {
    open_file: String,
    open_directory: String,
    copy_name: String,
    copy_path: String,
}

#[derive(serde::Serialize, Clone, Debug, PartialEq, Eq)]
struct ResultMenuAction {
    generation: u64,
    id: usize,
    action: String,
}

fn parse_result_menu_action(id: &str) -> Option<ResultMenuAction> {
    let mut parts = id.strip_prefix("result-")?.splitn(3, '-');
    let generation = parts.next()?.parse().ok()?;
    let id = parts.next()?.parse().ok()?;
    let action = parts.next()?;
    if !matches!(action, "open" | "folder" | "copy_name" | "copy_path") {
        return None;
    }
    Some(ResultMenuAction {
        generation,
        id,
        action: action.into(),
    })
}

struct NativeMenus {
    file: Submenu<tauri::Wry>,
    view: Submenu<tauri::Wry>,
    help: Option<Submenu<tauri::Wry>>,
    theme: Submenu<tauri::Wry>,
    language: Submenu<tauri::Wry>,
    export: MenuItem<tauri::Wry>,
    export_paths: MenuItem<tauri::Wry>,
    exit: MenuItem<tauri::Wry>,
    about: MenuItem<tauri::Wry>,
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct MenuLabels {
    file: String,
    view: String,
    help: String,
    theme: String,
    language: String,
    system: String,
    english: String,
    chinese: String,
    light: String,
    dark: String,
    high_contrast: String,
    font_size: String,
    small: String,
    font_default: String,
    large: String,
    extra_large: String,
    export_results: String,
    export_paths: String,
    exit: String,
    about: String,
}

#[tauri::command]
fn set_menu_language(
    menu: tauri::State<'_, NativeMenus>,
    theme: tauri::State<'_, ThemeMenu>,
    language_menu: tauri::State<'_, LanguageMenu>,
    font_menu: tauri::State<'_, FontSizeMenu>,
    language: backend::LanguagePreference,
    labels: MenuLabels,
) -> Result<(), String> {
    use backend::LanguagePreference;
    menu.file
        .set_text(&labels.file)
        .map_err(|e| e.to_string())?;
    menu.view
        .set_text(&labels.view)
        .map_err(|e| e.to_string())?;
    if let Some(help) = &menu.help {
        help.set_text(&labels.help).map_err(|e| e.to_string())?;
    }
    menu.theme
        .set_text(&labels.theme)
        .map_err(|e| e.to_string())?;
    menu.language
        .set_text(&labels.language)
        .map_err(|e| e.to_string())?;
    menu.export
        .set_text(&labels.export_results)
        .map_err(|e| e.to_string())?;
    menu.export_paths
        .set_text(&labels.export_paths)
        .map_err(|e| e.to_string())?;
    menu.exit
        .set_text(&labels.exit)
        .map_err(|e| e.to_string())?;
    menu.about
        .set_text(&labels.about)
        .map_err(|e| e.to_string())?;
    theme
        .system
        .set_text(&labels.system)
        .map_err(|e| e.to_string())?;
    theme
        .light
        .set_text(&labels.light)
        .map_err(|e| e.to_string())?;
    theme
        .dark
        .set_text(&labels.dark)
        .map_err(|e| e.to_string())?;
    theme
        .high_contrast
        .set_text(&labels.high_contrast)
        .map_err(|e| e.to_string())?;
    language_menu
        .system
        .set_text(&labels.system)
        .map_err(|e| e.to_string())?;
    language_menu
        .english
        .set_text(&labels.english)
        .map_err(|e| e.to_string())?;
    language_menu
        .chinese
        .set_text(&labels.chinese)
        .map_err(|e| e.to_string())?;
    font_menu
        .submenu
        .set_text(&labels.font_size)
        .map_err(|e| e.to_string())?;
    font_menu
        .small
        .set_text(&labels.small)
        .map_err(|e| e.to_string())?;
    font_menu
        .default
        .set_text(&labels.font_default)
        .map_err(|e| e.to_string())?;
    font_menu
        .large
        .set_text(&labels.large)
        .map_err(|e| e.to_string())?;
    font_menu
        .extra_large
        .set_text(&labels.extra_large)
        .map_err(|e| e.to_string())?;
    language_menu
        .system
        .set_checked(language == LanguagePreference::System)
        .map_err(|e| e.to_string())?;
    language_menu
        .english
        .set_checked(language == LanguagePreference::English)
        .map_err(|e| e.to_string())?;
    language_menu
        .chinese
        .set_checked(language == LanguagePreference::SimplifiedChinese)
        .map_err(|e| e.to_string())?;
    menu.language.set_enabled(true).map_err(|e| e.to_string())?;
    Ok(())
}

#[tauri::command]
fn set_font_size(
    menu: tauri::State<'_, FontSizeMenu>,
    font_size: backend::FontSize,
) -> Result<(), String> {
    use backend::FontSize;
    menu.small
        .set_checked(font_size == FontSize::Small)
        .map_err(|e| e.to_string())?;
    menu.default
        .set_checked(font_size == FontSize::Default)
        .map_err(|e| e.to_string())?;
    menu.large
        .set_checked(font_size == FontSize::Large)
        .map_err(|e| e.to_string())?;
    menu.extra_large
        .set_checked(font_size == FontSize::ExtraLarge)
        .map_err(|e| e.to_string())?;
    menu.submenu.set_enabled(true).map_err(|e| e.to_string())?;
    Ok(())
}

#[tauri::command]
fn set_theme(
    window: tauri::WebviewWindow,
    menu: tauri::State<'_, ThemeMenu>,
    theme: backend::ThemePreference,
) -> Result<(), String> {
    use backend::ThemePreference;
    let window_theme = match theme {
        ThemePreference::System => None,
        ThemePreference::Light => Some(tauri::Theme::Light),
        ThemePreference::Dark | ThemePreference::HighContrast => Some(tauri::Theme::Dark),
    };
    window
        .set_theme(window_theme)
        .map_err(|error| error.to_string())?;
    menu.system
        .set_checked(theme == ThemePreference::System)
        .map_err(|error| error.to_string())?;
    menu.light
        .set_checked(theme == ThemePreference::Light)
        .map_err(|error| error.to_string())?;
    menu.dark
        .set_checked(theme == ThemePreference::Dark)
        .map_err(|error| error.to_string())?;
    menu.high_contrast
        .set_checked(theme == ThemePreference::HighContrast)
        .map_err(|error| error.to_string())?;
    Ok(())
}

#[tauri::command]
fn set_export_enabled(menu: tauri::State<'_, ExportMenu>, enabled: bool) -> Result<(), String> {
    menu.details
        .set_enabled(enabled)
        .map_err(|error| error.to_string())?;
    menu.paths
        .set_enabled(enabled)
        .map_err(|error| error.to_string())
}

#[tauri::command]
fn show_result_menu(
    app: tauri::AppHandle,
    window: tauri::WebviewWindow,
    state: tauri::State<'_, ResultMenu>,
    generation: u64,
    id: usize,
    labels: ResultMenuLabels,
    position: Option<tauri::LogicalPosition<f64>>,
) -> Result<(), String> {
    let item = |action: &str, text: &str| {
        MenuItem::with_id(
            &app,
            format!("result-{generation}-{id}-{action}"),
            text,
            true,
            None::<&str>,
        )
        .map_err(|e| e.to_string())
    };
    let open = item("open", &labels.open_file)?;
    let folder = item("folder", &labels.open_directory)?;
    let separator = PredefinedMenuItem::separator(&app).map_err(|e| e.to_string())?;
    let copy_name = item("copy_name", &labels.copy_name)?;
    let copy_path = item("copy_path", &labels.copy_path)?;
    let menu = Menu::with_items(&app, &[&open, &folder, &separator, &copy_name, &copy_path])
        .map_err(|e| e.to_string())?;
    *state.0.lock().map_err(|e| e.to_string())? = Some(menu.clone());
    match position {
        Some(position) => window.popup_menu_at(&menu, position),
        None => window.popup_menu(&menu),
    }
    .map_err(|e| e.to_string())
}

fn main() {
    let dictionary = dicom_grep_core::Dictionary::load_for_current_exe()
        .expect("Could not load built-in DICOM dictionary");
    tauri::Builder::default()
        .plugin(tauri_plugin_clipboard_manager::init())
        .manage(backend::Backend::with_dictionary(dictionary))
        .manage(ResultMenu::default())
        .invoke_handler(tauri::generate_handler![
            backend::settings::load_settings,
            backend::settings::save_settings,
            backend::search::validate_search_regex,
            backend::search::validate_search_expression,
            backend::search::start_search,
            backend::search::cancel_search,
            backend::search::search_snapshot,
            backend::dictionary::inspect_result,
            backend::dictionary::reinterpret_value,
            backend::dictionary::tag_dictionary,
            backend::dictionary::dictionary_warnings,
            backend::dictionary::uid_dictionary,
            backend::system::choose_folder,
            backend::export::export_results,
            backend::export::cancel_export,
            backend::system::project_homepage,
            backend::system::open_project_homepage,
            backend::system::open_release_page,
            backend::system::file_action,
            backend::system::sample_memory,
            backend::system::exit_app,
            set_export_enabled,
            set_theme,
            set_menu_language,
            set_font_size,
            show_result_menu
        ])
        .menu(|app| {
            let export = MenuItem::with_id(app, "export", "Export results", false, None::<&str>)?;
            let export_paths = MenuItem::with_id(
                app,
                "export-paths",
                "Export matching file paths",
                false,
                None::<&str>,
            )?;
            let exit = MenuItem::with_id(app, "exit", "Exit", true, None::<&str>)?;
            let about = MenuItem::with_id(app, "about", "About", true, None::<&str>)?;
            let file = Submenu::with_items(app, "File", true, &[&export, &export_paths, &exit])?;
            let system =
                CheckMenuItem::with_id(app, "theme-system", "System", true, true, None::<&str>)?;
            let light =
                CheckMenuItem::with_id(app, "theme-light", "Light", true, false, None::<&str>)?;
            let dark =
                CheckMenuItem::with_id(app, "theme-dark", "Dark", true, false, None::<&str>)?;
            let high_contrast = CheckMenuItem::with_id(
                app,
                "theme-high-contrast",
                "High contrast",
                true,
                false,
                None::<&str>,
            )?;
            let theme = Submenu::with_items(
                app,
                "Theme",
                true,
                &[&system, &light, &dark, &high_contrast],
            )?;
            let language_system =
                CheckMenuItem::with_id(app, "language-system", "System", true, true, None::<&str>)?;
            let english =
                CheckMenuItem::with_id(app, "language-en", "English", true, false, None::<&str>)?;
            let chinese = CheckMenuItem::with_id(
                app,
                "language-zh-CN",
                "简体中文",
                true,
                false,
                None::<&str>,
            )?;
            let language = Submenu::with_items(
                app,
                "Language",
                false,
                &[&language_system, &english, &chinese],
            )?;
            let small =
                CheckMenuItem::with_id(app, "font-small", "Small", true, false, None::<&str>)?;
            let default =
                CheckMenuItem::with_id(app, "font-default", "Default", true, true, None::<&str>)?;
            let large =
                CheckMenuItem::with_id(app, "font-large", "Large", true, false, None::<&str>)?;
            let extra_large = CheckMenuItem::with_id(
                app,
                "font-extra-large",
                "Extra large",
                true,
                false,
                None::<&str>,
            )?;
            let font_size = Submenu::with_items(
                app,
                "Font size",
                false,
                &[&small, &default, &large, &extra_large],
            )?;
            let view = Submenu::with_items(app, "View", true, &[&theme, &language, &font_size])?;
            use tauri::Manager;
            app.manage(ExportMenu {
                details: export.clone(),
                paths: export_paths.clone(),
            });
            app.manage(ThemeMenu {
                system,
                light,
                dark,
                high_contrast,
            });
            app.manage(LanguageMenu {
                system: language_system,
                english,
                chinese,
            });
            app.manage(FontSizeMenu {
                submenu: font_size,
                small,
                default,
                large,
                extra_large,
            });

            #[cfg(target_os = "macos")]
            let about_menu = Submenu::with_items(app, "DicomGrep", true, &[&about])?;
            #[cfg(target_os = "macos")]
            app.manage(NativeMenus {
                file: file.clone(),
                view: view.clone(),
                help: None,
                theme,
                language,
                export,
                export_paths,
                exit,
                about,
            });
            #[cfg(target_os = "macos")]
            return Menu::with_items(app, &[&about_menu, &file, &view]);

            #[cfg(not(target_os = "macos"))]
            {
                let help = Submenu::with_items(app, "Help", true, &[&about])?;
                app.manage(NativeMenus {
                    file: file.clone(),
                    view: view.clone(),
                    help: Some(help.clone()),
                    theme,
                    language,
                    export,
                    export_paths,
                    exit,
                    about,
                });
                Menu::with_items(app, &[&file, &view, &help])
            }
        })
        .on_menu_event(|app, event| match event.id().as_ref() {
            id if id.starts_with("result-") => {
                if let Some(action) = parse_result_menu_action(id) {
                    if let Err(error) = app.emit("file-action-requested", action) {
                        eprintln!("Failed to send file action menu event: {error}");
                    }
                } else {
                    eprintln!("Invalid result menu event: {id}");
                }
            }
            "font-small" | "font-default" | "font-large" | "font-extra-large" => {
                let font_size = event.id().as_ref().strip_prefix("font-").unwrap();
                if let Err(error) = app.emit("font-size-requested", font_size) {
                    eprintln!("Failed to send font size menu event: {error}");
                }
            }
            "language-system" | "language-en" | "language-zh-CN" => {
                let language = match event.id().as_ref() {
                    "language-en" => "en",
                    "language-zh-CN" => "zh-CN",
                    _ => "system",
                };
                if let Err(error) = app.emit("language-requested", language) {
                    eprintln!("Failed to send language menu event: {error}");
                }
            }
            "theme-system" | "theme-light" | "theme-dark" | "theme-high-contrast" => {
                let theme = match event.id().as_ref() {
                    "theme-light" => "light",
                    "theme-dark" => "dark",
                    "theme-high-contrast" => "high-contrast",
                    _ => "system",
                };
                if let Err(error) = app.emit("theme-requested", theme) {
                    eprintln!("Failed to send theme menu event: {error}");
                }
            }
            "exit" | "about" | "export" | "export-paths" => {
                let name = match event.id().as_ref() {
                    "exit" => "exit-requested",
                    "about" => "open-about",
                    "export-paths" => "export-paths",
                    _ => "export-results",
                };
                if let Err(error) = app.emit(name, ()) {
                    eprintln!("Failed to send menu event: {error}");
                }
            }
            _ => {}
        })
        .run(tauri::generate_context!())
        .expect("failed to run DicomGrep");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn result_menu_actions_keep_their_search_and_file_identity() {
        for action in ["open", "folder", "copy_name", "copy_path"] {
            assert_eq!(
                parse_result_menu_action(&format!("result-42-17-{action}")),
                Some(ResultMenuAction {
                    generation: 42,
                    id: 17,
                    action: action.into()
                })
            );
        }
        for id in [
            "result-42-17-delete",
            "result-42-17-open-extra",
            "result-x-17-open",
            "other-42-17-open",
        ] {
            assert_eq!(parse_result_menu_action(id), None);
        }
    }
}

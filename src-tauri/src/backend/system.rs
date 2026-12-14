use super::{Backend, lock, search::result_target};
use tauri::State;
use tauri_plugin_clipboard_manager::ClipboardExt;

#[tauri::command]
pub async fn choose_folder(directory: String) -> Result<Option<String>, String> {
    Ok(rfd::AsyncFileDialog::new()
        .set_directory(directory)
        .pick_folder()
        .await
        .map(|p| p.path().to_string_lossy().into_owned()))
}

#[tauri::command]
pub fn project_homepage() -> &'static str {
    dicom_grep_core::PROJECT_HOMEPAGE
}

#[tauri::command]
pub fn open_project_homepage() -> Result<(), String> {
    open::that(dicom_grep_core::PROJECT_HOMEPAGE)
        .map_err(|e| format!("Could not open project homepage: {e}"))
}

#[tauri::command]
pub fn open_release_page(tag: String) -> Result<(), String> {
    if !is_valid_release_tag(&tag) {
        return Err("Invalid GitHub release tag".into());
    }
    let url = format!("https://github.com/celeron533/DicomGrep/releases/tag/{tag}");
    open::that(url).map_err(|e| format!("Could not open GitHub release: {e}"))
}

fn is_valid_release_tag(tag: &str) -> bool {
    let version = tag.strip_prefix('v').unwrap_or(tag);
    let (core, prerelease) = version
        .split_once('-')
        .map_or((version, None), |(core, prerelease)| {
            (core, Some(prerelease))
        });
    let mut components = core.split('.');
    let valid_core = (0..3).all(|_| {
        components.next().is_some_and(|component| {
            !component.is_empty()
                && component.bytes().all(|byte| byte.is_ascii_digit())
                && !(component.len() > 1 && component.starts_with('0'))
        })
    }) && components.next().is_none();
    if !valid_core {
        return false;
    }
    let Some(prerelease) = prerelease else {
        return true;
    };
    if prerelease.is_empty() {
        return false;
    }
    prerelease.split('.').all(|identifier| {
        !identifier.is_empty()
            && identifier
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
            && !(identifier.len() > 1
                && identifier.bytes().all(|byte| byte.is_ascii_digit())
                && identifier.starts_with('0'))
    })
}

#[tauri::command]
pub fn file_action(
    app: tauri::AppHandle,
    state: State<'_, Backend>,
    generation: u64,
    id: usize,
    action: String,
) -> Result<(), String> {
    let (path, _, _) = result_target(&state, generation, id)?;
    match action.as_str() {
        "open" => open::that(&path).map_err(|e| format!("Could not open file: {e}")),
        "folder" => open::that(path.parent().ok_or("File has no parent directory")?)
            .map_err(|e| format!("Could not open directory: {e}")),
        "copy_path" => app
            .clipboard()
            .write_text(path.to_string_lossy().into_owned())
            .map_err(|e| format!("Could not copy path: {e}")),
        "copy_name" => app
            .clipboard()
            .write_text(
                path.file_name()
                    .ok_or("File has no name")?
                    .to_string_lossy()
                    .into_owned(),
            )
            .map_err(|e| format!("Could not copy name: {e}")),
        _ => Err("Unknown file action".into()),
    }
}

#[tauri::command]
pub fn sample_memory() -> Result<u64, String> {
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::{
            ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS_EX2},
            Threading::GetCurrentProcess,
        };
        let mut counters = PROCESS_MEMORY_COUNTERS_EX2::default();
        let size = std::mem::size_of::<PROCESS_MEMORY_COUNTERS_EX2>() as u32;
        counters.cb = size;
        // The current-process pseudo handle and the output buffer are valid.
        let success = unsafe {
            K32GetProcessMemoryInfo(
                GetCurrentProcess(),
                (&mut counters as *mut PROCESS_MEMORY_COUNTERS_EX2).cast(),
                size,
            )
        };
        if success == 0 {
            return Err(format!(
                "Could not read process memory: {}",
                std::io::Error::last_os_error()
            ));
        }
        if counters.cb < size || counters.PrivateWorkingSetSize == 0 {
            return Err("Private working set is unavailable".into());
        }
        Ok(counters.PrivateWorkingSetSize as u64)
    }
    #[cfg(not(windows))]
    {
        use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System};
        let pid = Pid::from_u32(std::process::id());
        let mut system = System::new();
        if system.refresh_processes_specifics(
            ProcessesToUpdate::Some(&[pid]),
            true,
            ProcessRefreshKind::nothing().with_memory().without_tasks(),
        ) == 0
        {
            return Err("Could not refresh current process memory".into());
        }
        system
            .process(pid)
            .map(|p| p.memory())
            .filter(|n| *n > 0)
            .ok_or_else(|| "Current process memory is unavailable".into())
    }
}

#[tauri::command]
pub fn exit_app(app: tauri::AppHandle, state: State<'_, Backend>) -> Result<(), String> {
    if let Some(token) = &lock(&state.search)?.cancellation {
        token.cancel();
    }
    app.exit(0);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn release_tag_validation_rejects_non_version_paths() {
        assert!(is_valid_release_tag("v2.0.1"));
        assert!(is_valid_release_tag("v2.1.0-rc.1"));
        assert!(!is_valid_release_tag("../latest"));
        assert!(!is_valid_release_tag("https://example.com/v2.0.1"));
        assert!(!is_valid_release_tag("v2.0"));
        assert!(!is_valid_release_tag("v2.0.1-rc.01"));
    }
}

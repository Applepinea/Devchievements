//! Connect the browser extension that ships with the app to this app.
//!
//! The browser starts the native messaging host itself. It finds it through a per-user
//! registry entry that names a manifest file, and the manifest names the program. This
//! is written on every start, so an update, a moved folder or a deleted file repairs
//! itself. The uninstaller removes the registry entries (installer-hooks.nsh).
//!
//! The host runs from the data directory, like the Git hook helper: a browser keeps it
//! open, and Windows could not replace it inside the install folder during an update.

use std::path::{Path, PathBuf};

use devchievements_git_hooks::browser_event::{EXTENSION_ORIGIN, NATIVE_HOST_NAME};

/// File name of the host program.
const HOST_EXE: &str = "devchievements-native-host.exe";

/// The unpacked extension next to the app, if this build includes it.
pub(crate) fn extension_folder() -> Option<PathBuf> {
    let folder = std::env::current_exe().ok()?.parent()?.join("extension");
    // A Store package can be read by no other program, the browser included.
    (!crate::is_packaged() && folder.join("manifest.json").is_file()).then_some(folder)
}

/// Make the host reachable for the extension.
///
/// Does nothing in a build that does not include the extension.
pub(crate) fn register(data_dir: &Path) -> Result<(), String> {
    if extension_folder().is_none() {
        return Ok(());
    }
    let host = crate::local_helper::ensure_program(data_dir, HOST_EXE)?;
    let manifest = data_dir
        .join("native")
        .join(format!("{NATIVE_HOST_NAME}.json"));
    let text = manifest_for(&host)?;
    if std::fs::read_to_string(&manifest).ok().as_deref() != Some(text.as_str()) {
        crate::files::write_atomic(&manifest, text.as_bytes()).map_err(|e| e.to_string())?;
    }
    point_browsers_at(&manifest)?;
    println!("BROWSER host registered");
    Ok(())
}

fn manifest_for(host: &Path) -> Result<String, String> {
    serde_json::to_string_pretty(&serde_json::json!({
        "name": NATIVE_HOST_NAME,
        "description": "Devchievements native messaging host",
        "path": host,
        "type": "stdio",
        "allowed_origins": [EXTENSION_ORIGIN],
    }))
    .map_err(|e| e.to_string())
}

#[cfg(windows)]
fn point_browsers_at(manifest: &Path) -> Result<(), String> {
    use windows::core::HSTRING;
    use windows::Win32::Foundation::ERROR_SUCCESS;
    use windows::Win32::System::Registry::{RegSetKeyValueW, HKEY_CURRENT_USER, REG_SZ};

    let value: Vec<u16> = manifest
        .to_string_lossy()
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    // Chromium itself and most browsers built on it also look under Chrome's key.
    for browser in [r"Google\Chrome", r"Microsoft\Edge"] {
        let key = format!(r"Software\{browser}\NativeMessagingHosts\{NATIVE_HOST_NAME}");
        // Safety: the strings outlive the call, and the length is that of `value`.
        let status = unsafe {
            RegSetKeyValueW(
                HKEY_CURRENT_USER,
                &HSTRING::from(&key),
                None,
                REG_SZ.0,
                Some(value.as_ptr().cast()),
                (value.len() * 2) as u32,
            )
        };
        if status != ERROR_SUCCESS {
            return Err(format!("cannot write {key}: {status:?}"));
        }
    }
    Ok(())
}

#[cfg(not(windows))]
fn point_browsers_at(_manifest: &Path) -> Result<(), String> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_manifest_names_the_program_and_only_our_extension() {
        let text = manifest_for(Path::new(r"C:\Users\张\bin\host.exe")).expect("manifest");
        let value: serde_json::Value = serde_json::from_str(&text).expect("json");
        assert_eq!(value["path"], r"C:\Users\张\bin\host.exe");
        assert_eq!(value["name"], "com.devchievements.host");
        assert_eq!(
            value["allowed_origins"],
            serde_json::json!(["chrome-extension://gfgbmedanlpminnlbbdefojbgphoekbj/"])
        );
    }
}

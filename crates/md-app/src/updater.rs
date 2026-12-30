#[cfg(windows)]
use std::io::Read;
#[cfg(windows)]
use std::process::Command;
#[cfg(windows)]
use std::thread;
#[cfg(windows)]
use std::time::Duration;
#[cfg(windows)]
use windows_sys::Win32::Foundation::{CloseHandle, WAIT_OBJECT_0};
#[cfg(windows)]
use windows_sys::Win32::System::Threading::{
    OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject,
};

#[cfg(windows)]
const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");
#[cfg(windows)]
const RELEASE_API: &str = "https://api.github.com/repos/NiskiSzymus/mdfast/releases/latest";
#[cfg(windows)]
const INSTALLER_PREFIX: &str = "mdfast-";
#[cfg(windows)]
const INSTALLER_SUFFIX: &str = "-setup-x64.exe";
#[cfg(windows)]
const STARTUP_DELAY: Duration = Duration::from_secs(30);

#[cfg(windows)]
fn main() {
    // ring's provider works for the update client's TLS stack on supported Windows systems.
    #[allow(deprecated)]
    let _ = rustls::crypto::ring::default_provider().install_default();
    let Some(parent_pid) = std::env::args()
        .nth(1)
        .and_then(|value| value.parse::<u32>().ok())
    else {
        return;
    };

    // Keep network work out of the editor's startup path and give the user time to begin working.
    thread::sleep(STARTUP_DELAY);
    if let Err(error) = check_and_stage(parent_pid) {
        eprintln!("mdfast updater: {error}");
    }
}

#[cfg(windows)]
fn check_and_stage(parent_pid: u32) -> Result<(), Box<dyn std::error::Error>> {
    if !automatic_updates_enabled() {
        return Ok(());
    }
    let mut response = ureq::get(RELEASE_API)
        .header("User-Agent", "mdfast-updater")
        .call()?;
    let mut metadata = Vec::new();
    response.body_mut().as_reader().read_to_end(&mut metadata)?;
    let response: serde_json::Value = serde_json::from_slice(&metadata)?;
    let version = response["tag_name"]
        .as_str()
        .unwrap_or_default()
        .trim_start_matches('v');
    if !is_newer(version, CURRENT_VERSION) {
        return Ok(());
    }

    let wanted_asset = format!("{INSTALLER_PREFIX}{version}{INSTALLER_SUFFIX}");
    let url = response["assets"]
        .as_array()
        .and_then(|assets| {
            assets.iter().find_map(|asset| {
                (asset["name"].as_str() == Some(wanted_asset.as_str()))
                    .then(|| asset["browser_download_url"].as_str())
                    .flatten()
            })
        })
        .ok_or("latest Windows installer was not found in the release")?;

    let mut response = ureq::get(url)
        .header("User-Agent", "mdfast-updater")
        .call()?;
    let mut installer = Vec::new();
    response
        .body_mut()
        .as_reader()
        .read_to_end(&mut installer)?;
    if installer.is_empty() {
        return Err("downloaded installer was empty".into());
    }

    let path = std::env::temp_dir().join(format!("mdfast-update-{version}.exe"));
    std::fs::write(&path, installer)?;
    wait_for_parent(parent_pid)?;
    if !automatic_updates_enabled() {
        let _ = std::fs::remove_file(path);
        return Ok(());
    }

    let status = Command::new(&path)
        .args(["/VERYSILENT", "/SUPPRESSMSGBOXES", "/NORESTART"])
        .status()?;
    let _ = std::fs::remove_file(path);
    if !status.success() {
        return Err(format!("installer exited with {status}").into());
    }
    Ok(())
}

#[cfg(windows)]
fn automatic_updates_enabled() -> bool {
    let config_dir = std::env::var_os("APPDATA")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
        .join("mdfast");
    std::fs::read(config_dir.join("session.json"))
        .ok()
        .and_then(|raw| serde_json::from_slice::<serde_json::Value>(&raw).ok())
        .and_then(|state| {
            state
                .get("automatic_updates")
                .and_then(|value| value.as_bool())
        })
        .unwrap_or(true)
}

#[cfg(windows)]
fn wait_for_parent(parent_pid: u32) -> Result<(), Box<dyn std::error::Error>> {
    let handle = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, 0, parent_pid) };
    if handle.is_null() {
        // The editor may already have closed while the update was downloading.
        return Ok(());
    }
    let result = unsafe { WaitForSingleObject(handle, u32::MAX) };
    unsafe { CloseHandle(handle) };
    if result == WAIT_OBJECT_0 {
        Ok(())
    } else {
        Err("could not wait for mdfast to close".into())
    }
}

#[cfg(windows)]
fn is_newer(candidate: &str, current: &str) -> bool {
    fn parts(version: &str) -> Option<Vec<u64>> {
        version
            .split('.')
            .map(|part| part.parse::<u64>().ok())
            .collect()
    }
    match (parts(candidate), parts(current)) {
        (Some(candidate), Some(current)) => candidate > current,
        _ => false,
    }
}

#[cfg(not(windows))]
fn main() {}

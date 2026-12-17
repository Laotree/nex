//! Where a server says how to reach it, and where clients keep their files.

use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// What a running server writes for local clients: the address to connect
/// to and the token that admits them. Only the user can read the file.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Endpoint {
    pub address: String,
    pub token: String,
    pub pid: u32,
    pub version: String,
    /// Rex control endpoints the server listens on, when enabled.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rex_listeners: Vec<String>,
}

/// `NEX_HOME`, else the platform's local data directory, `rex-nsh`.
pub fn home() -> PathBuf {
    if let Some(dir) = std::env::var_os("NEX_HOME") {
        return PathBuf::from(dir);
    }
    dirs::data_local_dir().unwrap_or_else(std::env::temp_dir).join("nex")
}

pub fn endpoint_file() -> PathBuf {
    home().join("server.json")
}

pub fn read_endpoint() -> Option<Endpoint> {
    let text = std::fs::read_to_string(endpoint_file()).ok()?;
    serde_json::from_str(&text).ok()
}

pub fn write_endpoint(ep: &Endpoint) -> std::io::Result<()> {
    std::fs::create_dir_all(home())?;
    let tmp = home().join("server.json.tmp");
    std::fs::write(&tmp, serde_json::to_vec_pretty(ep).map_err(std::io::Error::other)?)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600))?;
    }
    std::fs::rename(tmp, endpoint_file())
}

pub fn remove_endpoint_if(pid: u32) {
    if read_endpoint().is_some_and(|e| e.pid == pid) {
        let _ = std::fs::remove_file(endpoint_file());
    }
}

/// The shell the user chose in the app, kept so the next server starts it
/// too (`None`: the platform's default).
pub fn shell_file() -> PathBuf {
    home().join("shell.json")
}

pub fn read_shell() -> Option<Vec<String>> {
    let text = std::fs::read_to_string(shell_file()).ok()?;
    serde_json::from_str::<Vec<String>>(&text).ok().filter(|c| !c.is_empty())
}

pub fn write_shell(command: Option<&[String]>) -> std::io::Result<()> {
    match command {
        Some(c) if !c.is_empty() => {
            std::fs::create_dir_all(home())?;
            std::fs::write(shell_file(), serde_json::to_vec(c).map_err(std::io::Error::other)?)
        }
        _ => match std::fs::remove_file(shell_file()) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        },
    }
}

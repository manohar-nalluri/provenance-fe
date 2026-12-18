//! The menu bar item: whether the ADR Hub MCP server and the Local DB are running (red or
//! green), Start and Stop, and starting Provenance at login, so the Guardrails hook rarely
//! finds them down.

use std::{
    net::{SocketAddr, TcpStream, ToSocketAddrs},
    time::Duration,
};

#[cfg(target_os = "macos")]
pub mod status_item;

pub const UP: &str = "🟢";
pub const DOWN: &str = "🔴";
/// The menu bar shows only the logo; the server and Local DB status are in its menu.
pub const TITLE_UP: &str = "";
pub const TITLE_DOWN: &str = "";
pub const SERVER_LABEL: &str = "ADR Hub MCP server";
pub const LOCAL_DB_LABEL: &str = "Local DB";
pub const START_LABEL: &str = "Start";
pub const STOP_LABEL: &str = "Stop";
pub const OPEN_LABEL: &str = "Open Provenance";
pub const LOGIN_LABEL: &str = "Start at login";
pub const QUIT_LABEL: &str = "Quit Provenance";

/// How long a status check waits for a port to answer.
const CONNECT_TIMEOUT: Duration = Duration::from_millis(300);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ServiceStatus {
    pub server: bool,
    pub local_db: bool,
}

impl ServiceStatus {
    pub fn all_up(self) -> bool {
        self.server && self.local_db
    }
}

/// What the Start/Stop item does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Toggle {
    Start,
    Stop,
}

/// Everything the menu shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MenuModel {
    pub title: &'static str,
    pub server_line: String,
    pub local_db_line: String,
    pub toggle: Toggle,
    pub start_at_login: bool,
}

/// Whether the MCP server answers at `server` and the Local DB is reachable: its file exists,
/// or its MongoDB server answers.
pub fn check_status(server: SocketAddr, backend: &adrhub_mcp::Backend) -> ServiceStatus {
    let local_db = match backend {
        adrhub_mcp::Backend::File(path) => path.is_file(),
        adrhub_mcp::Backend::Mongo { uri, .. } => mongo_host(uri)
            .and_then(|host| host.to_socket_addrs().ok()?.next())
            .is_some_and(answers),
    };
    ServiceStatus {
        server: answers(server),
        local_db,
    }
}

fn answers(addr: SocketAddr) -> bool {
    TcpStream::connect_timeout(&addr, CONNECT_TIMEOUT).is_ok()
}

/// The first `host:port` of a `mongodb://` URI.
fn mongo_host(uri: &str) -> Option<String> {
    let rest = uri.split_once("://")?.1;
    let hosts = rest.split(['/', '?']).next()?;
    let hosts = hosts.rsplit_once('@').map_or(hosts, |(_, h)| h);
    let first = hosts.split(',').next()?;
    Some(if first.contains(':') {
        first.to_owned()
    } else {
        format!("{first}:27017")
    })
}

pub fn menu_model(status: ServiceStatus, start_at_login: bool) -> MenuModel {
    let line = |up: bool, label: &str| {
        if up {
            format!("{UP} {label}: running")
        } else {
            format!("{DOWN} {label}: stopped")
        }
    };
    MenuModel {
        title: if status.all_up() { TITLE_UP } else { TITLE_DOWN },
        server_line: line(status.server, SERVER_LABEL),
        local_db_line: line(status.local_db, LOCAL_DB_LABEL),
        toggle: if status.server {
            Toggle::Stop
        } else {
            Toggle::Start
        },
        start_at_login,
    }
}

/// Starting Provenance when the User logs in, through a per-user LaunchAgent.
pub mod login_item {
    use std::{
        fs, io,
        path::{Path, PathBuf},
    };

    pub const LABEL: &str = "io.foxsense.provenance";

    /// `~/Library/LaunchAgents/io.foxsense.provenance.plist`.
    pub fn plist_path(home: &Path) -> PathBuf {
        home.join("Library/LaunchAgents")
            .join(format!("{LABEL}.plist"))
    }

    pub fn is_enabled(home: &Path) -> bool {
        plist_path(home).is_file()
    }

    /// Makes `program` start when the User logs in.
    pub fn enable(home: &Path, program: &Path) -> io::Result<()> {
        let path = plist_path(home);
        if let Some(folder) = path.parent() {
            fs::create_dir_all(folder)?;
        }
        let program = xml_escape(&program.to_string_lossy());
        fs::write(
            path,
            format!(
                "<?xml version=\"1.0\" encoding=\"UTF-8\"?>
<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">
<plist version=\"1.0\">
<dict>
\t<key>Label</key>
\t<string>{LABEL}</string>
\t<key>ProgramArguments</key>
\t<array>
\t\t<string>{program}</string>
\t</array>
\t<key>RunAtLoad</key>
\t<true/>
\t<key>ProcessType</key>
\t<string>Interactive</string>
</dict>
</plist>
"
            ),
        )
    }

    pub fn disable(home: &Path) -> io::Result<()> {
        match fs::remove_file(plist_path(home)) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        }
    }

    fn xml_escape(text: &str) -> String {
        text.replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
            .replace('"', "&quot;")
    }
}

#[cfg(test)]
mod tests;

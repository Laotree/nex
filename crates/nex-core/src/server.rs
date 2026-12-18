//! The Rex server: it owns sessions, their tabs and split layouts, and the
//! terminals in them. Clients come and go; programs keep running.
//!
//! Threads: one accepts connections; each client has a reader (requests)
//! and a writer (frames queued for it, so a slow client never stalls a
//! program); each pane has a reader (the program's output), a writer (the
//! input queued for it) and a waiter (its exit). All share one [`State`]
//! behind a mutex, held only for in-memory work.
//!
//! Ordering: a pane's output is fed to the server's emulator and queued to
//! its subscribers under the same lock that makes an attaching client's
//! snapshot, so a client sees every byte exactly once after its snapshot.

use std::collections::{BTreeSet, HashMap};
use std::io::{self, BufReader, BufWriter, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, SyncSender, TrySendError, channel};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use parking_lot::Mutex;
use portable_pty::{ChildKiller, CommandBuilder, MasterPty, PtySize, native_pty_system};

use crate::emu::{EmuEvent, Emulator, TextFormat};
use crate::layout;
use crate::osc::{Osc, OscScanner};
use crate::paths::{self, Endpoint};
use crate::status::StatusStore;
use crate::proto::*;

pub const VERSION: &str = match option_env!("NEX_VERSION") {
    Some(v) => v,
    None => env!("CARGO_PKG_VERSION"),
};

/// How the server starts.
#[derive(Debug, Clone)]
pub struct ServerConfig {
    /// `127.0.0.1:0` picks a free port.
    pub listen: String,
    /// Admission token; random when `None`.
    pub token: Option<String>,
    /// Write `server.json` for local clients.
    pub publish_endpoint: bool,
    /// The shell new panes start (default: the platform's).
    pub shell: Option<Vec<String>>,
    pub scrollback: usize,
    /// Start one session when none exists.
    pub initial_session: bool,
    /// Rex control endpoints: `unix://PATH` or `HOST:PORT`.
    pub rex_listen: Vec<String>,
    /// Allow Rex control on non-loopback TCP listeners.
    pub rex_allow_anonymous: bool,
}

impl Default for ServerConfig {
    fn default() -> Self {
        ServerConfig {
            listen: "127.0.0.1:0".into(),
            token: None,
            publish_endpoint: true,
            shell: None,
            scrollback: 10_000,
            initial_session: true,
            rex_listen: Vec::new(),
            rex_allow_anonymous: false,
        }
    }
}

/// The shell a new pane runs: `NEX_SHELL`, else `pwsh`/`powershell` on
/// Windows and `$SHELL` elsewhere.
pub fn default_shell() -> Vec<String> {
    if let Ok(s) = std::env::var("NEX_SHELL") {
        if !s.trim().is_empty() {
            return s.split_whitespace().map(str::to_owned).collect();
        }
    }
    #[cfg(windows)]
    {
        for candidate in ["pwsh.exe", "powershell.exe"] {
            if which(candidate).is_some() {
                return vec![candidate.to_owned(), "-NoLogo".to_owned()];
            }
        }
        vec![std::env::var("COMSPEC").unwrap_or_else(|_| "cmd.exe".into())]
    }
    #[cfg(not(windows))]
    {
        vec![std::env::var("SHELL").unwrap_or_else(|_| "/bin/sh".into()), "-l".into()]
    }
}

/// A shell found on this machine, for the app's Shell setting.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ShellChoice {
    pub id: String,
    pub name: String,
    pub command: Vec<String>,
}

/// The shells installed here, in the order the app lists them; on Windows
/// the WSL distributions follow, the default one first.
pub fn available_shells() -> Vec<ShellChoice> {
    let mut out = Vec::new();
    let mut add = |id: &str, name: &str, exe: &str, args: &[&str]| {
        if let Some(path) = which(exe) {
            let mut command = vec![path.to_string_lossy().into_owned()];
            command.extend(args.iter().map(|a| (*a).to_owned()));
            out.push(ShellChoice { id: id.into(), name: name.into(), command });
        }
    };
    #[cfg(windows)]
    {
        add("pwsh", "PowerShell", "pwsh.exe", &["-NoLogo"]);
        add("powershell", "Windows PowerShell", "powershell.exe", &["-NoLogo"]);
        add("nu", "Nushell", "nu.exe", &[]);
        add("cmd", "Command Prompt", "cmd.exe", &[]);
        out.extend(crate::shells::wsl_shells());
    }
    #[cfg(not(windows))]
    {
        add("zsh", "zsh", "zsh", &["-l"]);
        add("bash", "bash", "bash", &["-l"]);
        add("fish", "fish", "fish", &["-l"]);
        add("nu", "Nushell", "nu", &["-l"]);
    }
    out
}

pub fn which(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path).map(|d| d.join(name)).find(|p| p.is_file())
}

fn now_secs() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

fn home_dir() -> String {
    dirs::home_dir().map(|p| p.to_string_lossy().into_owned()).unwrap_or_else(|| ".".into())
}

/// A queued frame, encoded once and shared by every client it goes to.
type Frame = Arc<Vec<u8>>;

fn encode(msg: &ServerMsg) -> Frame {
    let hint = match msg {
        ServerMsg::Snapshot { data, .. } | ServerMsg::Output { data, .. } => data.len() + 16,
        _ => 0,
    };
    Arc::new(encode_frame(msg, hint).unwrap_or_default())
}

/// A frame sink for one client. Normal Nex clients use an unbounded
/// queue. A Rex data stream uses a bounded queue so a client that stops
/// reading cannot grow memory without limit; `Bounded` sets the flag when
/// the queue is full so the stream can close.
#[derive(Clone)]
enum FrameTx {
    Unbounded(Sender<Frame>),
    Bounded(SyncSender<Frame>, Arc<AtomicBool>),
}

impl FrameTx {
    fn send(&self, frame: Frame) -> bool {
        match self {
            Self::Unbounded(tx) => tx.send(frame).is_ok(),
            Self::Bounded(tx, overflow) => match tx.try_send(frame) {
                Ok(()) => true,
                Err(TrySendError::Full(_)) => {
                    overflow.store(true, Ordering::SeqCst);
                    false
                }
                Err(TrySendError::Disconnected(_)) => false,
            },
        }
    }
}

struct Client {
    #[allow(dead_code)]
    name: String,
    tx: FrameTx,
}

/// What a pane's emulator thread is asked to do. The thread owns the
/// pane's libghostty terminal and its subscribers, so output, snapshots
/// and subscriptions are ordered by this one queue: a client attaching
/// gets a snapshot of everything before its `Attach`, then every byte
/// after it.
enum EmuCmd {
    Output(Vec<u8>),
    Attach { client: ClientId, tx: FrameTx },
    Detach { client: ClientId },
    Resize { cols: u16, rows: u16 },
    Clear { screen: bool },
    Format { format: TextFormat, reply: Sender<Result<String, String>> },
}

struct Pane {
    info: PaneInfo,
    emu: Sender<EmuCmd>,
    input: Sender<Vec<u8>>,
    master: Box<dyn MasterPty + Send>,
    killer: Box<dyn ChildKiller + Send + Sync>,
    /// Clients subscribed to its output (the emulator thread keeps their
    /// queues).
    subscribers: BTreeSet<ClientId>,
    /// The title the program set; the info's title falls back to the
    /// program's name.
    program_title: Option<String>,
    last_output: Instant,
    /// Each client's declared size, so ownership can move back.
    sizes: HashMap<ClientId, (u16, u16)>,
    command: Vec<String>,
    /// The initial executable name (shell) spawned for the pane; used as the
    /// fallback when live foreground process inspection returns nothing.
    start_program: String,
    start_cwd: String,
    /// When the running shell command started (OSC 133 B/C).
    command_started: Option<Instant>,
    /// The records OSC 7501 reports leave, and the brief they derive.
    status: StatusStore,
}

struct Session {
    id: SessionId,
    #[allow(dead_code)]
    name: String,
    tabs: Vec<TabInfo>,
    active_tab: TabId,
    created_at: u64,
    last_active_at: u64,
}

pub struct State {
    next_id: u64,
    version: u64,
    dirty: bool,
    sessions: Vec<Session>,
    panes: HashMap<PaneId, Pane>,
    clients: HashMap<ClientId, Client>,
    info: ServerInfo,
    config: ServerConfig,
    /// The shell chosen in the app (`SetShell`), over the configured one.
    chosen_shell: Option<Vec<String>>,
    token: String,
    stopping: bool,
    weak: Option<std::sync::Weak<Mutex<State>>>,
}

impl State {
    fn id(&mut self) -> u64 {
        self.next_id += 1;
        self.next_id
    }

    fn touch(&mut self) {
        self.dirty = true;
    }

    fn model(&self) -> Model {
        let now = Instant::now();
        let mut panes: Vec<PaneInfo> = self
            .panes
            .values()
            .map(|p| {
                let mut info = p.info.clone();
                info.last_output_ms = now.duration_since(p.last_output).as_millis() as u64;
                info
            })
            .collect();
        panes.sort_by_key(|p| p.id);
        Model {
            version: self.version,
            sessions: self
                .sessions
                .iter()
                .map(|s| SessionInfo {
                    id: s.id,
                    name: s.name.clone(),
                    tabs: s.tabs.clone(),
                    active_tab: s.active_tab,
                    created_at: s.created_at,
                    last_active_at: s.last_active_at,
                })
                .collect(),
            panes,
        }
    }

    fn broadcast(&self, frame: &Frame) {
        for c in self.clients.values() {
            c.tx.send(frame.clone());
        }
    }

    fn send_to(&self, client: ClientId, msg: &ServerMsg) {
        if let Some(c) = self.clients.get(&client) {
            c.tx.send(encode(msg));
        }
    }

    /// Refreshes each pane's `info.program` from the PTY's current foreground
    /// process group so commands that do not emit OSC titles (e.g. `nsh`,
    /// `vim`, `cargo`) still surface their live executable name and icon.
    fn refresh_foreground_programs(&mut self) {
        let mut changed = false;
        for p in self.panes.values_mut() {
            if p.info.exited.is_some() {
                continue;
            }
            let current = foreground_program(p.master.as_ref()).unwrap_or_else(|| p.start_program.clone());
            if p.info.program != current {
                p.info.program = current;
                if p.program_title.is_none() {
                    p.info.title = p.info.program.clone();
                }
                changed = true;
            }
        }
        if changed {
            self.dirty = true;
        }
    }

    fn flush_model(&mut self) {
        if !self.dirty {
            return;
        }
        self.dirty = false;
        self.version += 1;
        let frame = encode(&ServerMsg::Model(self.model()));
        self.broadcast(&frame);
    }

    fn session_mut(&mut self, id: SessionId) -> Option<&mut Session> {
        self.sessions.iter_mut().find(|s| s.id == id)
    }

    fn find_tab(&self, tab: TabId) -> Option<(usize, usize)> {
        self.sessions.iter().enumerate().find_map(|(si, s)| {
            s.tabs.iter().position(|t| t.id == tab).map(|ti| (si, ti))
        })
    }

    fn find_pane_tab(&self, pane: PaneId) -> Option<(usize, usize)> {
        self.sessions.iter().enumerate().find_map(|(si, s)| {
            s.tabs.iter().position(|t| t.layout.contains(pane)).map(|ti| (si, ti))
        })
    }

    fn spawn_pane(&mut self, cwd: Option<String>, command: Option<Vec<String>>) -> Result<PaneId, String> {
        let id = self.id();
        let command = command
            .filter(|c| !c.is_empty())
            .or_else(|| self.chosen_shell.clone())
            .or_else(|| self.config.shell.clone())
            .unwrap_or_else(default_shell);
        let cwd = cwd
            .filter(|c| Path::new(c).is_dir())
            .unwrap_or_else(home_dir);
        let (cols, rows) = (80u16, 24u16);
        let pty = native_pty_system();
        let pair = pty
            .openpty(PtySize { rows, cols, pixel_width: 0, pixel_height: 0 })
            .map_err(|e| format!("could not open a terminal: {e}"))?;
        let mut cmd = CommandBuilder::new(&command[0]);
        cmd.args(&command[1..]);
        cmd.cwd(&cwd);
        cmd.env("TERM", "xterm-256color");
        cmd.env("COLORTERM", "truecolor");
        cmd.env("TERM_PROGRAM", "Nex");
        cmd.env("TERM_PROGRAM_VERSION", VERSION);
        cmd.env("NEX_PANE_ID", id.to_string());
        cmd.env("NEX", "1");
        let child = pair
            .slave
            .spawn_command(cmd)
            .map_err(|e| format!("could not start {}: {e}", command[0]))?;
        drop(pair.slave);
        let pid = child.process_id();
        let killer = child.clone_killer();
        let reader = pair.master.try_clone_reader().map_err(|e| e.to_string())?;
        let writer = pair.master.take_writer().map_err(|e| e.to_string())?;

        let (input_tx, input_rx) = channel::<Vec<u8>>();
        let (emu_tx, emu_rx) = channel::<EmuCmd>();
        thread::Builder::new()
            .name(format!("pane-{id}-in"))
            .spawn(move || pane_writer(writer, input_rx))
            .map_err(|e| e.to_string())?;

        let program = Path::new(&command[0])
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| command[0].clone());
        let info = PaneInfo {
            id,
            name: None,
            title: program.clone(),
            cwd: cwd.clone(),
            program: program.clone(),
            pid,
            cols,
            rows,
            exited: None,
            activity: Activity::Idle,
            activity_message: None,
            progress: None,
            bell: false,
            owner: None,
            last_output_ms: 0,
            at_prompt: false,
        };
        self.panes.insert(
            id,
            Pane {
                info,
                emu: emu_tx.clone(),
                input: input_tx.clone(),
                master: pair.master,
                killer,
                subscribers: BTreeSet::new(),
                program_title: None,
                last_output: Instant::now(),
                sizes: HashMap::new(),
                command,
                start_program: program,
                start_cwd: cwd,
                command_started: None,
                status: StatusStore::new(),
            },
        );

        let weak = self.weak.clone().expect("state handle");
        let scrollback = self.config.scrollback;
        thread::Builder::new()
            .name(format!("pane-{id}-emu"))
            .spawn(move || pane_emulator(weak, id, cols, rows, scrollback, emu_rx, input_tx))
            .map_err(|e| e.to_string())?;
        thread::Builder::new()
            .name(format!("pane-{id}-out"))
            .spawn(move || pane_reader(reader, emu_tx))
            .map_err(|e| e.to_string())?;
        let weak = self.weak.clone().expect("state handle");
        let mut child = child;
        thread::Builder::new()
            .name(format!("pane-{id}-wait"))
            .spawn(move || {
                let code = child.wait().map(|s| s.exit_code() as i32).unwrap_or(-1);
                if let Some(state) = weak.upgrade() {
                    // Let the reader drain the last output first.
                    thread::sleep(Duration::from_millis(60));
                    pane_exited(&state, id, code);
                }
            })
            .map_err(|e| e.to_string())?;
        self.touch();
        Ok(id)
    }

    fn create_session(&mut self, name: Option<String>, cwd: Option<String>, command: Option<Vec<String>>) -> Result<(SessionId, TabId, PaneId), String> {
        let pane = self.spawn_pane(cwd, command)?;
        let sid = self.id();
        let tid = self.id();
        let name = name.filter(|n| !n.trim().is_empty()).unwrap_or_else(|| self.fresh_session_name());
        self.sessions.push(Session {
            id: sid,
            name,
            tabs: vec![TabInfo { id: tid, name: None, layout: Layout::Pane(pane), focused: pane, zoomed: None, muted: false }],
            active_tab: tid,
            created_at: now_secs(),
            last_active_at: now_secs(),
        });
        self.touch();
        Ok((sid, tid, pane))
    }

    /// Two words, as Rex names sessions (`lunar-basin`).
    fn fresh_session_name(&self) -> String {
        use rand::seq::IndexedRandom;
        const A: &[&str] = &[
            "lunar", "amber", "quiet", "swift", "cobalt", "misty", "golden", "silver", "velvet", "crimson",
            "hollow", "bright", "ancient", "frozen", "gentle", "hidden", "wild", "polar", "solar", "coral",
        ];
        const B: &[&str] = &[
            "basin", "harbor", "meadow", "ridge", "forest", "canyon", "delta", "summit", "valley", "lagoon",
            "glacier", "prairie", "island", "cove", "mesa", "fjord", "grove", "reef", "tundra", "orchard",
        ];
        let mut rng = rand::rng();
        for _ in 0..32 {
            let name = format!("{}-{}", A.choose(&mut rng).unwrap(), B.choose(&mut rng).unwrap());
            if !self.sessions.iter().any(|s| s.name == name) {
                return name;
            }
        }
        format!("session-{}", self.next_id + 1)
    }

    /// Removes a pane from its tab (closing the tab, and the session with
    /// its last tab) and stops its program.
    fn close_pane(&mut self, pane: PaneId) {
        if let Some((si, ti)) = self.find_pane_tab(pane) {
            let tab = &mut self.sessions[si].tabs[ti];
            let order = tab.layout.panes();
            if layout::remove(&mut tab.layout, pane) {
                if tab.zoomed == Some(pane) {
                    tab.zoomed = None;
                }
                if tab.focused == pane {
                    let i = order.iter().position(|p| *p == pane).unwrap_or(0);
                    let remaining = tab.layout.panes();
                    tab.focused = remaining[i.saturating_sub(1).min(remaining.len() - 1)];
                }
            } else {
                self.remove_tab(si, ti);
            }
        }
        if let Some(mut p) = self.panes.remove(&pane) {
            let _ = p.killer.kill();
        }
        self.touch();
    }

    fn remove_tab(&mut self, si: usize, ti: usize) {
        let s = &mut self.sessions[si];
        let removed = s.tabs.remove(ti);
        if s.tabs.is_empty() {
            self.sessions.remove(si);
        } else if s.active_tab == removed.id {
            s.active_tab = s.tabs[ti.min(s.tabs.len() - 1)].id;
        }
        self.touch();
    }

    fn close_tab(&mut self, tab: TabId) -> Result<(), String> {
        let (si, ti) = self.find_tab(tab).ok_or("no such tab")?;
        let panes = self.sessions[si].tabs[ti].layout.panes();
        self.remove_tab(si, ti);
        for p in panes {
            if let Some(mut pane) = self.panes.remove(&p) {
                let _ = pane.killer.kill();
            }
        }
        Ok(())
    }

    fn close_session(&mut self, session: SessionId) -> Result<(), String> {
        let si = self.sessions.iter().position(|s| s.id == session).ok_or("no such session")?;
        let s = self.sessions.remove(si);
        for t in s.tabs {
            for p in t.layout.panes() {
                if let Some(mut pane) = self.panes.remove(&p) {
                    let _ = pane.killer.kill();
                }
            }
        }
        self.touch();
        Ok(())
    }

    fn pane_cwd(&self, pane: PaneId) -> Option<String> {
        self.panes.get(&pane).map(|p| p.info.cwd.clone())
    }

    fn focus(&mut self, pane: PaneId) {
        if let Some((si, ti)) = self.find_pane_tab(pane) {
            let s = &mut self.sessions[si];
            s.active_tab = s.tabs[ti].id;
            s.last_active_at = now_secs();
            let tab = &mut s.tabs[ti];
            tab.focused = pane;
            if tab.zoomed.is_some_and(|z| z != pane) {
                tab.zoomed = None;
            }
            self.touch();
        }
    }

    fn handle(&mut self, client: ClientId, req: Request) -> Reply {
        match self.handle_inner(client, req) {
            Ok(r) => r,
            Err(e) => Reply::Error(e),
        }
    }

    fn handle_inner(&mut self, _client: ClientId, req: Request) -> Result<Reply, String> {
        Ok(match req {
            Request::ServerInfo => {
                let mut info = self.info.clone();
                info.clients = self.clients.len() as u32;
                Reply::ServerInfo(info)
            }
            Request::SetShell { command } => {
                let command = command.filter(|c| !c.is_empty());
                if self.config.publish_endpoint {
                    if let Err(e) = crate::paths::write_shell(command.as_deref()) {
                        log::warn!("could not keep the shell: {e}");
                    }
                }
                self.info.default_shell = command.clone().or_else(|| self.config.shell.clone()).unwrap_or_else(default_shell).join(" ");
                self.chosen_shell = command;
                Reply::Ok
            }
            Request::CreateSession { name, cwd, command } => {
                let (s, t, p) = self.create_session(name, cwd, command)?;
                Reply::Session(s, t, p)
            }
            Request::RenameSession { session, name } => {
                let name = name.trim().to_owned();
                if name.is_empty() {
                    return Err("a session needs a name".into());
                }
                self.session_mut(session).ok_or("no such session")?.name = name;
                self.touch();
                Reply::Ok
            }
            Request::CloseSession { session } => {
                self.close_session(session)?;
                Reply::Ok
            }
            Request::NewTab { session, cwd, after, command } => {
                let si = self.sessions.iter().position(|s| s.id == session).ok_or("no such session")?;
                let pane = self.spawn_pane(cwd, command)?;
                let tid = self.id();
                let s = &mut self.sessions[si];
                let at = after
                    .and_then(|a| s.tabs.iter().position(|t| t.id == a))
                    .map(|i| i + 1)
                    .unwrap_or(s.tabs.len());
                s.tabs.insert(at, TabInfo { id: tid, name: None, layout: Layout::Pane(pane), focused: pane, zoomed: None, muted: false });
                s.active_tab = tid;
                s.last_active_at = now_secs();
                self.touch();
                Reply::Tab(tid, pane)
            }
            Request::CloseTab { tab } => {
                self.close_tab(tab)?;
                Reply::Ok
            }
            Request::RenameTab { tab, name } => {
                let (si, ti) = self.find_tab(tab).ok_or("no such tab")?;
                self.sessions[si].tabs[ti].name = name.map(|n| n.trim().to_owned()).filter(|n| !n.is_empty());
                self.touch();
                Reply::Ok
            }
            Request::MoveTab { tab, index } => {
                let (si, ti) = self.find_tab(tab).ok_or("no such tab")?;
                let s = &mut self.sessions[si];
                let t = s.tabs.remove(ti);
                let index = index.min(s.tabs.len());
                s.tabs.insert(index, t);
                self.touch();
                Reply::Ok
            }
            Request::SelectTab { tab } => {
                let (si, _) = self.find_tab(tab).ok_or("no such tab")?;
                self.sessions[si].active_tab = tab;
                self.sessions[si].last_active_at = now_secs();
                self.touch();
                Reply::Ok
            }
            Request::MuteTab { tab, muted } => {
                let (si, ti) = self.find_tab(tab).ok_or("no such tab")?;
                self.sessions[si].tabs[ti].muted = muted;
                self.touch();
                Reply::Ok
            }
            Request::Split { pane, direction, share, cwd } => {
                let (si, ti) = self.find_pane_tab(pane).ok_or("no such pane")?;
                let aspect = self
                    .panes
                    .get(&pane)
                    .map(|p| (p.info.cols as f32 * 0.5) / (p.info.rows.max(1) as f32))
                    .unwrap_or(1.0);
                let cwd = cwd.or_else(|| self.pane_cwd(pane));
                let new = self.spawn_pane(cwd, None)?;
                let tab = &mut self.sessions[si].tabs[ti];
                layout::split(&mut tab.layout, pane, new, direction, share.unwrap_or(0.5), aspect);
                tab.focused = new;
                tab.zoomed = None;
                self.touch();
                Reply::Pane(new)
            }
            Request::ClosePane { pane } => {
                if !self.panes.contains_key(&pane) {
                    return Err("no such pane".into());
                }
                self.close_pane(pane);
                Reply::Ok
            }
            Request::FocusPane { pane } => {
                self.focus(pane);
                Reply::Ok
            }
            Request::FocusDirection { pane, direction } => {
                let (si, ti) = self.find_pane_tab(pane).ok_or("no such pane")?;
                let next = layout::neighbor_around(&self.sessions[si].tabs[ti].layout, pane, direction);
                match next {
                    Some(n) => {
                        self.focus(n);
                        Reply::Pane(n)
                    }
                    None => Reply::Pane(pane),
                }
            }
            Request::SetShares { tab, path, shares } => {
                let (si, ti) = self.find_tab(tab).ok_or("no such tab")?;
                if !layout::set_shares(&mut self.sessions[si].tabs[ti].layout, &path, &shares) {
                    return Err("no such split".into());
                }
                self.touch();
                Reply::Ok
            }
            Request::ResizePane { pane, direction, amount } => {
                let (si, ti) = self.find_pane_tab(pane).ok_or("no such pane")?;
                layout::resize(&mut self.sessions[si].tabs[ti].layout, pane, direction, amount);
                self.touch();
                Reply::Ok
            }
            Request::Balance { tab } => {
                let (si, ti) = self.find_tab(tab).ok_or("no such tab")?;
                layout::balance(&mut self.sessions[si].tabs[ti].layout);
                self.touch();
                Reply::Ok
            }
            Request::Zoom { pane, zoom } => {
                let (si, ti) = self.find_pane_tab(pane).ok_or("no such pane")?;
                let tab = &mut self.sessions[si].tabs[ti];
                let on = zoom.unwrap_or(tab.zoomed != Some(pane));
                tab.zoomed = on.then_some(pane).filter(|_| tab.layout.panes().len() > 1);
                tab.focused = pane;
                self.touch();
                Reply::Ok
            }
            Request::DockPane { pane, target, direction } => {
                let (si, ti) = self.find_pane_tab(pane).ok_or("no such pane")?;
                let aspect = self
                    .panes
                    .get(&target)
                    .map(|p| (p.info.cols as f32 * 0.5) / (p.info.rows.max(1) as f32))
                    .unwrap_or(1.0);
                let tab = &mut self.sessions[si].tabs[ti];
                if !tab.layout.contains(target) {
                    return Err("panes are in different tabs".into());
                }
                if layout::dock(&mut tab.layout, pane, target, direction, aspect) {
                    tab.focused = pane;
                    tab.zoomed = None;
                    self.touch();
                }
                Reply::Ok
            }
            Request::SwapPanes { a, b } => {
                let (si, ti) = self.find_pane_tab(a).ok_or("no such pane")?;
                let tab = &mut self.sessions[si].tabs[ti];
                if !tab.layout.contains(b) {
                    return Err("panes are in different tabs".into());
                }
                layout::swap(&mut tab.layout, a, b);
                self.touch();
                Reply::Ok
            }
            Request::SwapDirection { pane, direction } => {
                let (si, ti) = self.find_pane_tab(pane).ok_or("no such pane")?;
                let tab = &mut self.sessions[si].tabs[ti];
                if let Some(other) = layout::neighbor(&tab.layout, pane, direction) {
                    layout::swap(&mut tab.layout, pane, other);
                    self.touch();
                }
                Reply::Ok
            }
            Request::MovePaneToTab { pane, tab } => {
                let (si, ti) = self.find_pane_tab(pane).ok_or("no such pane")?;
                let session_id = self.sessions[si].id;
                // Take it out of its tab.
                let src = &mut self.sessions[si].tabs[ti];
                if src.layout.panes().len() == 1 && tab.is_none() {
                    return Ok(Reply::Ok);
                }
                let emptied = !layout::remove(&mut src.layout, pane);
                if !emptied {
                    if src.focused == pane {
                        src.focused = src.layout.panes()[0];
                    }
                    if src.zoomed == Some(pane) {
                        src.zoomed = None;
                    }
                }
                let src_id = src.id;
                match tab {
                    Some(dst) => {
                        let (dsi, dti) = self.find_tab(dst).ok_or("no such tab")?;
                        let d = &mut self.sessions[dsi].tabs[dti];
                        let target = d.focused;
                        layout::split(&mut d.layout, target, pane, SplitDirection::Right, 0.5, 1.0);
                        d.focused = pane;
                        self.sessions[dsi].active_tab = dst;
                    }
                    None => {
                        let tid = self.id();
                        let s = self.session_mut(session_id).ok_or("no such session")?;
                        let at = s.tabs.iter().position(|t| t.id == src_id).map(|i| i + 1).unwrap_or(s.tabs.len());
                        s.tabs.insert(at, TabInfo { id: tid, name: None, layout: Layout::Pane(pane), focused: pane, zoomed: None, muted: false });
                        s.active_tab = tid;
                    }
                }
                if emptied && let Some((si, ti)) = self.find_tab(src_id) {
                    self.remove_tab(si, ti);
                }
                self.touch();
                Reply::Ok
            }
            Request::RenamePane { pane, name } => {
                let p = self.panes.get_mut(&pane).ok_or("no such pane")?;
                p.info.name = name.map(|n| n.trim().to_owned()).filter(|n| !n.is_empty());
                self.touch();
                Reply::Ok
            }
            Request::MarkSeen { pane } => {
                let p = self.panes.get_mut(&pane).ok_or("no such pane")?;
                if p.info.bell || p.info.activity == Activity::Done || p.info.activity == Activity::Error {
                    p.info.bell = false;
                    if matches!(p.info.activity, Activity::Done) {
                        p.status.drop_done();
                        let (activity, message) = p.status.summary();
                        p.info.activity = activity;
                        p.info.activity_message = message;
                    }
                    self.touch();
                }
                Reply::Ok
            }
            Request::ClearScrollback { pane, screen } => {
                let p = self.panes.get_mut(&pane).ok_or("no such pane")?;
                let _ = p.emu.send(EmuCmd::Clear { screen });
                if screen {
                    // Ask the shell to draw its prompt again.
                    let _ = p.input.send(b"\x0c".to_vec());
                }
                Reply::Ok
            }
            Request::Respawn { pane } => {
                let (cwd, command) = {
                    let p = self.panes.get(&pane).ok_or("no such pane")?;
                    (p.start_cwd.clone(), p.command.clone())
                };
                let new = self.spawn_pane(Some(cwd), Some(command))?;
                if let Some((si, ti)) = self.find_pane_tab(pane) {
                    let tab = &mut self.sessions[si].tabs[ti];
                    layout::swap(&mut tab.layout, pane, new);
                    if tab.focused == pane {
                        tab.focused = new;
                    }
                }
                if let Some(mut old) = self.panes.remove(&pane) {
                    let _ = old.killer.kill();
                }
                self.touch();
                Reply::Pane(new)
            }
            Request::ListDir { pane, path } => {
                let base = path.or_else(|| self.pane_cwd(pane)).unwrap_or_else(home_dir);
                Reply::Dir(list_dir(&base)?)
            }
            Request::StopServer => {
                self.stopping = true;
                Reply::Ok
            }
        })
    }

    fn attach(&mut self, client: ClientId, pane: PaneId) {
        let Some(tx) = self.clients.get(&client).map(|c| c.tx.clone()) else {
            return;
        };
        let Some(p) = self.panes.get_mut(&pane) else {
            return;
        };
        p.subscribers.insert(client);
        let _ = p.emu.send(EmuCmd::Attach { client, tx });
    }

    fn resize(&mut self, client: ClientId, pane: PaneId, cols: u16, rows: u16) {
        let (cols, rows) = (cols.clamp(2, 1000), rows.clamp(1, 500));
        let Some(p) = self.panes.get_mut(&pane) else {
            return;
        };
        p.sizes.insert(client, (cols, rows));
        // The owner's size applies; a client becomes owner when nobody is.
        if p.info.owner.is_none() || !self.clients.contains_key(&p.info.owner.unwrap_or(0)) {
            p.info.owner = Some(client);
        }
        if p.info.owner != Some(client) {
            return;
        }
        apply_size(p, cols, rows);
        self.touch();
    }

    fn input(&mut self, client: ClientId, pane: PaneId, data: Vec<u8>) {
        let Some(p) = self.panes.get_mut(&pane) else {
            return;
        };
        // Typing takes ownership of the size.
        if p.info.owner != Some(client) {
            p.info.owner = Some(client);
            if let Some(&(c, r)) = p.sizes.get(&client) {
                apply_size(p, c, r);
            }
            self.dirty = true;
        }
        let _ = p.input.send(data);
    }

    fn drop_client(&mut self, client: ClientId) {
        self.clients.remove(&client);
        for p in self.panes.values_mut() {
            if p.subscribers.remove(&client) {
                let _ = p.emu.send(EmuCmd::Detach { client });
            }
            p.sizes.remove(&client);
            if p.info.owner == Some(client) {
                // Hand the size to another client that declared one.
                p.info.owner = None;
                if let Some((&other, &(c, r))) = p.sizes.iter().next() {
                    p.info.owner = Some(other);
                    apply_size(p, c, r);
                }
            }
        }
        self.touch();
    }
}

fn apply_size(p: &mut Pane, cols: u16, rows: u16) {
    if p.info.cols == cols && p.info.rows == rows {
        return;
    }
    p.info.cols = cols;
    p.info.rows = rows;
    let _ = p.emu.send(EmuCmd::Resize { cols, rows });
    let _ = p.master.resize(PtySize { rows, cols, pixel_width: 0, pixel_height: 0 });
}

fn list_dir(path: &str) -> Result<DirListing, String> {
    let dir = std::fs::canonicalize(path).map_err(|e| format!("{path}: {e}"))?;
    let mut entries = Vec::new();
    for e in std::fs::read_dir(&dir).map_err(|e| format!("{path}: {e}"))?.flatten() {
        let meta = e.metadata().ok();
        entries.push(DirEntry {
            name: e.file_name().to_string_lossy().into_owned(),
            is_dir: meta.as_ref().is_some_and(|m| m.is_dir()),
            size: meta.map(|m| m.len()).unwrap_or(0),
        });
    }
    entries.sort_by(|a, b| b.is_dir.cmp(&a.is_dir).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())));
    let mut path = dir.to_string_lossy().into_owned();
    if let Some(stripped) = path.strip_prefix(r"\\?\") {
        path = stripped.to_owned();
    }
    Ok(DirListing { path, entries })
}

fn pane_writer(mut writer: Box<dyn Write + Send>, rx: Receiver<Vec<u8>>) {
    while let Ok(data) = rx.recv() {
        if writer.write_all(&data).is_err() {
            break;
        }
        let _ = writer.flush();
    }
}

fn pane_reader(mut reader: Box<dyn Read + Send>, emu: Sender<EmuCmd>) {
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let n = match reader.read(&mut buf) {
            Ok(0) | Err(_) => break,
            Ok(n) => n,
        };
        if emu.send(EmuCmd::Output(buf[..n].to_vec())).is_err() {
            break;
        }
    }
}

/// A pane's emulator thread: feeds the program's output to its libghostty
/// terminal, answers the program's queries, streams the output to the
/// subscribed clients and reports what the program said (title, directory,
/// bell, notifications, progress, activity, prompt) to the shared state.
fn pane_emulator(
    weak: std::sync::Weak<Mutex<State>>,
    pane: PaneId,
    cols: u16,
    rows: u16,
    scrollback: usize,
    rx: Receiver<EmuCmd>,
    input: Sender<Vec<u8>>,
) {
    let mut emu = Emulator::new(cols, rows, scrollback);
    let mut osc = OscScanner::new();
    let mut oscs = Vec::new();
    let mut subscribers: HashMap<ClientId, FrameTx> = HashMap::new();
    let mut at_prompt = false;
    while let Ok(cmd) = rx.recv() {
        match cmd {
            EmuCmd::Attach { client, tx } => {
                let data = emu.snapshot();
                tx.send(encode(&ServerMsg::Snapshot { pane, cols: emu.cols(), rows: emu.rows(), data }));
                subscribers.insert(client, tx);
            }
            EmuCmd::Detach { client } => {
                subscribers.remove(&client);
            }
            EmuCmd::Resize { cols, rows } => {
                emu.resize(cols, rows);
                let frame = encode(&ServerMsg::Resized { pane, cols, rows });
                subscribers.retain(|_, tx| tx.send(frame.clone()));
            }
            EmuCmd::Clear { screen } => {
                emu.clear(screen);
                let data = emu.snapshot();
                let frame = encode(&ServerMsg::Snapshot { pane, cols: emu.cols(), rows: emu.rows(), data });
                subscribers.retain(|_, tx| tx.send(frame.clone()));
            }
            EmuCmd::Format { format, reply } => {
                let _ = reply.send(Ok(emu.format(format)));
            }
            EmuCmd::Output(mut chunk) => {
                // Take whatever else is queued, so a burst is one write.
                while chunk.len() < 256 * 1024 {
                    match rx.try_recv() {
                        Ok(EmuCmd::Output(more)) => chunk.extend_from_slice(&more),
                        Ok(other) => {
                            // Keep the order: handle the output first, then this.
                            process_output(&weak, pane, &mut emu, &mut osc, &mut oscs, &mut subscribers, &input, &mut at_prompt, &chunk);
                            chunk.clear();
                            handle_other(pane, &mut emu, &mut subscribers, other);
                        }
                        Err(_) => break,
                    }
                }
                if !chunk.is_empty() {
                    process_output(&weak, pane, &mut emu, &mut osc, &mut oscs, &mut subscribers, &input, &mut at_prompt, &chunk);
                }
            }
        }
    }
}

fn handle_other(pane: PaneId, emu: &mut Emulator, subscribers: &mut HashMap<ClientId, FrameTx>, cmd: EmuCmd) {
    match cmd {
        EmuCmd::Attach { client, tx } => {
            let data = emu.snapshot();
            tx.send(encode(&ServerMsg::Snapshot { pane, cols: emu.cols(), rows: emu.rows(), data }));
            subscribers.insert(client, tx);
        }
        EmuCmd::Detach { client } => {
            subscribers.remove(&client);
        }
        EmuCmd::Resize { cols, rows } => {
            emu.resize(cols, rows);
            let frame = encode(&ServerMsg::Resized { pane, cols, rows });
            subscribers.retain(|_, tx| tx.send(frame.clone()));
        }
        EmuCmd::Clear { screen } => {
            emu.clear(screen);
            let data = emu.snapshot();
            let frame = encode(&ServerMsg::Snapshot { pane, cols: emu.cols(), rows: emu.rows(), data });
            subscribers.retain(|_, tx| tx.send(frame.clone()));
        }
        EmuCmd::Format { format, reply } => {
            let _ = reply.send(Ok(emu.format(format)));
        }
        EmuCmd::Output(_) => {}
    }
}

#[allow(clippy::too_many_arguments)]
fn process_output(
    weak: &std::sync::Weak<Mutex<State>>,
    pane: PaneId,
    emu: &mut Emulator,
    osc: &mut OscScanner,
    oscs: &mut Vec<Osc>,
    subscribers: &mut HashMap<ClientId, FrameTx>,
    input: &Sender<Vec<u8>>,
    at_prompt: &mut bool,
    chunk: &[u8],
) {
    // Clients get the output before the server parses it, so they parse
    // theirs in parallel. Order is kept: snapshots and subscriptions are
    // made on this thread only, between whole chunks.
    if !subscribers.is_empty() {
        let frame: Frame = Arc::new(output_frame(pane, chunk).unwrap_or_default());
        subscribers.retain(|_, tx| tx.send(frame.clone()));
    }
    emu.feed(chunk);

    let events = emu.take_events();
    oscs.clear();
    osc.scan(chunk, oscs);
    let prompt = emu.at_prompt();
    let prompt_changed = prompt != *at_prompt;
    *at_prompt = prompt;

    // Answers go straight back to the program.
    let mut rest = Vec::new();
    for ev in events {
        match ev {
            EmuEvent::Reply(bytes) => {
                let _ = input.send(bytes);
            }
            other => rest.push(other),
        }
    }
    let marks: Vec<Osc> = oscs
        .drain(..)
        .filter(|o| {
            matches!(
                o,
                Osc::ProgramStatus(_)
                    | Osc::ProgramStatusQuery { .. }
                    | Osc::PromptStart
                    | Osc::CommandStart
                    | Osc::CommandEnd(_)
            )
        })
        .collect();

    let Some(state) = weak.upgrade() else { return };
    let mut st = state.lock();
    let st = &mut *st;
    let Some(p) = st.panes.get_mut(&pane) else { return };
    p.last_output = Instant::now();
    let mut broadcast: Vec<PaneEvent> = Vec::new();
    if prompt_changed {
        p.info.at_prompt = prompt;
        st.dirty = true;
    }
    for ev in rest {
        match ev {
            EmuEvent::Reply(_) => {}
            EmuEvent::Title(t) => {
                p.program_title = Some(t.clone()).filter(|t| !t.is_empty());
                p.info.title = p.program_title.clone().unwrap_or_else(|| p.info.program.clone());
                st.dirty = true;
            }
            EmuEvent::Pwd(uri) => {
                if let Some(cwd) = crate::osc::parse_cwd(&uri)
                    && p.info.cwd != cwd
                {
                    p.info.cwd = cwd;
                    st.dirty = true;
                }
            }
            EmuEvent::Bell => {
                p.info.bell = true;
                st.dirty = true;
                broadcast.push(PaneEvent::Bell);
            }
            EmuEvent::Clipboard(text) => broadcast.push(PaneEvent::Clipboard { text }),
            EmuEvent::Notify { title, body } => {
                broadcast.push(PaneEvent::Notify { title: Some(title).filter(|t| !t.is_empty()), body })
            }
            EmuEvent::Progress(pct) => {
                p.info.progress = pct;
                st.dirty = true;
            }
        }
    }
    for mark in marks {
        match mark {
            Osc::ProgramStatusQuery { bel } => {
                let _ = input.send(crate::osc::program_status_query_reply(bel));
            }
            Osc::ProgramStatus(report) => {
                p.status.apply(report);
                if sync_activity(p, &mut broadcast) {
                    st.dirty = true;
                }
            }
            Osc::PromptStart => {
                p.status.drop_working_and_blocked();
                if sync_activity(p, &mut broadcast) {
                    st.dirty = true;
                }
            }
            // B ends the prompt: what the person typed runs from here.
            Osc::CommandStart => {
                p.command_started = Some(Instant::now());
                let current = foreground_program(p.master.as_ref()).unwrap_or_else(|| p.start_program.clone());
                if p.info.program != current {
                    p.info.program = current;
                    if p.program_title.is_none() {
                        p.info.title = p.info.program.clone();
                    }
                    st.dirty = true;
                }
            }
            Osc::CommandEnd(code) => {
                if let Some(started) = p.command_started.take() {
                    let millis = started.elapsed().as_millis() as u64;
                    broadcast.push(PaneEvent::CommandFinished { code, millis });
                }
                let current = foreground_program(p.master.as_ref()).unwrap_or_else(|| p.start_program.clone());
                if p.info.program != current {
                    p.info.program = current;
                    if p.program_title.is_none() {
                        p.info.title = p.info.program.clone();
                    }
                    st.dirty = true;
                }
            }
            _ => {}
        }
    }
    for event in broadcast {
        st.broadcast(&encode(&ServerMsg::Event { pane, event }));
    }
}

/// Copies the record summary to the pane and reports a change. Returns
/// whether the summary changed.
fn sync_activity(p: &mut Pane, broadcast: &mut Vec<PaneEvent>) -> bool {
    let (activity, message) = p.status.summary();
    if p.info.activity == activity && p.info.activity_message == message {
        return false;
    }
    p.info.activity = activity;
    p.info.activity_message = message.clone();
    broadcast.push(PaneEvent::Activity { activity, message });
    true
}

fn pane_exited(state: &Arc<Mutex<State>>, pane: PaneId, code: i32) {
    let mut st = state.lock();
    if !st.panes.contains_key(&pane) {
        return;
    }
    st.broadcast(&encode(&ServerMsg::Event { pane, event: PaneEvent::Exited { code } }));
    // A program that ends takes its pane with it, as in Rex.
    st.close_pane(pane);
    st.flush_model();
}

/// A running server.
pub struct ServerHandle {
    pub state: Arc<Mutex<State>>,
    pub endpoint: Endpoint,
    /// Rex control endpoints that are listening (`unix://PATH` or `HOST:PORT`).
    pub rex_endpoints: Vec<String>,
    stop: Arc<AtomicBool>,
    rex_sockets: Vec<PathBuf>,
}

impl ServerHandle {
    pub fn address(&self) -> &str {
        &self.endpoint.address
    }

    pub fn token(&self) -> &str {
        &self.endpoint.token
    }

    pub fn is_stopping(&self) -> bool {
        self.state.lock().stopping || self.stop.load(Ordering::SeqCst)
    }

    /// Stops accepting, ends every program, and removes the endpoint file.
    pub fn shutdown(&self) {
        self.stop.store(true, Ordering::SeqCst);
        let mut st = self.state.lock();
        st.stopping = true;
        for p in st.panes.values_mut() {
            let _ = p.killer.kill();
        }
        st.panes.clear();
        st.sessions.clear();
        st.clients.clear();
        if st.config.publish_endpoint {
            paths::remove_endpoint_if(std::process::id());
        }
        for path in &self.rex_sockets {
            let _ = std::fs::remove_file(path);
        }
        // Wake the accept loop.
        let _ = TcpStream::connect(&self.endpoint.address);
    }

    /// Blocks until a client asks the server to stop.
    pub fn wait(&self) {
        while !self.is_stopping() {
            thread::sleep(Duration::from_millis(100));
        }
        self.shutdown();
    }
}

/// Returns the live executable name of the PTY's foreground process group
/// (e.g. `nsh`, `nvim`, `claude`, `zsh`) when the platform supports it.
#[cfg(target_os = "macos")]
fn foreground_program(master: &(dyn MasterPty + Send)) -> Option<String> {
    unsafe extern "C" {
        fn proc_pidpath(pid: libc::c_int, buffer: *mut libc::c_void, buffersize: u32) -> libc::c_int;
        fn proc_name(pid: libc::c_int, buffer: *mut libc::c_void, buffersize: u32) -> libc::c_int;
    }
    let pid = master.process_group_leader()?;
    if pid <= 0 {
        return None;
    }
    let mut path_buf = [0u8; 4096];
    // SAFETY: `path_buf` is valid writable memory of `path_buf.len()` bytes; `proc_pidpath` writes a UTF-8 path.
    let len = unsafe { proc_pidpath(pid, path_buf.as_mut_ptr().cast(), path_buf.len() as u32) };
    if len > 0 {
        let slice = &path_buf[..(len as usize).min(path_buf.len())];
        if let Ok(path_str) = std::str::from_utf8(slice)
            && let Some(name) = Path::new(path_str).file_name().and_then(|s| s.to_str())
        {
            let name = name.trim();
            if !name.is_empty() {
                return Some(name.to_owned());
            }
        }
    }
    let mut name_buf = [0u8; 256];
    // SAFETY: `name_buf` is valid writable memory of `name_buf.len()` bytes; `proc_name` writes a NUL-terminated name.
    let nlen = unsafe { proc_name(pid, name_buf.as_mut_ptr().cast(), name_buf.len() as u32) };
    if nlen > 0 {
        let slice = &name_buf[..(nlen as usize).min(name_buf.len())];
        let end = slice.iter().position(|&b| b == 0).unwrap_or(slice.len());
        if let Ok(name) = std::str::from_utf8(&slice[..end]) {
            let name = name.trim();
            if !name.is_empty() {
                return Some(name.to_owned());
            }
        }
    }
    None
}

#[cfg(target_os = "linux")]
fn foreground_program(master: &(dyn MasterPty + Send)) -> Option<String> {
    let pid = master.process_group_leader()?;
    if pid <= 0 {
        return None;
    }
    let raw = std::fs::read_to_string(format!("/proc/{pid}/comm")).ok()?;
    let name = raw.trim();
    if name.is_empty() { None } else { Some(name.to_owned()) }
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn foreground_program(_master: &(dyn MasterPty + Send)) -> Option<String> {
    None
}

/// Each pane holds three files, and macOS allows a program started from the
/// Dock 256: about eighty panes, then no shell starts. Raises what this
/// process may open; programs in the panes start with the same.
#[cfg(unix)]
fn allow_many_files() {
    const WANTED: libc::rlim_t = 10240;
    let mut limit = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
    if unsafe { libc::getrlimit(libc::RLIMIT_NOFILE, &mut limit) } != 0 || limit.rlim_cur >= WANTED {
        return;
    }
    limit.rlim_cur = WANTED.min(limit.rlim_max);
    if unsafe { libc::setrlimit(libc::RLIMIT_NOFILE, &limit) } != 0 {
        log::warn!("could not raise the limit of open files: {}", io::Error::last_os_error());
    }
}

/// Starts a server on its own threads.
/// Windows: Ctrl+C on again for this process, so the shells it starts take
/// it. A process started in a new process group (or by a parent that turned
/// it off) ignores Ctrl+C, and its children inherit that: a pane's ConPTY
/// would then send Ctrl+C to programs that drop it.
#[cfg(windows)]
fn allow_ctrl_c() {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn SetConsoleCtrlHandler(handler: *const std::ffi::c_void, add: i32) -> i32;
    }
    // SAFETY: a null handler with FALSE only clears the process's
    // ignore-Ctrl+C flag.
    unsafe { SetConsoleCtrlHandler(std::ptr::null(), 0) };
}

#[cfg(not(windows))]
fn allow_ctrl_c() {}

pub fn start(mut config: ServerConfig) -> io::Result<ServerHandle> {
    allow_ctrl_c();
    #[cfg(unix)]
    allow_many_files();
    if config.rex_listen.is_empty()
        && let Ok(value) = std::env::var("NEX_REX_LISTEN")
    {
        config.rex_listen = value
            .split(|c: char| c == ',' || c.is_whitespace())
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .collect();
    }
    if matches!(std::env::var("NEX_REX_ALLOW_ANONYMOUS").as_deref(), Ok("1" | "true" | "yes")) {
        config.rex_allow_anonymous = true;
    }
    let rex_listen = config.rex_listen.clone();
    let rex_allow_anonymous = config.rex_allow_anonymous;
    let listener = TcpListener::bind(&config.listen)?;
    let address = listener.local_addr()?.to_string();
    let token = config.token.clone().unwrap_or_else(random_token);
    let host_name = std::env::var("COMPUTERNAME")
        .or_else(|_| std::env::var("HOSTNAME"))
        .unwrap_or_else(|_| "localhost".into());
    let info = ServerInfo {
        version: VERSION.into(),
        protocol: PROTOCOL_VERSION,
        pid: std::process::id(),
        host_name,
        os: format!("{} {}", std::env::consts::OS, std::env::consts::ARCH),
        started_at: now_secs(),
        address: address.clone(),
        default_shell: String::new(),
        clients: 0,
    };
    // A local server starts the shell last chosen in the app.
    let chosen_shell = if config.publish_endpoint { crate::paths::read_shell() } else { None };
    let mut info = info;
    info.default_shell = chosen_shell.clone().or_else(|| config.shell.clone()).unwrap_or_else(default_shell).join(" ");
    let initial = config.initial_session;
    let publish = config.publish_endpoint;
    let state = Arc::new(Mutex::new(State {
        next_id: 0,
        version: 0,
        dirty: false,
        sessions: Vec::new(),
        panes: HashMap::new(),
        clients: HashMap::new(),
        info,
        config,
        chosen_shell,
        token: token.clone(),
        stopping: false,
        weak: None,
    }));
    state.lock().weak = Some(Arc::downgrade(&state));
    if initial {
        let mut st = state.lock();
        if let Err(e) = st.create_session(None, None, None) {
            log::warn!("first session: {e}");
        }
    }
    let stop = Arc::new(AtomicBool::new(false));
    let rex_started = rex::start(&state, &rex_listen, rex_allow_anonymous, stop.clone())?;
    let rex_endpoints = rex_started.endpoints.clone();
    let endpoint = Endpoint {
        address: address.clone(),
        token,
        pid: std::process::id(),
        version: VERSION.into(),
        rex_listeners: rex_endpoints.clone(),
    };
    if publish {
        paths::write_endpoint(&endpoint)?;
    }

    // Model flusher: coalesces changes into one broadcast per tick.
    {
        let weak = Arc::downgrade(&state);
        let stop = stop.clone();
        thread::Builder::new().name("nex-model".into()).spawn(move || {
            let mut last_heartbeat = Instant::now();
            let mut last_proc_poll = Instant::now();
            while !stop.load(Ordering::SeqCst) {
                thread::sleep(Duration::from_millis(16));
                let Some(state) = weak.upgrade() else { break };
                let mut st = state.lock();
                if last_proc_poll.elapsed() > Duration::from_millis(400) && !st.clients.is_empty() {
                    st.refresh_foreground_programs();
                    last_proc_poll = Instant::now();
                }
                // Refresh `last_output_ms` now and then for clients that show
                // ages.
                if last_heartbeat.elapsed() > Duration::from_secs(5) && !st.clients.is_empty() {
                    st.dirty = true;
                    last_heartbeat = Instant::now();
                }
                st.flush_model();
            }
        })?;
    }

    {
        let weak = Arc::downgrade(&state);
        let stop = stop.clone();
        thread::Builder::new().name("nex-accept".into()).spawn(move || {
            for conn in listener.incoming() {
                if stop.load(Ordering::SeqCst) {
                    break;
                }
                let Ok(stream) = conn else { continue };
                let Some(state) = weak.upgrade() else { break };
                let _ = stream.set_nodelay(true);
                thread::spawn(move || serve_client(state, stream));
            }
        })?;
    }

    Ok(ServerHandle {
        state,
        endpoint,
        rex_endpoints,
        stop,
        rex_sockets: rex_started.socket_paths,
    })
}

fn random_token() -> String {
    use rand::RngCore;
    let mut b = [0u8; 24];
    rand::rng().fill_bytes(&mut b);
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn serve_client(state: Arc<Mutex<State>>, stream: TcpStream) {
    let mut reader = BufReader::new(match stream.try_clone() {
        Ok(s) => s,
        Err(_) => return,
    });
    let mut writer = BufWriter::new(stream);
    let hello: Option<ClientMsg> = read_frame(&mut reader).ok().flatten();
    let Some(ClientMsg::Hello { protocol, token, client_name }) = hello else {
        return;
    };
    let reject = |w: &mut BufWriter<TcpStream>, reason: &str| {
        let _ = write_frame(w, &ServerMsg::Rejected { reason: reason.into() });
    };
    {
        let st = state.lock();
        if token != st.token {
            reject(&mut writer, "The server did not accept this client's token.");
            return;
        }
    }
    if protocol != PROTOCOL_VERSION {
        reject(&mut writer, &format!("Protocol {protocol} is not supported; the server speaks {PROTOCOL_VERSION}."));
        return;
    }
    let (tx, rx) = channel::<Frame>();
    let client = {
        let mut st = state.lock();
        let id = st.id();
        st.clients.insert(id, Client { name: client_name, tx: FrameTx::Unbounded(tx.clone()) });
        let mut info = st.info.clone();
        info.clients = st.clients.len() as u32;
        let _ = tx.send(encode(&ServerMsg::Welcome { client: id, info }));
        let _ = tx.send(encode(&ServerMsg::Model(st.model())));
        id
    };
    let alive = Arc::new(AtomicBool::new(true));
    let writer_alive = alive.clone();
    let writer_thread = thread::spawn(move || {
        let mut stream = writer.into_inner().ok();
        while let Ok(frame) = rx.recv() {
            let Some(s) = stream.as_mut() else { break };
            // Coalesce whatever is queued into one write.
            let mut batch: Vec<u8> = Vec::with_capacity(frame.len());
            batch.extend_from_slice(&frame);
            while let Ok(more) = rx.try_recv() {
                batch.extend_from_slice(&more);
                if batch.len() > 1 << 20 {
                    break;
                }
            }
            if s.write_all(&batch).is_err() {
                break;
            }
        }
        writer_alive.store(false, Ordering::SeqCst);
        if let Some(s) = stream {
            let _ = s.shutdown(std::net::Shutdown::Both);
        }
    });
    loop {
        let msg: ClientMsg = match read_frame(&mut reader) {
            Ok(Some(m)) => m,
            _ => break,
        };
        if !alive.load(Ordering::SeqCst) {
            break;
        }
        let mut st = state.lock();
        match msg {
            ClientMsg::Hello { .. } => {}
            ClientMsg::Request { id, request } => {
                let reply = st.handle(client, request);
                // The model goes out before the reply, so a client that
                // acts on the reply already knows the new ids.
                st.flush_model();
                st.send_to(client, &ServerMsg::Reply { id, reply });
            }
            ClientMsg::Attach { pane } => st.attach(client, pane),
            ClientMsg::Detach { pane } => {
                if let Some(p) = st.panes.get_mut(&pane)
                    && p.subscribers.remove(&client)
                {
                    let _ = p.emu.send(EmuCmd::Detach { client });
                }
            }
            ClientMsg::Input { pane, data } => st.input(client, pane, data),
            ClientMsg::Resize { pane, cols, rows } => st.resize(client, pane, cols, rows),
            ClientMsg::Ping { nonce } => st.send_to(client, &ServerMsg::Pong { nonce }),
        }
    }
    let mut st = state.lock();
    st.drop_client(client);
    drop(st);
    drop(tx);
    let _ = writer_thread.join();
}

mod rex;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod bench;

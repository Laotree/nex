//! Nex's demo mode: scripted terminal scenes for recording, each a pane's
//! program (`nex-demo <scene>`). They look like real work, say nothing
//! about the machine they run on, and report what they do with Nex's
//! Program Status Protocol sequence (OSC 7501), so the tabs show working,
//! blocked and done.
//!
//! The demo's project is NSH itself (https://nsh.dev), and its example app,
//! Gallery. Scenes: `agent` (a coding agent working on it), `agent --ask` (one that stops for
//! a permission: Enter answers it), `build` (nsh check, test and package for
//! six platforms), `dev` / `dev --ios` (nsh run, hot reloading), `logs` (an
//! API server), `git`, `top` (a system monitor), `deploy` and `nsh` (what
//! NSH is).

use std::io::{stdout, BufRead, Write};
use std::thread::sleep;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

// ---------------------------------------------------------------------------
// Output

const RESET: &str = "\x1b[0m";
const BOLD: &str = "\x1b[1m";
const DIM: &str = "\x1b[2m";

fn fg(r: u8, g: u8, b: u8) -> String {
    format!("\x1b[38;2;{r};{g};{b}m")
}
fn bg(r: u8, g: u8, b: u8) -> String {
    format!("\x1b[48;2;{r};{g};{b}m")
}

fn green() -> String {
    fg(80, 220, 130)
}
fn blue() -> String {
    fg(110, 170, 255)
}
fn cyan() -> String {
    fg(90, 210, 220)
}
fn yellow() -> String {
    fg(240, 200, 90)
}
fn red() -> String {
    fg(250, 110, 110)
}
fn magenta() -> String {
    fg(200, 140, 250)
}
fn gray() -> String {
    fg(130, 136, 148)
}
fn orange() -> String {
    fg(245, 160, 90)
}

fn out(s: &str) {
    let mut o = stdout().lock();
    o.write_all(s.as_bytes()).ok();
    o.flush().ok();
}

fn line(s: &str) {
    out(&format!("{s}{RESET}\r\n"));
}

fn ms(n: u64) {
    sleep(Duration::from_millis(n));
}

/// Tells Nex what this pane is doing with Rex's Program Status Protocol:
/// `working`, `blocked`, `done`, or `idle`.
fn activity(kind: &str, message: &str) {
    out(&format!("\x1b]7501;state={kind}:app=nex-demo:msg={}\x07", base64(message.as_bytes())));
}

fn base64(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b = [chunk[0], *chunk.get(1).unwrap_or(&0), *chunk.get(2).unwrap_or(&0)];
        let n = ((b[0] as u32) << 16) | ((b[1] as u32) << 8) | b[2] as u32;
        out.push(TABLE[((n >> 18) & 63) as usize] as char);
        out.push(TABLE[((n >> 12) & 63) as usize] as char);
        out.push(if chunk.len() > 1 { TABLE[((n >> 6) & 63) as usize] as char } else { '=' });
        out.push(if chunk.len() > 2 { TABLE[(n & 63) as usize] as char } else { '=' });
    }
    out
}

/// The pane's title.
fn title(t: &str) {
    out(&format!("\x1b]2;{t}\x07"));
}

/// A tiny xorshift: the scenes vary a little, run to run.
struct Rng(u64);
impl Rng {
    fn new() -> Rng {
        let t = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_nanos() as u64).unwrap_or(7);
        Rng(t | 1)
    }
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn range(&mut self, lo: u64, hi: u64) -> u64 {
        lo + self.next() % (hi - lo).max(1)
    }
    fn pick<'a, T>(&mut self, xs: &'a [T]) -> &'a T {
        &xs[self.next() as usize % xs.len()]
    }
}

/// The pane's size in cells.
#[cfg(windows)]
fn size() -> (usize, usize) {
    use windows_sys::Win32::System::Console::{GetConsoleScreenBufferInfo, GetStdHandle, CONSOLE_SCREEN_BUFFER_INFO, STD_OUTPUT_HANDLE};
    unsafe {
        let mut i: CONSOLE_SCREEN_BUFFER_INFO = std::mem::zeroed();
        if GetConsoleScreenBufferInfo(GetStdHandle(STD_OUTPUT_HANDLE), &mut i) != 0 {
            let w = (i.srWindow.Right - i.srWindow.Left + 1).max(20) as usize;
            let h = (i.srWindow.Bottom - i.srWindow.Top + 1).max(8) as usize;
            return (w, h);
        }
    }
    (80, 24)
}

#[cfg(unix)]
fn size() -> (usize, usize) {
    unsafe {
        let mut ws: libc::winsize = std::mem::zeroed();
        if libc::ioctl(1, libc::TIOCGWINSZ, &mut ws) == 0 && ws.ws_col > 0 {
            return (ws.ws_col as usize, ws.ws_row as usize);
        }
    }
    (80, 24)
}

/// A shell prompt in `dir` on `branch`, then `cmd` typed at a person's pace.
fn prompt(rng: &mut Rng, dir: &str, branch: &str, cmd: &str) {
    out(&format!("\r\n{}{BOLD}{dir}{RESET}", blue()));
    if !branch.is_empty() {
        out(&format!(" {}on {}{BOLD}{branch}{RESET}", gray(), magenta()));
    }
    out(&format!("\r\n{}❯{RESET} ", green()));
    if cmd.is_empty() {
        return;
    }
    ms(600);
    for c in cmd.chars() {
        out(&c.to_string());
        ms(rng.range(28, 95));
    }
    ms(350);
    out("\r\n");
}

/// Waits for good, the pane kept open (a scene that has played out).
fn rest() -> ! {
    loop {
        ms(60_000);
    }
}

fn clock(offset: u64) -> String {
    let t = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0) + offset;
    format!("{:02}:{:02}:{:02}", (t / 3600 + 8) % 24, t / 60 % 60, t % 60)
}

// ---------------------------------------------------------------------------
// agent: a coding agent working through tasks

struct Task {
    ask: &'static str,
    steps: &'static [Step],
    answer: &'static str,
}

enum Step {
    Think(u64),
    Tool(&'static str, &'static str, &'static str),
    Say(&'static str),
    Diff(&'static [(char, u32, &'static str)]),
    Permission(&'static str, &'static [&'static str]),
}

const SPIN: [&str; 10] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];
const THINKING: [&str; 6] = ["Thinking", "Reading the code", "Planning", "Pondering", "Working", "Checking"];

fn think(rng: &mut Rng, millis: u64) {
    let word = *rng.pick(&THINKING);
    activity("working", word);
    let start = std::time::Instant::now();
    let mut i = 0;
    while start.elapsed().as_millis() < millis as u128 {
        let secs = start.elapsed().as_secs();
        out(&format!("\r\x1b[2K{}{}{RESET} {}{word}…{RESET} {}({secs}s · esc to interrupt){RESET}", orange(), SPIN[i % 10], orange(), gray()));
        i += 1;
        ms(80);
    }
    out("\r\x1b[2K");
}

fn agent_header(dir: &str) {
    line(&format!("{}{BOLD}◆ agent{RESET}   {}{dir}", orange(), gray()));
}

fn user_says(rng: &mut Rng, text: &str) {
    out(&format!("\r\n{}>{RESET} ", gray()));
    ms(500);
    for c in text.chars() {
        out(&c.to_string());
        ms(rng.range(18, 60));
    }
    ms(300);
    out("\r\n\r\n");
}

fn agent(ask: bool) -> ! {
    let mut rng = Rng::new();
    let dir = if ask { "~/work/atlas-api" } else { "~/work/nsh" };
    title("agent");
    agent_header(dir);
    let tasks: &[Task] = if ask { &ASK_TASKS } else { &TASKS };
    let mut n = 0;
    loop {
        let task = &tasks[n % tasks.len()];
        user_says(&mut rng, task.ask);
        for step in task.steps {
            match step {
                Step::Think(t) => think(&mut rng, *t),
                Step::Tool(name, arg, result) => {
                    line(&format!("{}●{RESET} {BOLD}{name}{RESET}({arg})", green()));
                    ms(rng.range(300, 700));
                    line(&format!("  {}⎿  {result}", gray()));
                    out("\r\n");
                    ms(rng.range(200, 500));
                }
                Step::Say(text) => {
                    for (i, l) in wrap(text, size().0.saturating_sub(3)).iter().enumerate() {
                        line(&if i == 0 { format!("● {l}") } else { format!("  {l}") });
                    }
                    out("\r\n");
                    ms(700);
                }
                Step::Diff(lines) => {
                    let room = size().0.saturating_sub(10);
                    for (kind, no, text) in lines.iter() {
                        let mark = match kind {
                            '+' => green(),
                            '-' => red(),
                            _ => gray(),
                        };
                        let shown: String = text.chars().take(room).collect();
                        line(&format!("  {}{no:>3}{RESET} {mark}{kind}{RESET} {shown}", gray()));
                        ms(rng.range(40, 120));
                    }
                    out("\r\n");
                    ms(400);
                }
                Step::Permission(file, preview) => {
                    let room = size().0.saturating_sub(6);
                    line(&format!("{}{BOLD}Edit file{RESET}  {file}", orange()));
                    for p in preview.iter() {
                        let shown: String = p.chars().take(room).collect();
                        line(&format!("  {}+{RESET} {shown}", green()));
                    }
                    out("\r\n");
                    line("Do you want to make this edit?");
                    line(&format!("{}❯ 1. Yes{RESET}", cyan()));
                    line("  2. Yes, and don't ask again this session");
                    line("  3. No, and tell the agent what to do");
                    activity("blocked", &format!("Allow edit to {file}?"));
                    let mut s = String::new();
                    std::io::stdin().lock().read_line(&mut s).ok();
                    out("\r\n");
                    activity("working", "Editing");
                }
            }
        }
        for (i, l) in wrap(task.answer, size().0.saturating_sub(3)).iter().enumerate() {
            line(&if i == 0 { format!("{}✓{RESET} {l}", green()) } else { format!("  {l}") });
        }
        activity("done", task.answer);
        n += 1;
        if ask && n >= tasks.len() {
            out(&format!("\r\n{}>{RESET} ", gray()));
            rest();
        }
        ms(9000);
    }
}

const TASKS: [Task; 2] = [
    Task {
        ask: "Add a Settings window with a dark mode switch",
        steps: &[
            Step::Think(1800),
            Step::Tool("Read", "App.tsx", "Read 96 lines"),
            Step::Tool("Search", "pattern: \"nsh/desktop\"", "Found 2 files"),
            Step::Think(1400),
            Step::Say("NSH's <Window> opens a native window on each desktop. I'll add one for Settings."),
            Step::Tool("Write", "src/Settings.tsx", "Wrote 38 lines"),
            Step::Diff(&[
                ('+', 12, "<Window id=\"settings\" title=\"Settings\">"),
                ('+', 13, "  <Text>Dark mode</Text>"),
                ('+', 14, "  <Switch checked={dark()} onChange={setDark} />"),
                ('+', 15, "</Window>"),
            ]),
            Step::Think(1200),
            Step::Tool("Bash", "nsh check && nsh test", "✓ 24 tests: 24 passed, 0 failed (6.8s)"),
        ],
        answer: "Settings opens in its own native window: AppKit on macOS, Win32 on Windows, GTK on Linux.",
    },
    Task {
        ask: "Run it on iOS and Android too",
        steps: &[
            Step::Think(1500),
            Step::Tool("Read", "nsh.json", "Read 18 lines"),
            Step::Say("Same TSX: NSH draws it with UIKit on iOS and Android's own views on Android."),
            Step::Tool("Bash", "nsh run --target ios", "✓ Gallery running on the iPhone 16 Pro simulator"),
            Step::Tool("Bash", "nsh run --target android", "✓ Gallery running on the Pixel 9 emulator"),
            Step::Think(1000),
            Step::Tool("Update", "src/Settings.tsx", "Updated with 1 addition and 1 removal"),
            Step::Diff(&[('-', 12, "<Window id=\"settings\" title=\"Settings\">"), ('+', 12, "<Sheet open={open()} onClose={close}>")]),
        ],
        answer: "Gallery runs on iOS, Android, macOS, Windows and Linux from one codebase.",
    },
];

const ASK_TASKS: [Task; 1] = [Task {
    ask: "Add a last_seen_at column to users and backfill it",
    steps: &[
        Step::Think(1700),
        Step::Tool("Read", "src/db/schema.sql", "Read 136 lines"),
        Step::Tool("Search", "pattern: \"last_login\"", "Found 5 files"),
        Step::Think(1300),
        Step::Say("I'll add the column with a migration and backfill it from sessions."),
        Step::Permission(
            "migrations/0042_last_seen.sql",
            &["ALTER TABLE users ADD COLUMN last_seen_at timestamptz;", "UPDATE users SET last_seen_at = s.max_at FROM ..."],
        ),
        Step::Tool("Write", "migrations/0042_last_seen.sql", "Wrote 12 lines"),
        Step::Tool("Bash", "make migrate", "Applied 0042_last_seen (380 ms)"),
    ],
    answer: "users.last_seen_at is in and backfilled for 48,210 rows.",
}];

// ---------------------------------------------------------------------------
// package: nsh check, nsh test, nsh package

const NSH_TESTS: [&str; 10] = [
    "tests/settings.test.tsx › opens Settings in its own window",
    "tests/settings.test.tsx › the switch turns dark mode on",
    "tests/dashboard.test.tsx › shows this week's numbers",
    "tests/dashboard.test.tsx › the chart follows the range",
    "tests/sidebar.test.tsx › collapses to icons when narrow",
    "tests/search.test.tsx › finds projects as you type",
    "tests/search.test.tsx › Escape clears the query",
    "tests/sync.test.tsx › works offline and catches up",
    "tests/a11y.test.tsx › every button has a label",
    "tests/keys.test.tsx › Cmd+K opens the palette",
];

const TARGETS: [(&str, &str, &str); 6] = [
    ("macos", "Gallery.app", "21.4 MB"),
    ("windows", "Gallery.msix", "18.9 MB"),
    ("linux", "gallery.AppImage", "24.1 MB"),
    ("ios", "Gallery.ipa", "16.2 MB"),
    ("android", "gallery.apk", "19.7 MB"),
    ("web", "gallery/ (static site)", "3.8 MB"),
];

fn ok(text: &str, took: &str) {
    line(&format!("{}✓{RESET} {text} {}({took}){RESET}", green(), gray()));
}

fn build() -> ! {
    let mut rng = Rng::new();
    title("nsh");
    prompt(&mut rng, "~/work/nsh", "main", "nsh check && nsh test");
    activity("working", "nsh test");
    ms(900);
    ok("checked gallery-native", "3.2s");
    ms(1400);
    ok("built 2 Rust crates", "8.1s");
    ms(300);
    ok("bundled App.tsx (212480 B in 41.3 ms)", "0.1s");
    for t in NSH_TESTS.iter() {
        ms(rng.range(250, 700));
        line(&format!("{}✓{RESET} {t} {}({}ms){RESET}", green(), gray(), rng.range(80, 900)));
    }
    line(&format!("{}✓{RESET} {BOLD}24 tests: 24 passed, 0 failed{RESET} {}(6.8s){RESET}", green(), gray()));
    activity("done", "Tests passed");
    ms(2500);
    for (target, file, size) in TARGETS.iter() {
        prompt(&mut rng, "~/work/nsh", "main", &format!("nsh package --target {target}"));
        activity("working", &format!("Packaging for {target}"));
        ms(rng.range(1400, 3200));
        line(&format!("{}✓{RESET} packaged {BOLD}{file}{RESET} {}→ .nsh/out/{target} · {size}{RESET}", green(), gray()));
    }
    activity("done", "Packaged for 6 platforms");
    out("\r\n");
    line(&format!("{}One codebase, six platforms, each with its own native UI.{RESET}", cyan()));
    prompt(&mut rng, "~/work/nsh", "main", "");
    rest();
}

// ---------------------------------------------------------------------------
// dev: nsh run, hot reloading (`dev` on Windows, `dev --ios` on a simulator)

const EDITS: [&str; 6] = ["src/Settings.tsx", "src/pages/Dashboard.tsx", "src/ui/Sidebar.tsx", "src/ui/theme.ts", "App.tsx", "src/pages/Search.tsx"];

fn dev(ios: bool) -> ! {
    let mut rng = Rng::new();
    title(if ios { "nsh run --target ios" } else { "nsh run" });
    prompt(&mut rng, "~/work/nsh", "main", if ios { "nsh run --target ios" } else { "nsh run" });
    ms(800);
    if ios {
        ok("built the iOS host", "11.4s");
        ms(600);
        ok("booted iPhone 16 Pro (iOS 26.1)", "4.2s");
    } else {
        ok("checked gallery-native", "1.1s");
        ms(400);
        ok("built 2 Rust crates", "2.9s");
    }
    ms(300);
    ok("bundled App.tsx (212480 B in 41.3 ms)", "0.1s");
    let host = if ios { "UIKit" } else { "Win32" };
    line(&format!("{}▸{RESET} Gallery is running {}({host}), edits reload{RESET}", blue(), gray()));
    out("\r\n");
    ms(if ios { 3200 } else { 2000 });
    loop {
        let f = *rng.pick(&EDITS);
        line(&format!("{}{}{RESET} {}↻{RESET} {f} {}reloaded in {}ms{RESET}", gray(), clock(0), cyan(), gray(), rng.range(18, 64)));
        if rng.range(0, 4) == 0 {
            line(&format!("{}{}{RESET} {}log{RESET}  settings: dark mode {}", gray(), clock(0), magenta(), if rng.range(0, 2) == 0 { "on" } else { "off" }));
        }
        ms(rng.range(4000, 9000));
    }
}

// ---------------------------------------------------------------------------
// nsh: what NSH is (Nex is built with it)

/// `text` broken between words into lines of at most `width`.
fn wrap(text: &str, width: usize) -> Vec<String> {
    let mut lines = vec![String::new()];
    for word in text.split(' ') {
        let last = lines.last_mut().unwrap();
        if !last.is_empty() && last.chars().count() + 1 + word.chars().count() > width {
            lines.push(word.to_string());
        } else {
            if !last.is_empty() {
                last.push(' ');
            }
            last.push_str(word);
        }
    }
    lines
}

/// Draws the introduction, as much of it as a pane of this size shows: the
/// name, what it is and where to find it first.
fn introduce(cols: usize, rows: usize) {
    const LOGO: [&str; 6] = [
        "███╗   ██╗███████╗██╗  ██╗",
        "████╗  ██║██╔════╝██║  ██║",
        "██╔██╗ ██║███████╗███████║",
        "██║╚██╗██║╚════██║██╔══██║",
        "██║ ╚████║███████║██║  ██║",
        "╚═╝  ╚═══╝╚══════╝╚═╝  ╚═╝",
    ];
    const PLATFORMS: [(&str, &str); 7] = [
        ("iOS", "UIKit, CoreText"),
        ("Android", "Android views"),
        ("macOS", "AppKit, CoreText"),
        ("Windows", "Win32, DirectWrite"),
        ("Linux", "GTK 4, Pango"),
        ("Web", "HTML, CSS"),
        ("Terminal", "ratatui"),
    ];
    out("\x1b[2J\x1b[H");
    let width = cols.saturating_sub(4).clamp(20, 72);
    let about = wrap("A native UI framework for iOS, Android, macOS, Windows, Linux and the web. Write the app in TSX, extend it with Rust.", width);
    // The blank lines between the parts count too.
    let mut left = rows.saturating_sub(about.len() + 5);
    if left >= LOGO.len() + 1 && cols >= 30 {
        left -= LOGO.len() + 1;
        for (i, l) in LOGO.iter().enumerate() {
            let t = i as u32 * 255 / 5;
            line(&format!("  {}{l}", fg((60 + t * 60 / 255) as u8, (230 - t * 40 / 255) as u8, (140 + t * 100 / 255) as u8)));
            ms(50);
        }
        out("\r\n");
    }
    line(&format!("  {BOLD}Native Shell{RESET}  {}Build once, native everywhere.", green()));
    for l in about {
        line(&format!("  {}{l}", gray()));
    }
    out("\r\n");
    line(&format!("  {}{BOLD}\x1b]8;;https://nsh.dev\x1b\\https://nsh.dev\x1b]8;;\x1b\\{RESET}", blue()));
    if left >= PLATFORMS.len() + 1 {
        left -= PLATFORMS.len() + 1;
        out("\r\n");
        for (p, how) in PLATFORMS.iter() {
            line(&format!("  {}{p:<10}{RESET}{how}", cyan()));
            ms(40);
        }
    }
    if left >= 2 {
        out("\r\n");
        out(&format!("  {}Nex, this terminal, is built with NSH.{RESET}", yellow()));
    }
}

fn about() -> ! {
    title("nsh.dev");
    out("\x1b[?25l");
    // The pane takes its place after the scene starts, and the window may be resized.
    let mut drawn = (0, 0);
    loop {
        let now = size();
        if now != drawn {
            ms(400);
            if size() == now {
                introduce(now.0, now.1);
                drawn = now;
            }
        }
        ms(200);
    }
}

// ---------------------------------------------------------------------------
// logs: a dev server

const ROUTES: [(&str, &str); 14] = [
    ("GET", "/api/health"), ("GET", "/api/dashboard"), ("GET", "/api/search?q=invoices"), ("GET", "/api/search?q=team"),
    ("GET", "/api/users/me"), ("POST", "/api/events"), ("GET", "/api/projects"), ("PATCH", "/api/projects/42"),
    ("GET", "/api/teams/7/members"), ("POST", "/api/search/reindex"), ("POST", "/api/auth/refresh"),
    ("GET", "/api/notifications"), ("DELETE", "/api/sessions/17"), ("GET", "/api/billing/usage"),
];

fn logs() -> ! {
    let mut rng = Rng::new();
    title("atlas-api");
    prompt(&mut rng, "~/work/atlas-api", "main", "cargo run --release");
    line(&format!("{}{BOLD}    Finished{RESET} `release` profile [optimized] target(s) in 0.21s", green()));
    line(&format!("{}{BOLD}     Running{RESET} `target/release/atlas-api`", green()));
    line(&format!("{}{}{RESET} {}INFO{RESET} atlas_api: listening on {}http://0.0.0.0:8080{RESET}", gray(), clock(0), green(), cyan()));
    line(&format!("{}{}{RESET} {}INFO{RESET} atlas_api::db: pool ready (16 connections)", gray(), clock(0), green()));
    ms(1200);
    loop {
        let (method, path) = *rng.pick(&ROUTES);
        let roll = rng.range(0, 100);
        let status = if roll < 84 { if method == "POST" { 201 } else { 200 } } else if roll < 92 { 304 } else if roll < 97 { 404 } else { 429 };
        let sc = match status {
            200 | 201 => green(),
            304 => cyan(),
            404 => yellow(),
            _ => red(),
        };
        let mc = match method {
            "GET" => blue(),
            "POST" => magenta(),
            "PATCH" => yellow(),
            _ => red(),
        };
        let took = rng.range(4, 140);
        line(&format!("{}{}{RESET} {mc}{method:<6}{RESET} {path} {sc}{status}{RESET} {}{took}ms", gray(), clock(0), gray()));
        ms(rng.range(140, 1100));
    }
}

// ---------------------------------------------------------------------------
// git

fn git() -> ! {
    let mut rng = Rng::new();
    title("git");
    prompt(&mut rng, "~/work/nsh", "main", "git log --oneline --graph -12");
    let y = yellow();
    let log: [(&str, &str, &str); 12] = [
        ("*", "3f9c2a1", "settings: Open Settings in a window of its own"),
        ("*", "8b1e0d4", "mobile: Show Settings as a sheet on phones"),
        ("*", "c41d7e9", "release: NSH 0.10"),
        ("*", "77a02bf", "Merge pull request #214 from feature/android"),
        ("|\\", "", ""),
        ("| *", "e0b9f13", "android: Package an .apk with nsh package"),
        ("| *", "5d2c8a0", "android: Use the system back gesture"),
        ("|/", "", ""),
        ("*", "a91f4c6", "sync: Catch up after working offline"),
        ("*", "2be7d58", "native: Add a Rust module for the file index"),
        ("*", "f03a1c2", "ci: Run nsh test on every platform"),
        ("*", "64e8b07", "gallery: Start the example app with nsh init"),
    ];
    for (i, (graph, hash, msg)) in log.iter().enumerate() {
        ms(50);
        if hash.is_empty() {
            line(&format!("{}{graph}", red()));
            continue;
        }
        let deco = match i {
            0 => format!(" {}({}{BOLD}HEAD -> {}main{}, {}origin/main{}){RESET}", y, cyan(), green(), y, red(), y),
            3 => format!(" {}({}tag: {BOLD}v0.10.0{RESET}{}){RESET}", y, y, y),
            _ => String::new(),
        };
        line(&format!("{}{graph}{RESET} {y}{hash}{RESET}{deco} {msg}", red()));
    }
    prompt(&mut rng, "~/work/nsh", "main", "git status -sb");
    line(&format!("## {}main{RESET}...{}origin/main{RESET} [ahead {}2{RESET}]", green(), red(), green()));
    line(&format!(" {}M{RESET} src/Settings.tsx", red()));
    line(&format!(" {}M{RESET} nsh.json", red()));
    line(&format!("{}??{RESET} tests/settings.test.tsx", red()));
    prompt(&mut rng, "~/work/nsh", "main", "");
    rest();
}

// ---------------------------------------------------------------------------
// top: a system monitor

fn bar(rng_pct: f64, width: usize) -> String {
    let filled = ((rng_pct / 100.0) * width as f64).round() as usize;
    let filled = filled.min(width);
    let c = if rng_pct > 80.0 { red() } else if rng_pct > 50.0 { yellow() } else { green() };
    format!("{c}{}{RESET}{}{}{RESET}", "|".repeat(filled), gray(), " ".repeat(width - filled))
}

fn top() -> ! {
    let mut rng = Rng::new();
    title("top");
    out("\x1b[?1049h\x1b[?25l");
    let mut cores = [22.0f64; 8];
    let mut procs: Vec<(u32, &str, f64, f64, &str)> = vec![
        (4821, "dev", 38.0, 4.1, "node vite"),
        (1290, "dev", 24.0, 2.2, "rust-analyzer"),
        (3307, "dev", 18.0, 1.4, "cargo build --release"),
        (912, "postgres", 9.0, 3.8, "postgres: writer"),
        (5410, "dev", 7.0, 6.3, "nexd"),
        (771, "redis", 3.0, 0.9, "redis-server *:6379"),
        (6022, "dev", 5.0, 2.7, "node vitest --watch"),
        (213, "root", 1.0, 0.3, "containerd"),
        (6104, "dev", 2.0, 1.1, "agent"),
        (95, "root", 0.4, 0.1, "systemd-journald"),
        (1402, "dev", 0.8, 0.6, "ssh-agent"),
        (3011, "dev", 1.2, 1.9, "esbuild --service"),
        (2210, "dev", 0.5, 0.2, "git fsmonitor--daemon"),
        (402, "root", 0.3, 0.2, "sshd"),
    ];
    let mut tick = 0u64;
    loop {
        let (cols, rows) = size();
        for c in cores.iter_mut() {
            *c = (*c + rng.range(0, 31) as f64 - 15.0).clamp(3.0, 97.0);
        }
        for p in procs.iter_mut() {
            p.2 = (p.2 * 0.7 + rng.range(0, (p.2 as u64 + 6) * 10) as f64 / 10.0 * 0.3).clamp(0.0, 99.0);
        }
        let mut s = String::from("\x1b[H");
        let load = |base: f64, r: &mut Rng| base + r.range(0, 60) as f64 / 100.0;
        s += &format!(
            " {}{BOLD}nsh-dev{RESET}  {}up 3 days, 4:{:02}{RESET}   load {:.2} {:.2} {:.2}\x1b[K\r\n\x1b[K\r\n",
            cyan(),
            gray(),
            (12 + tick / 75) % 60,
            load(2.0, &mut rng),
            load(1.7, &mut rng),
            load(1.5, &mut rng)
        );
        let half = (cols.saturating_sub(4)) / 2;
        let bw = half.saturating_sub(12).max(6);
        for r in 0..4 {
            let a = cores[r];
            let b = cores[r + 4];
            s += &format!(
                " {}{r:>2}{RESET}[{}{}{:>5.1}%{RESET}]  {}{:>2}{RESET}[{}{}{:>5.1}%{RESET}]\x1b[K\r\n",
                cyan(), bar(a, bw), gray(), a, cyan(), r + 4, bar(b, bw), gray(), b
            );
        }
        let mem = 61.0 + (tick % 20) as f64 * 0.2;
        s += &format!(" {}Mem{RESET}[{}{}{:.1}G/32.0G{RESET}]\x1b[K\r\n", cyan(), bar(mem, (half * 2).saturating_sub(16).max(6)), gray(), mem * 0.32);
        s += &format!(" {}Swp{RESET}[{}{}0.0K/2.0G{RESET}]\x1b[K\r\n", cyan(), bar(0.0, (half * 2).saturating_sub(16).max(6)), gray());
        s += &format!(" {}Tasks:{RESET} 214, 1 running   {}Threads:{RESET} 1,182\x1b[K\r\n\x1b[K\r\n", cyan(), cyan());
        let head = format!("{:>7} {:<9} {:>5} {:>5} {:>9}  {}", "PID", "USER", "CPU%", "MEM%", "TIME+", "COMMAND");
        s += &format!("{}{BOLD}{head:<cols$}{RESET}\r\n", bg(40, 120, 80), cols = cols);
        let mut sorted = procs.clone();
        sorted.sort_by(|a, b| b.2.partial_cmp(&a.2).unwrap());
        let room = rows.saturating_sub(12);
        for (i, (pid, user, cpu, mem, cmd)) in sorted.iter().enumerate().take(room) {
            let t = (tick + *pid as u64) / 4;
            let row = format!("{pid:>7} {user:<9} {cpu:>5.1} {mem:>5.1} {:>3}:{:02}.{:02}  {cmd}", t / 60, t % 60, (pid * 7) % 100);
            let row: String = row.chars().take(cols).collect();
            let color = if i == 0 { format!("{BOLD}") } else if *user == "root" { gray() } else { String::new() };
            s += &format!("{color}{row}{RESET}\x1b[K\r\n");
        }
        s += "\x1b[J";
        out(&s);
        tick += 1;
        ms(900);
    }
}

// ---------------------------------------------------------------------------
// deploy

fn progress(label: &str, secs: u64, rng: &mut Rng) {
    let (cols, _) = size();
    let w = cols.saturating_sub(label.chars().count() + 14).clamp(10, 40);
    let steps = 40;
    for i in 0..=steps {
        let done = w * i / steps;
        out(&format!(
            "\r\x1b[2K  {label} {}{}{RESET}{}{}{RESET} {:>3}%",
            cyan(),
            "━".repeat(done),
            gray(),
            "━".repeat(w - done),
            i * 100 / steps
        ));
        ms(secs * 1000 / steps as u64 + rng.range(0, 40));
    }
    out("\r\n");
}

fn deploy() -> ! {
    let mut rng = Rng::new();
    title("deploy");
    prompt(&mut rng, "~/work/infra", "main", "./deploy.sh production");
    activity("working", "Deploying to production");
    out("\r\n");
    line(&format!("{}▸{RESET} {BOLD}Packaging the web app{RESET} {}nsh package --target web{RESET}", blue(), gray()));
    progress("bundle", 3, &mut rng);
    line(&format!("{}✓{RESET} packaged gallery/ {}(static site, 3.8 MB){RESET}", green(), gray()));
    out("\r\n");
    line(&format!("{}▸{RESET} {BOLD}Building image{RESET} atlas-api:2026.12.16-3f9c2a1", blue()));
    progress("layers", 4, &mut rng);
    line(&format!("{}✓{RESET} Pushed to registry {}(212 MB){RESET}", green(), gray()));
    out("\r\n");
    line(&format!("{}▸{RESET} {BOLD}Migrating{RESET} the database", blue()));
    ms(1400);
    line(&format!("{}✓{RESET} 0042_last_seen applied {}(380 ms){RESET}", green(), gray()));
    out("\r\n");
    line(&format!("{}▸{RESET} {BOLD}Rolling out{RESET} deployment/nsh-web {}(6 replicas){RESET}", blue(), gray()));
    for i in 1..=6 {
        ms(rng.range(900, 1700));
        line(&format!("  {}Waiting for rollout:{RESET} {i} of 6 updated replicas are available", gray()));
    }
    line(&format!("{}✓{RESET} Rollout complete", green()));
    out("\r\n");
    line(&format!("{}▸{RESET} {BOLD}Smoke tests{RESET}", blue()));
    for t in ["GET /healthz", "GET /api/search?q=ping", "POST /api/auth/refresh", "GET /dashboard"] {
        ms(rng.range(300, 700));
        line(&format!("  {}✓{RESET} {t} {}{}ms{RESET}", green(), gray(), rng.range(18, 90)));
    }
    out("\r\n");
    line(&format!("{}{BOLD}✓ Deployed to production in 1m 12s{RESET}", green()));
    activity("done", "Deployed to production");
    prompt(&mut rng, "~/work/infra", "main", "");
    rest();
}

// ---------------------------------------------------------------------------

fn ask_flag(args: &[String], flag: &str) -> bool {
    args.iter().any(|a| a == flag)
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let scene = args.first().map(String::as_str).unwrap_or("");
    let ask = ask_flag(&args, "--ask");
    match scene {
        "agent" => agent(ask),
        "build" => build(),
        "dev" => dev(ask_flag(&args, "--ios")),
        "nsh" => about(),
        "logs" => logs(),
        "git" => git(),
        "top" => top(),
        "deploy" => deploy(),
        _ => {
            eprintln!("usage: nex-demo <agent [--ask] | build | dev [--ios] | logs | git | top | deploy | nsh>");
            std::process::exit(2);
        }
    }
}

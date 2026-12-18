//! A scanner for Rex's own operating system command, program status
//! (OSC 7501), which libghostty does not know. It also reads the other
//! commands Rex cares about (directory, prompt marks, notifications,
//! progress) for tests and tools; the server takes those from libghostty.
//! It sees the bytes in chunks split anywhere and keeps only what it needs.

/// A state in a program status report (OSC 7501). `Clear` removes the
/// record named by its id (and every child record) instead of storing one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StatusState {
    Idle,
    Working,
    Done,
    Blocked,
    Error,
    Clear,
}

/// Why a blocked program waits for the user.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StatusKind {
    Permission,
    Question,
    Auth,
}

/// One validated OSC 7501 report.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StatusReport {
    pub state: StatusState,
    pub id: Option<String>,
    pub kind: Option<StatusKind>,
    pub progress: Option<u8>,
    pub app: Option<String>,
    pub title: Option<String>,
    pub message: Option<String>,
}

/// An OSC the server acts on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Osc {
    /// OSC 7: `file://host/path`.
    Cwd(String),
    /// OSC 133 A (prompt start) or B (command start ends the prompt).
    PromptStart,
    CommandStart,
    /// OSC 133 D: a command finished with this code.
    CommandEnd(Option<i32>),
    /// OSC 9 (body) and OSC 777;notify;title;body.
    Notify { title: Option<String>, body: String },
    /// OSC 9;4;state;percent. `None` hides progress.
    Progress(Option<u8>),
    /// OSC 7501;state=... (Rex Program Status Protocol).
    ProgramStatus(StatusReport),
    /// OSC 7501;? feature query; `bel` is the terminator it used, so the
    /// reply can end the same way.
    ProgramStatusQuery { bel: bool },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum State {
    Ground,
    Esc,
    Osc,
    OscEsc,
}

/// Longest OSC payload kept; longer ones (an inline image) are skipped.
const MAX_PAYLOAD: usize = 8 * 1024;
/// The protocol's limit for one complete OSC 7501 sequence, ESC through ST.
const MAX_STATUS_SEQUENCE: usize = 4096;

#[derive(Debug)]
pub struct OscScanner {
    state: State,
    buf: Vec<u8>,
    overflow: bool,
}

impl Default for OscScanner {
    fn default() -> Self {
        Self::new()
    }
}

impl OscScanner {
    pub fn new() -> Self {
        Self { state: State::Ground, buf: Vec::new(), overflow: false }
    }

    /// Scans `bytes`, pushing every recognised OSC to `out`.
    pub fn scan(&mut self, bytes: &[u8], out: &mut Vec<Osc>) {
        let mut i = 0;
        while i < bytes.len() {
            if self.state == State::Ground {
                // Text between escapes is most of the output: skip to the
                // next ESC eight bytes at a time.
                match find_esc(&bytes[i..]) {
                    Some(k) => i += k,
                    None => return,
                }
            }
            let b = bytes[i];
            i += 1;
            match self.state {
                State::Ground => {
                    // Only the 7-bit form: a C1 OSC byte is part of UTF-8 text.
                    if b == 0x1b {
                        self.state = State::Esc;
                    }
                }
                State::Esc => {
                    if b == b']' {
                        self.state = State::Osc;
                        self.buf.clear();
                        self.overflow = false;
                    } else if b == 0x1b {
                        self.state = State::Esc;
                    } else {
                        self.state = State::Ground;
                    }
                }
                State::Osc => match b {
                    0x07 => self.finish(out, true),
                    0x1b => self.state = State::OscEsc,
                    0x18 | 0x1a => self.state = State::Ground,
                    _ => self.push(b),
                },
                State::OscEsc => {
                    if b == b'\\' {
                        self.finish(out, false);
                    } else {
                        // ESC inside an OSC that is not ST: abandon it, as
                        // terminals do, and treat this as a new escape.
                        self.state = if b == b']' {
                            self.buf.clear();
                            self.overflow = false;
                            State::Osc
                        } else {
                            State::Ground
                        };
                    }
                }
            }
        }
    }

    fn push(&mut self, b: u8) {
        if self.buf.len() < MAX_PAYLOAD {
            self.buf.push(b);
        } else {
            self.overflow = true;
        }
    }

    fn finish(&mut self, out: &mut Vec<Osc>, bel: bool) {
        self.state = State::Ground;
        if self.overflow {
            return;
        }
        let text = String::from_utf8_lossy(&self.buf).into_owned();
        let seq_len = 2 + self.buf.len() + if bel { 1 } else { 2 };
        if let Some(osc) = parse(&text, bel, seq_len) {
            out.push(osc);
        }
    }
}

/// The index of the first ESC in `s`.
fn find_esc(s: &[u8]) -> Option<usize> {
    const LO: u64 = 0x0101_0101_0101_0101;
    const HI: u64 = 0x8080_8080_8080_8080;
    const ESC: u64 = 0x1b * LO;
    let mut i = 0;
    while i + 8 <= s.len() {
        let x = u64::from_le_bytes(s[i..i + 8].try_into().unwrap()) ^ ESC;
        // The lowest flagged byte is the first one equal to ESC.
        let t = x.wrapping_sub(LO) & !x & HI;
        if t != 0 {
            return Some(i + (t.trailing_zeros() / 8) as usize);
        }
        i += 8;
    }
    s[i..].iter().position(|&b| b == 0x1b).map(|k| i + k)
}

fn parse(text: &str, bel: bool, seq_len: usize) -> Option<Osc> {
    let (code, rest) = text.split_once(';').unwrap_or((text, ""));
    match code {
        "7" => parse_cwd(rest).map(Osc::Cwd),
        "133" => {
            let mut parts = rest.split(';');
            match parts.next()? {
                "A" => Some(Osc::PromptStart),
                "B" => Some(Osc::CommandStart),
                "C" => None,
                "D" => Some(Osc::CommandEnd(parts.next().and_then(|c| c.parse().ok()))),
                _ => None,
            }
        }
        "9" => {
            if let Some(progress) = rest.strip_prefix("4;") {
                let mut parts = progress.split(';');
                let state: u8 = parts.next()?.parse().ok()?;
                let pct: Option<u8> = parts.next().and_then(|p| p.parse().ok());
                return Some(Osc::Progress(match state {
                    0 => None,
                    // 1 normal, 2 error, 3 indeterminate, 4 paused.
                    3 => Some(pct.unwrap_or(0).min(100)),
                    _ => Some(pct.unwrap_or(0).min(100)),
                }));
            }
            // ConEmu's other OSC 9 forms are numbers; a notification is text.
            if rest.is_empty() || rest.split(';').next().is_some_and(|p| p.parse::<u32>().is_ok()) {
                return None;
            }
            Some(Osc::Notify { title: None, body: rest.to_owned() })
        }
        "777" => {
            let mut parts = rest.splitn(3, ';');
            if parts.next()? != "notify" {
                return None;
            }
            let title = parts.next().map(str::to_owned).filter(|t| !t.is_empty());
            let body = parts.next().unwrap_or_default().to_owned();
            Some(Osc::Notify { title, body })
        }
        "7501" => parse_program_status(rest, bel, seq_len),
        _ => None,
    }
}

/// The reply to an OSC 7501 query, ended the way the query was.
pub fn program_status_query_reply(bel: bool) -> Vec<u8> {
    let mut out = b"\x1b]7501;?:states=idle,working,done,blocked,error:kinds=permission,question,auth".to_vec();
    if bel {
        out.push(0x07);
    } else {
        out.extend_from_slice(b"\x1b\\");
    }
    out
}

/// Parses `state=working:msg=...` (the body after `7501;`) or `?`.
fn parse_program_status(rest: &str, bel: bool, seq_len: usize) -> Option<Osc> {
    if rest.trim() == "?" {
        return Some(Osc::ProgramStatusQuery { bel });
    }
    if seq_len > MAX_STATUS_SEQUENCE {
        return None;
    }
    let mut state: Option<StatusState> = None;
    let mut id: Option<String> = None;
    let mut kind: Option<StatusKind> = None;
    let mut progress: Option<u8> = None;
    let mut app: Option<String> = None;
    let mut title: Option<String> = None;
    let mut message: Option<String> = None;
    for pair in rest.split(':') {
        let pair = pair.trim();
        let Some((key, value)) = pair.split_once('=') else { continue };
        let key = key.trim();
        let value = value.trim();
        if key.is_empty() || !key.bytes().all(|b| b.is_ascii_lowercase()) {
            continue;
        }
        if key.len() > 16 {
            return None;
        }
        if !valid_value(value) {
            continue;
        }
        match key {
            "state" => {
                state = Some(match value {
                    "idle" => StatusState::Idle,
                    "working" => StatusState::Working,
                    "done" => StatusState::Done,
                    "blocked" => StatusState::Blocked,
                    "error" => StatusState::Error,
                    "clear" => StatusState::Clear,
                    _ => return None,
                });
            }
            "id" => {
                if !valid_id(value) {
                    return None;
                }
                id = Some(value.to_owned());
            }
            "kind" => {
                kind = match value {
                    "permission" => Some(StatusKind::Permission),
                    "question" => Some(StatusKind::Question),
                    "auth" => Some(StatusKind::Auth),
                    _ => None,
                };
            }
            "progress" => {
                progress = value.parse::<u8>().ok().filter(|p| *p <= 100);
            }
            "app" => {
                app = valid_app(value).then(|| value.to_owned());
            }
            "title" => {
                let text = decode_text(value, 256, 192)?;
                title = (!text.is_empty()).then_some(text);
            }
            "msg" => {
                let text = decode_text(value, 2732, 2048)?;
                message = (!text.is_empty()).then_some(text);
            }
            _ => {}
        }
    }
    let state = state?;
    if state != StatusState::Blocked {
        kind = None;
    }
    if !matches!(state, StatusState::Working | StatusState::Blocked) {
        progress = None;
    }
    Some(Osc::ProgramStatus(StatusReport { state, id, kind, progress, app, title, message }))
}

/// The protocol's value character set: `[A-Za-z0-9_.,+/=-]*`.
fn valid_value(value: &str) -> bool {
    value.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b',' | b'+' | b'/' | b'=' | b'-'))
}

/// `segment ("/" segment)*`, each 1–32 bytes of `[A-Za-z0-9_.+-]`, at most
/// 8 levels and 128 bytes in all.
fn valid_id(id: &str) -> bool {
    if id.is_empty() || id.len() > 128 {
        return false;
    }
    let mut levels = 0;
    for segment in id.split('/') {
        levels += 1;
        if levels > 8 || segment.is_empty() || segment.len() > 32 {
            return false;
        }
        if !segment.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'+' | b'-')) {
            return false;
        }
    }
    true
}

fn valid_app(app: &str) -> bool {
    !app.is_empty()
        && app.len() <= 32
        && app.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'+' | b'-'))
}

/// Standard base64 of UTF-8 text, with optional padding. The decoded text
/// must have no control characters.
fn decode_text(value: &str, max_encoded: usize, max_decoded: usize) -> Option<String> {
    if value.len() > max_encoded {
        return None;
    }
    let bytes = decode_base64(value.as_bytes())?;
    if bytes.len() > max_decoded {
        return None;
    }
    let text = String::from_utf8(bytes).ok()?;
    if text.chars().any(char::is_control) {
        return None;
    }
    Some(text.chars().filter(|c| !is_invisible_format(*c)).collect())
}

/// Invisible formatting characters are removed so a program's text cannot
/// reorder or hide what the UI shows outside the terminal grid.
fn is_invisible_format(c: char) -> bool {
    matches!(
        c,
        '\u{061C}' | '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2060}'..='\u{2069}' | '\u{FEFF}'
    )
}

fn decode_base64(input: &[u8]) -> Option<Vec<u8>> {
    let mut end = input.len();
    let mut pad = 0;
    while end > 0 && input[end - 1] == b'=' {
        end -= 1;
        pad += 1;
        if pad > 2 {
            return None;
        }
    }
    if pad > 0 && input.len() % 4 != 0 {
        return None;
    }
    if input[..end].contains(&b'=') || end % 4 == 1 {
        return None;
    }
    if pad > 0 {
        let expected = match end % 4 {
            2 => 2,
            3 => 1,
            _ => return None,
        };
        if pad != expected {
            return None;
        }
    }
    let mut out = Vec::with_capacity(end * 3 / 4);
    let mut buf = 0u32;
    let mut bits = 0u32;
    for &c in &input[..end] {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        } as u32;
        buf = (buf << 6) | v;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((buf >> bits) as u8);
            buf &= (1 << bits) - 1;
        }
    }
    Some(out)
}

/// The path of an OSC 7 URI (`file://host/path`) or a plain path.
pub fn parse_cwd(uri: &str) -> Option<String> {
    let path = if let Some(rest) = uri.strip_prefix("file://") {
        // Drop the host.
        let slash = rest.find('/')?;
        &rest[slash..]
    } else if uri.starts_with('/') || uri.chars().nth(1) == Some(':') {
        uri
    } else {
        return None;
    };
    let decoded = percent_decode(path);
    // `/C:/Users` on Windows.
    let trimmed = if decoded.len() > 2
        && decoded.starts_with('/')
        && decoded.as_bytes()[2] == b':'
    {
        decoded[1..].to_owned()
    } else {
        decoded
    };
    Some(trimmed)
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(v) = u8::from_str_radix(&s[i + 1..i + 3], 16) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_escapes_anywhere() {
        for len in 0..40 {
            for at in 0..len {
                let mut v = vec![b'a'; len];
                v[at] = 0x1b;
                if at + 3 < len {
                    v[at + 3] = 0x1b;
                }
                assert_eq!(find_esc(&v), Some(at), "len {len} at {at}");
            }
            assert_eq!(find_esc(&vec![0x9b; len]), None);
        }
    }

    fn scan_all(chunks: &[&[u8]]) -> Vec<Osc> {
        let mut s = OscScanner::new();
        let mut out = Vec::new();
        for c in chunks {
            s.scan(c, &mut out);
        }
        out
    }

    #[test]
    fn cwd_split_across_chunks() {
        let out = scan_all(&[b"hi\x1b]7;file://box/home/me%20x", b"/src\x07more"]);
        assert_eq!(out, vec![Osc::Cwd("/home/me x/src".into())]);
    }

    #[test]
    fn windows_cwd() {
        let out = scan_all(&[b"\x1b]7;file://pc/C:/Users/me\x1b\\"]);
        assert_eq!(out, vec![Osc::Cwd("C:/Users/me".into())]);
    }

    #[test]
    fn notifications_progress_and_status() {
        let out = scan_all(&[
            b"\x1b]9;Build finished\x07",
            b"\x1b]777;notify;Claude;Needs input\x07",
            b"\x1b]9;4;1;42\x07\x1b]9;4;0\x07",
            b"\x1b]7501;state=blocked:kind=permission:app=terraform:msg=QXBwbHkgMyB0byBhZGQsIDEgdG8gY2hhbmdlLCAwIHRvIGRlc3Ryb3k/\x1b\\",
            b"\x1b]133;D;1\x07\x1b]133;A\x07",
        ]);
        assert_eq!(
            out,
            vec![
                Osc::Notify { title: None, body: "Build finished".into() },
                Osc::Notify { title: Some("Claude".into()), body: "Needs input".into() },
                Osc::Progress(Some(42)),
                Osc::Progress(None),
                Osc::ProgramStatus(StatusReport {
                    state: StatusState::Blocked,
                    id: None,
                    kind: Some(StatusKind::Permission),
                    progress: None,
                    app: Some("terraform".into()),
                    title: None,
                    message: Some("Apply 3 to add, 1 to change, 0 to destroy?".into()),
                }),
                Osc::CommandEnd(Some(1)),
                Osc::PromptStart,
            ]
        );
    }

    #[test]
    fn child_records_and_clear() {
        let out = scan_all(&[
            b"\x1b]7501;state=working:app=deploy:msg=RGVwbG95aW5nIHYyLjQuMQ==\x07",
            b"\x1b]7501;state=working:id=us-east:title=VVMgRWFzdA==:progress=40:msg=UHVzaGluZyBpbWFnZQ==\x07",
            b"\x1b]7501;state=blocked:kind=permission:id=eu-west:title=RVUgV2VzdA==:msg=QXBwcm92ZSBkZXBsb3kgdG8gZXUtd2VzdCAocHJvZHVjdGlvbik/\x07",
            b"\x1b]7501;state=clear:id=us-east\x07",
        ]);
        assert_eq!(
            out,
            vec![
                Osc::ProgramStatus(StatusReport {
                    state: StatusState::Working,
                    id: None,
                    kind: None,
                    progress: None,
                    app: Some("deploy".into()),
                    title: None,
                    message: Some("Deploying v2.4.1".into()),
                }),
                Osc::ProgramStatus(StatusReport {
                    state: StatusState::Working,
                    id: Some("us-east".into()),
                    kind: None,
                    progress: Some(40),
                    app: None,
                    title: Some("US East".into()),
                    message: Some("Pushing image".into()),
                }),
                Osc::ProgramStatus(StatusReport {
                    state: StatusState::Blocked,
                    id: Some("eu-west".into()),
                    kind: Some(StatusKind::Permission),
                    progress: None,
                    app: None,
                    title: Some("EU West".into()),
                    message: Some("Approve deploy to eu-west (production)?".into()),
                }),
                Osc::ProgramStatus(StatusReport {
                    state: StatusState::Clear,
                    id: Some("us-east".into()),
                    kind: None,
                    progress: None,
                    app: None,
                    title: None,
                    message: None,
                }),
            ]
        );
    }

    #[test]
    fn query_gets_the_reply_with_the_same_terminator() {
        assert_eq!(scan_all(&[b"\x1b]7501;?\x07"]), vec![Osc::ProgramStatusQuery { bel: true }]);
        assert_eq!(scan_all(&[b"\x1b]7501;?\x1b\\"]), vec![Osc::ProgramStatusQuery { bel: false }]);
        assert!(program_status_query_reply(true).ends_with(b"\x07"));
        assert!(program_status_query_reply(false).ends_with(b"\x1b\\"));
    }

    #[test]
    fn rejects_invalid_reports() {
        // Bad base64 discards the whole report.
        assert!(scan_all(&[b"\x1b]7501;state=working:msg=Q\x07"]).is_empty());
        // A control character after decoding discards it too.
        assert!(scan_all(&[b"\x1b]7501;state=working:msg=YQpi\x07"]).is_empty());
        // An unrecognized state discards the whole report.
        assert!(scan_all(&[b"\x1b]7501;state=busy\x07"]).is_empty());
        // An invalid id discards it instead of falling back to the root.
        assert!(scan_all(&[b"\x1b]7501;state=working:id=a/b/c/d/e/f/g/h/i\x07"]).is_empty());
        // A title over the encoded limit discards it.
        let long = "A".repeat(260);
        assert!(scan_all(&[format!("\x1b]7501;state=working:title={long}\x07").as_bytes()]).is_empty());
        // A sequence over 4096 bytes is discarded.
        let big = "A".repeat(4000);
        assert!(scan_all(&[format!("\x1b]7501;state=working:msg={big}\x07").as_bytes()]).is_empty());
    }

    #[test]
    fn ignores_unknown_keys_and_malformed_pairs() {
        let out = scan_all(&[b"\x1b]7501;state=working:oops:future=yes:kind=permission:progress=200\x07"]);
        assert_eq!(
            out,
            vec![Osc::ProgramStatus(StatusReport {
                state: StatusState::Working,
                id: None,
                kind: None,
                progress: None,
                app: None,
                title: None,
                message: None,
            })]
        );
        // A malformed pair is skipped and the rest of the report still applies.
        let out = scan_all(&[b"\x1b]7501;state=done:bad*key=1:msg=RG9uZQ==\x07"]);
        assert_eq!(
            out,
            vec![Osc::ProgramStatus(StatusReport {
                state: StatusState::Done,
                id: None,
                kind: None,
                progress: None,
                app: None,
                title: None,
                message: Some("Done".into()),
            })]
        );
    }

    #[test]
    fn invisible_formatting_is_stripped() {
        // base64 of "\u{202E}ok\u{202C}" (RLO ok PDF).
        let out = scan_all(&[b"\x1b]7501;state=working:msg=4oCub2vigKw=\x07"]);
        let Osc::ProgramStatus(report) = &out[0] else { panic!() };
        assert_eq!(report.message.as_deref(), Some("ok"));
    }

    #[test]
    fn report_split_across_chunks() {
        let out = scan_all(&[
            b"\x1b]7501;state=working:app=deploy:msg=RGVwbG95",
            b"aW5nIHYyLjQuMQ==\x1b\\",
        ]);
        assert_eq!(
            out,
            vec![Osc::ProgramStatus(StatusReport {
                state: StatusState::Working,
                id: None,
                kind: None,
                progress: None,
                app: Some("deploy".into()),
                title: None,
                message: Some("Deploying v2.4.1".into()),
            })]
        );
    }

    #[test]
    fn titles_are_left_to_the_emulator() {
        assert!(scan_all(&[b"\x1b]0;title\x07\x1b]2;t\x1b\\"]).is_empty());
    }
}

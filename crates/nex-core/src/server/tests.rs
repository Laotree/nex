//! End to end: a real server, real programs in pseudo-terminals, clients
//! over TCP.

use super::*;
use crate::client::{ClientEvent, Connection};
use std::sync::mpsc::{Receiver, channel};

fn shell_echo(text: &str) -> Vec<String> {
    #[cfg(windows)]
    {
        vec!["cmd.exe".into(), "/K".into(), format!("echo {text}")]
    }
    #[cfg(not(windows))]
    {
        vec!["/bin/sh".into(), "-c".into(), format!("echo {text}; sleep 30")]
    }
}

fn server() -> ServerHandle {
    start(ServerConfig {
        publish_endpoint: false,
        initial_session: false,
        token: Some("t".into()),
        shell: Some(shell_echo("ready")),
        ..ServerConfig::default()
    })
    .unwrap()
}

fn connect(h: &ServerHandle) -> (Connection, Receiver<ServerMsg>) {
    let (tx, rx) = channel();
    let conn = Connection::connect(h.address(), "t", "test", move |ev| {
        if let ClientEvent::Message(m) = ev {
            let _ = tx.send(m);
        }
    })
    .unwrap();
    (conn, rx)
}

fn wait_for<T>(rx: &Receiver<ServerMsg>, what: &str, mut f: impl FnMut(&ServerMsg) -> Option<T>) -> T {
    let deadline = Instant::now() + Duration::from_secs(20);
    while Instant::now() < deadline {
        if let Ok(m) = rx.recv_timeout(Duration::from_millis(100))
            && let Some(v) = f(&m)
        {
            return v;
        }
    }
    panic!("timed out waiting for {what}");
}

fn reply(rx: &Receiver<ServerMsg>, id: u64) -> Reply {
    wait_for(rx, "reply", |m| match m {
        ServerMsg::Reply { id: i, reply } if *i == id => Some(reply.clone()),
        _ => None,
    })
}

#[test]
fn rejects_a_wrong_token() {
    let h = server();
    let err = Connection::connect(h.address(), "nope", "x", |_| {}).err().unwrap();
    assert_eq!(err.kind(), io::ErrorKind::PermissionDenied);
    h.shutdown();
}

#[test]
fn sessions_tabs_splits_and_streams() {
    let h = server();
    let (a, rx) = connect(&h);
    let id = a.request(Request::CreateSession { name: Some("work".into()), cwd: None, command: None });
    let Reply::Session(sid, tid, pane) = reply(&rx, id) else { panic!() };

    // The model names the session.
    wait_for(&rx, "model", |m| match m {
        ServerMsg::Model(model) => model.session(sid).filter(|s| s.name == "work").map(|_| ()),
        _ => None,
    });

    // Attach: the program's output arrives (snapshot or live).
    a.send(ClientMsg::Attach { pane });
    let mut emu = Emulator::new(80, 24, 100);
    wait_for(&rx, "ready", |m| {
        match m {
            ServerMsg::Snapshot { pane: p, data, .. } if *p == pane => {
                emu = Emulator::from_snapshot(data, 100).unwrap();
            }
            ServerMsg::Output { pane: p, data } if *p == pane => emu.feed(data),
            _ => {}
        }
        emu.text().contains("ready").then_some(())
    });

    // A second client attaching later gets the same screen from its snapshot.
    let (b, rx2) = connect(&h);
    b.send(ClientMsg::Attach { pane });
    let text = wait_for(&rx2, "snapshot", |m| match m {
        ServerMsg::Snapshot { data, .. } => Some(Emulator::from_snapshot(data, 100).unwrap().text()),
        _ => None,
    });
    assert!(text.contains("ready"), "{text:?}");

    // Splits and tabs.
    let id = a.request(Request::Split { pane, direction: SplitDirection::Right, share: None, cwd: None });
    let Reply::Pane(right) = reply(&rx, id) else { panic!() };
    let id = a.request(Request::NewTab { session: sid, cwd: None, after: None, command: None });
    let Reply::Tab(tab2, _) = reply(&rx, id) else { panic!() };
    let model = wait_for(&rx, "model with two tabs", |m| match m {
        ServerMsg::Model(model) if model.session(sid).is_some_and(|s| s.tabs.len() == 2) => Some(model.clone()),
        _ => None,
    });
    let s = model.session(sid).unwrap();
    assert_eq!(s.active_tab, tab2);
    assert_eq!(s.tabs[0].layout.panes(), vec![pane, right]);
    assert_eq!(s.tabs[0].focused, right);

    // Resize ownership: the first to declare a size owns it.
    a.send(ClientMsg::Resize { pane, cols: 100, rows: 30 });
    wait_for(&rx, "resized", |m| match m {
        ServerMsg::Resized { pane: p, cols: 100, rows: 30 } if *p == pane => Some(()),
        _ => None,
    });
    // b declares a size too; a still owns it, so it does not apply.
    b.send(ClientMsg::Resize { pane, cols: 60, rows: 20 });
    // Typing in b moves ownership and its size to b.
    b.send(ClientMsg::Input { pane, data: vec![] });
    wait_for(&rx, "resized to b", |m| match m {
        ServerMsg::Resized { pane: p, cols: 60, rows: 20 } if *p == pane => Some(()),
        _ => None,
    });

    // Closing the first tab's panes closes the tab.
    let id = a.request(Request::CloseTab { tab: tid });
    assert_eq!(reply(&rx, id), Reply::Ok);
    let id = a.request(Request::RenameTab { tab: tab2, name: Some(" logs ".into()) });
    assert_eq!(reply(&rx, id), Reply::Ok);
    wait_for(&rx, "one tab named logs", |m| match m {
        ServerMsg::Model(model) => model
            .session(sid)
            .filter(|s| s.tabs.len() == 1 && s.tabs[0].name.as_deref() == Some("logs"))
            .map(|_| ()),
        _ => None,
    });
    h.shutdown();
}

#[test]
fn a_program_that_ends_closes_its_pane() {
    let h = start(ServerConfig {
        publish_endpoint: false,
        initial_session: false,
        token: Some("t".into()),
        ..ServerConfig::default()
    })
    .unwrap();
    let (a, rx) = connect(&h);
    #[cfg(windows)]
    let cmd = vec!["cmd.exe".to_owned(), "/C".to_owned(), "exit 3".to_owned()];
    #[cfg(not(windows))]
    let cmd = vec!["/bin/sh".to_owned(), "-c".to_owned(), "exit 3".to_owned()];
    let id = a.request(Request::CreateSession { name: None, cwd: None, command: Some(cmd) });
    let Reply::Session(sid, _, pane) = reply(&rx, id) else { panic!() };
    wait_for(&rx, "exit", |m| match m {
        ServerMsg::Event { pane: p, event: PaneEvent::Exited { code } } if *p == pane => Some(*code),
        _ => None,
    });
    wait_for(&rx, "session gone", |m| match m {
        ServerMsg::Model(model) if model.session(sid).is_none() => Some(()),
        _ => None,
    });
    h.shutdown();
}

#[test]
fn the_chosen_shell_starts_new_panes() {
    let h = server();
    let (a, rx) = connect(&h);
    let id = a.request(Request::SetShell { command: None });
    assert_eq!(reply(&rx, id), Reply::Ok);
    let id = a.request(Request::CreateSession { name: None, cwd: None, command: None });
    let Reply::Session(sid, _, _) = reply(&rx, id) else { panic!() };
    let id = a.request(Request::NewTab { session: sid, cwd: None, after: None, command: None });
    let Reply::Tab(..) = reply(&rx, id) else { panic!() };
    let id = a.request(Request::SetShell { command: Some(shell_echo("chosen")) });
    assert_eq!(reply(&rx, id), Reply::Ok);
    let id = a.request(Request::NewTab { session: sid, cwd: None, after: None, command: None });
    let Reply::Tab(..) = reply(&rx, id) else { panic!() };
}

/// macOS starts a program from the Dock with 256 files at most, and a pane
/// holds three.
#[cfg(unix)]
#[test]
fn a_hundred_panes_fit_in_the_files_a_desktop_app_starts_with() {
    let mut limit = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
    unsafe { libc::getrlimit(libc::RLIMIT_NOFILE, &mut limit) };
    limit.rlim_cur = 256;
    assert_eq!(unsafe { libc::setrlimit(libc::RLIMIT_NOFILE, &limit) }, 0);
    let h = server();
    let (a, rx) = connect(&h);
    for n in 1..=100 {
        let id = a.request(Request::CreateSession { name: None, cwd: None, command: None });
        let r = reply(&rx, id);
        assert!(matches!(r, Reply::Session(..)), "pane {n}: {r:?}");
    }
    h.shutdown();
}

#[cfg(unix)]
#[test]
fn a_marked_command_reports_its_code_and_how_long_it_ran() {
    let h = start(ServerConfig {
        publish_endpoint: false,
        initial_session: false,
        token: Some("t".into()),
        ..ServerConfig::default()
    })
    .unwrap();
    let (a, rx) = connect(&h);
    // What a shell with OSC 133 integration prints around a command: a D
    // without a B before it (an empty prompt line) reports nothing.
    let script = r"printf '\033]133;D;0\007\033]133;B\007'; sleep 0.3; printf '\033]133;D;3\007'; sleep 5";
    let cmd = vec!["/bin/sh".to_owned(), "-c".to_owned(), script.to_owned()];
    let id = a.request(Request::CreateSession { name: None, cwd: None, command: Some(cmd) });
    let Reply::Session(_, _, pane) = reply(&rx, id) else { panic!() };
    let (code, millis) = wait_for(&rx, "command finished", |m| match m {
        ServerMsg::Event { pane: p, event: PaneEvent::CommandFinished { code, millis } } if *p == pane => Some((*code, *millis)),
        _ => None,
    });
    assert_eq!(code, Some(3));
    assert!((250..5000).contains(&millis), "{millis}");
    h.shutdown();
}

#[cfg(unix)]
#[test]
fn program_status_reports_set_activity_and_brief() {
    let h = start(ServerConfig {
        publish_endpoint: false,
        initial_session: false,
        token: Some("t".into()),
        ..ServerConfig::default()
    })
    .unwrap();
    let (a, rx) = connect(&h);
    let script = concat!(
        r"printf '\033]7501;state=working:app=deploy:msg=RGVwbG95aW5nIHYyLjQuMQ==\007'; sleep 0.8; ",
        r"printf '\033]7501;state=working:id=us-east:title=VVMgRWFzdA==:msg=UHVzaGluZyBpbWFnZQ==\007'; sleep 0.8; ",
        r"printf '\033]7501;state=clear:id=us-east\007'; sleep 0.8; ",
        r"printf '\033]133;A\007'; sleep 5"
    );
    let cmd = vec!["/bin/sh".to_owned(), "-c".to_owned(), script.to_owned()];
    let id = a.request(Request::CreateSession { name: None, cwd: None, command: Some(cmd) });
    let Reply::Session(_, _, pane) = reply(&rx, id) else { panic!() };
    let activity = |rx: &Receiver<ServerMsg>, want: Activity, want_msg: Option<&str>, what: &str| {
        wait_for(rx, what, |m| match m {
            ServerMsg::Model(model) => model
                .panes
                .iter()
                .find(|p| p.id == pane)
                .filter(|p| p.activity == want && p.activity_message.as_deref() == want_msg)
                .map(|_| ()),
            _ => None,
        });
    };
    // Root record, then a child record whose title and message are newer.
    activity(&rx, Activity::Working, Some("Deploying v2.4.1"), "root brief");
    activity(&rx, Activity::Working, Some("Pushing image"), "child brief");
    // Clearing the child falls back to the root brief; a shell prompt drops
    // the working record.
    activity(&rx, Activity::Working, Some("Deploying v2.4.1"), "root brief after clear");
    activity(&rx, Activity::Idle, None, "idle after prompt");
    h.shutdown();
}

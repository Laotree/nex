//! `NexTerminal`: one pane's terminal, drawn from this client's libghostty
//! terminal.
//!
//! Each screen row is a canvas bound to that row's paint. On each display
//! frame with new output, libghostty's render state says which rows changed;
//! only their paint is rebuilt, and a canvas whose paint is unchanged is not
//! drawn again. The cursor, an input method's composition and the scrollbar
//! are views over the rows, so a blinking cursor never redraws text, nor
//! does one gliding to its next cell: its place is an animated value.
//!
//! Keys: text and input-method composition come through a hidden input on
//! the cursor's cell; keys without text are bound while the terminal has the
//! keyboard and encoded by libghostty (legacy or the Kitty keyboard
//! protocol, as the program asked). The mouse selects through libghostty's
//! selection gestures (word on a double press, line on a triple, a rectangle
//! with Alt), extends with Shift, reports to programs that track the mouse
//! (Shift overrides), scrolls the scrollback (or sends arrows on the
//! alternate screen) and opens links: with a click, or with Ctrl (Cmd)
//! held where the program takes the mouse.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::{Duration, Instant};

use nsh_base::input;
use nsh_core::JsonValue;
use nsh_core::canvas::{CanvasTextAlign, CanvasTextBaseline};
use nsh_core::keymap::Modifiers;
use nsh_core::prelude::*;
use nex_core::emu::ghostty_vt::key::{self as gkey, Mods};
use nex_core::emu::ghostty_vt::mouse;
use nex_core::emu::ghostty_vt::screen::RowSemanticPrompt;
use nex_core::emu::ghostty_vt::search::{Scroll as SearchScroll, Search};
use nex_core::emu::ghostty_vt::selection::FormatOptions;
use nex_core::emu::ghostty_vt::selection::gesture::{DragEvent, Gesture, Geometry as GestureGeometry, PressEvent as GPress, ReleaseEvent};
use nex_core::emu::ghostty_vt::terminal::{Mode, Point as GPoint, PointCoordinate, PointSpace, ScrollViewport};
use nex_core::emu::ghostty_vt::{focus, paste};
use nex_core::proto::PaneId;

use crate::draw::{self, Metrics};
use crate::files;
use crate::keys::{self, Binding, MouseGeometry};
use crate::paint::{Highlights, RowPaint, Theme};
use crate::store::{PaneTerm, invalidate, store};

/// The props of [`NexTerminal`].
#[derive(Clone, PartialEq, Props)]
pub struct NexTerminalProps {
    /// The pane (terminal) to show, by the server's id.
    pub pane: Prop<f64>,
    /// The font family, a CSS list (default the platform's monospaced).
    pub font_family: Prop<Option<SharedString>>,
    /// The font size in points (default 12).
    #[prop(default = 12.0)]
    pub font_size: Prop<f64>,
    /// Line height as a multiple of the font size (default 1.2).
    #[prop(default = 1.2)]
    pub line_height: Prop<f64>,
    /// Extra points between characters (default 0).
    #[prop(default = 0.0)]
    pub letter_spacing: Prop<f64>,
    /// Points of padding left and right of the cells (default 10).
    #[prop(default = 10.0)]
    pub padding_x: Prop<f64>,
    /// Points of padding above and below the cells (default 6).
    #[prop(default = 6.0)]
    pub padding_y: Prop<f64>,
    /// The terminal's colours: `{ foreground, background, cursor,
    /// cursorText, selectionBackground, selectionForeground, ansi,
    /// matchBackground, currentMatchBackground, minimumContrast }`.
    pub theme: Prop<JsonValue>,
    /// `block`, `bar` or `underline` (default block), unless the program
    /// asks for another.
    pub cursor_shape: Prop<Option<SharedString>>,
    /// The cursor blinks while the terminal has the keyboard.
    #[prop(default = true)]
    pub cursor_blink: Prop<bool>,
    /// Blink interval in milliseconds (default 600; 0 disables blinking).
    #[prop(default = 600.0)]
    pub cursor_blink_ms: Prop<f64>,
    /// Bar width, underline height and hollow outline thickness, in points (1–6, default 2).
    #[prop(default = 2.0)]
    pub cursor_thickness: Prop<f64>,
    /// Draw the cursor with rounded corners (default off).
    #[prop(default = false)]
    pub cursor_rounded: Prop<bool>,
    /// Ignore program DECSCUSR requests to change cursor shape (default off).
    #[prop(default = false)]
    pub force_cursor_style: Prop<bool>,
    /// How macOS Option behaves on printable keys: `"auto"` (Alt on U.S.
    /// layouts, special keys elsewhere), `"alt"` or `"special"`.
    pub option_as_alt: Prop<Option<SharedString>>,
    /// Smooth sub-line vertical offset when scrolling scrollback with a
    /// trackpad or wheel (default on).
    #[prop(default = true)]
    pub smooth_scrolling: Prop<bool>,
    /// How long the cursor takes to glide to a new cell, in milliseconds
    /// (a spring's response); 0 (the default): it jumps. With less motion
    /// asked of the system it jumps too.
    #[prop(default = 0.0)]
    pub cursor_glide: Prop<f64>,
    /// This is the focused pane of its tab: it shows a solid cursor.
    #[prop(default = true)]
    pub active: Prop<bool>,
    /// How much the terminal fades into its background, 0–1 (inactive
    /// panes, a find in progress).
    #[prop(default = 0.0)]
    pub dim: Prop<f64>,
    /// How opaque the terminal's own background is, 0–1 (default 1). Below
    /// 1 what is behind the view (a window's glass) shows through the cells
    /// that keep the default background; coloured cells stay opaque.
    #[prop(default = 1.0)]
    pub background_opacity: Prop<f64>,
    /// Highlights every match of this text (ASCII letters match either case).
    pub search: Prop<Option<SharedString>>,
    /// Kept for compatibility: libghostty matches the text as written.
    #[prop(default = false)]
    pub search_regex: Prop<bool>,
    /// Report the selection as soon as it ends (`onCopy`).
    #[prop(default = false)]
    pub copy_on_select: Prop<bool>,
    /// The modifier that drags the pane instead of selecting ("super",
    /// "alt", "ctrl", "ctrl+shift": Omarchy's Super-drag); none: presses
    /// select.
    pub pane_drag_modifier: Prop<Option<SharedString>>,
    /// Send focus in/out reports to programs that ask (default on).
    #[prop(default = true)]
    pub report_focus: Prop<bool>,
    /// Whether a press on a link reports it (`onOpenLink`; default on).
    #[prop(default = true)]
    pub open_links: Prop<bool>,
    /// What screen readers call it.
    pub accessibility_label: Prop<Option<SharedString>>,
}

/// The events of a [`NexTerminal`].
#[derive(Debug, Clone, PartialEq, Event)]
pub enum NexTerminalEvent {
    /// A press in the terminal: the app focuses its pane.
    Press,
    /// The terminal got or lost the keyboard.
    #[args(focused)]
    FocusChange(bool),
    /// A secondary press, at this point in the terminal.
    #[args(x, y)]
    ContextMenu(f64, f64),
    /// What a search found: how many matches, and which is current (-1).
    #[args(count, current)]
    SearchResults(f64, f64),
    /// Whether text is selected.
    #[args(selected)]
    SelectionChange(bool),
    /// A selection ended: its text (the app copies it when it wants to).
    #[args(text)]
    Copy(SharedString),
    /// A link was opened (a click, or Ctrl/Cmd-press): its target.
    #[args(url)]
    OpenLink(SharedString),
    /// The terminal's size in cells, as laid out here.
    #[args(cols, rows)]
    Resize(f64, f64),
    /// How many rows the view is scrolled back from the bottom.
    #[args(offset)]
    Scrolled(f64),
    /// The pointer came over the terminal, or left it: its pane is hovered
    /// (the pointer over this native view is its own, not its parent's).
    #[args(hovered)]
    Hover(bool),
    /// A press with the pane-drag modifier drags the pane: `phase` is
    /// "start", "move" or "end", at a point of the page.
    #[args(phase, x, y)]
    PaneDrag(SharedString, f64, f64),
    /// Files are dragged over the terminal (`over`), or no longer.
    #[args(over)]
    FileDrag(bool),
}

/// The methods of a [`NexTerminal`]'s ref.
pub struct NexTerminalApi {
    t: View_,
}

#[methods]
impl NexTerminalApi {
    /// Takes the keyboard focus.
    pub fn focus(&self) {
        self.t.sink.focus();
    }

    /// The selected text ("" when nothing is selected).
    pub fn selection(&self) -> String {
        self.t.selection_text()
    }

    /// Whether anything is selected.
    pub fn has_selection(&self) -> bool {
        let t = self.t.term();
        let emu = t.emu.borrow();
        emu.terminal().selection().ok().flatten().is_some()
    }

    /// Selects everything, scrollback included.
    pub fn select_all(&self) {
        let t = self.t.term();
        {
            let emu = t.emu.borrow();
            let term = emu.terminal();
            if let Ok(Some(sel)) = term.select_all() {
                let _ = term.set_selection(Some(&sel));
            }
        }
        self.t.selection_changed();
    }

    /// Forgets the selection.
    pub fn clear_selection(&self) {
        let t = self.t.term();
        let _ = t.emu.borrow().terminal().set_selection(None);
        self.t.selection_changed();
    }

    /// Sends `text` as a paste (bracketed when the program asks, with
    /// control characters that could end the bracket made harmless).
    pub fn paste(&self, text: String) {
        self.t.paste(&text);
    }

    /// Pastes the paths of the files at `uris` (`file:` URLs), as a drop of
    /// them does.
    pub fn paste_files(&self, uris: Vec<String>) {
        self.t.paste(&files::text_of(&uris));
    }

    /// Sends `text` to the program as typed.
    pub fn send_text(&self, text: String) {
        self.t.send(text.as_bytes());
    }

    /// Moves to the next match of the search (`backwards` for the previous).
    pub fn find_next(&self, backwards: bool) {
        self.t.step_match(backwards);
    }

    /// Scrolls by `lines` (negative: up into the scrollback).
    pub fn scroll_lines(&self, lines: f64) {
        self.t.scroll(ScrollViewport::Delta(lines as isize));
    }

    /// Scrolls a page up (`up`) or down.
    pub fn scroll_page(&self, up: bool) {
        let rows = self.t.term().emu.borrow().rows() as isize;
        self.t.scroll(ScrollViewport::Delta(if up { -(rows - 1) } else { rows - 1 }));
    }

    /// Back to the bottom.
    pub fn scroll_to_bottom(&self) {
        self.t.scroll(ScrollViewport::Bottom);
    }

    /// Up to the top of the scrollback.
    pub fn scroll_to_top(&self) {
        self.t.scroll(ScrollViewport::Top);
    }

    /// Scrolls to the previous (`up`) or next shell prompt, by the prompt
    /// marks the shell wrote (OSC 133), without sending input.
    pub fn scroll_to_prompt(&self, up: bool) {
        self.t.jump_prompt(up);
    }

    /// The text of the scrollback and screen.
    pub fn text(&self) -> String {
        self.t.term().emu.borrow().text()
    }

    /// The visible screen's text, one string per row.
    pub fn screen(&self) -> Vec<String> {
        self.t.term().emu.borrow().screen_text()
    }
}

#[derive(Clone, Copy, PartialEq)]
enum DragKind {
    Select,
    Report(mouse::Button),
    /// The pane itself, dragged with its modifier held.
    Pane,
}

/// The view's state.
#[derive(Clone)]
struct View_ {
    pane: Rc<Cell<PaneId>>,
    termref: Rc<RefCell<Option<Rc<PaneTerm>>>>,
    cx: Scope<NexTerminalEvent>,
    sink: ElementRef,
    focused: Signal<bool>,
    /// The arrow over a pane its modifier would drag, or one being dragged
    /// (it's the pane that moves, not text to select); else the text cursor.
    pane_cursor: Signal<Cursor>,
    composition: Signal<Option<String>>,
    metrics: Memo<Metrics>,
    pad: Memo<(f32, f32)>,
    size: Rc<Cell<(f32, f32)>>,
    blink_on: Signal<bool>,
    drag: Rc<Cell<Option<DragKind>>>,
    sink_sent: Rc<RefCell<String>>,
    /// The hidden input's text as last reported, sent or not.
    sink_latest: Rc<RefCell<String>>,
    composing: Rc<Cell<bool>>,
    wheel_acc: Rc<Cell<f32>>,
    scroll_sub_y: Signal<f32>,
    smooth_scrolling: Memo<bool>,
    last_cell: Rc<Cell<(u16, u16)>>,
    report_focus: Memo<bool>,
    pane_drag_modifier: Memo<Option<SharedString>>,
    open_links: Memo<bool>,
    /// The link under the press, opened if it ends as a click.
    pressed_link: Rc<RefCell<Option<String>>>,
    key_encoder: Rc<RefCell<gkey::Encoder>>,
    mouse_encoder: Rc<RefCell<mouse::Encoder>>,
    gesture: Rc<RefCell<Gesture>>,
    search: Rc<RefCell<Option<Search>>>,
    epoch: Instant,
}

fn mods_of(m: &Modifiers) -> Mods {
    let mut out = Mods::empty();
    if m.shift {
        out |= Mods::SHIFT;
    }
    if m.alt {
        out |= Mods::ALT;
    }
    if m.ctrl {
        out |= Mods::CTRL;
    }
    if m.cmd {
        out |= Mods::SUPER;
    }
    out
}

fn viewport(col: u16, row: u16) -> GPoint {
    GPoint::Viewport(PointCoordinate { x: col, y: row as u32 })
}

impl View_ {
    fn term(&self) -> Rc<PaneTerm> {
        let id = self.pane.get();
        if let Some(t) = self.termref.borrow().as_ref()
            && t.id == id
        {
            return t.clone();
        }
        let t = store().term(id);
        *self.termref.borrow_mut() = Some(t.clone());
        t
    }

    fn send(&self, data: &[u8]) {
        let t = self.term();
        // Typing ends a scrollback view.
        if t.emu.borrow().display_offset() != 0 || self.scroll_sub_y.get_untracked() != 0.0 {
            t.emu.borrow_mut().scroll(ScrollViewport::Bottom);
            self.wheel_acc.set(0.0);
            self.scroll_sub_y.set(0.0);
            invalidate(t.id, false);
            self.cx.emit(NexTerminalEvent::Scrolled(0.0));
        }
        self.blink_on.set(true);
        store().input(t.id, data.to_vec());
    }

    fn send_key(&self, b: &Binding) {
        let bytes = {
            let t = self.term();
            let emu = t.emu.borrow();
            keys::encode(&mut self.key_encoder.borrow_mut(), emu.terminal(), b)
        };
        if !bytes.is_empty() {
            self.send(&bytes);
        }
    }

    /// Pastes the paths of files copied in a file manager, else the text;
    /// with neither (an image), sends Ctrl+V instead, as
    /// Windows Terminal does, so a program that pastes images itself (Claude
    /// Code, for one) reads the clipboard on its own.
    fn paste_or_key(&self, text: &str, uris: &[String]) {
        let files = files::text_of(uris);
        if !files.is_empty() {
            // The text beside them is only their names.
            self.paste(&files);
        } else if text.is_empty() {
            self.send(&[0x16]);
        } else {
            self.paste(text);
        }
    }

    /// Files, or a page's image or link, dropped here: their paths go in as
    /// a paste, with a space for what follows.
    fn dropped(&self, e: &FileDropEvent) {
        self.cx.emit(NexTerminalEvent::FileDrag(false));
        let mut uris = e.uris.clone();
        match files::keep(&e.files) {
            Ok(kept) => uris.extend(kept),
            Err(err) => log::warn!("could not keep a dropped file: {err}"),
        }
        let mut words = vec![files::text_of(&uris)];
        words.extend(e.links.iter().cloned());
        words.retain(|w| !w.is_empty());
        if words.is_empty() {
            return;
        }
        self.sink.focus();
        self.cx.emit(NexTerminalEvent::Press);
        self.paste(&format!("{} ", words.join(" ")));
    }

    fn paste(&self, text: &str) {
        let t = self.term();
        let bracketed = t.emu.borrow().mode(Mode::BRACKETED_PASTE);
        let mut data = text.replace("\r\n", "\r").replace('\n', "\r").into_bytes();
        let mut buf = vec![0u8; data.len() * 2 + 32];
        match paste::encode(&mut data, bracketed, &mut buf) {
            Ok(n) => self.send(&buf[..n]),
            Err(_) => self.send(text.as_bytes()),
        }
    }

    fn scroll(&self, scroll: ScrollViewport) {
        let reset_sub = !matches!(scroll, ScrollViewport::Delta(_));
        let t = self.term();
        let offset = {
            let mut emu = t.emu.borrow_mut();
            emu.scroll(scroll);
            emu.display_offset()
        };
        if reset_sub || offset == 0 {
            self.wheel_acc.set(0.0);
            self.scroll_sub_y.set(0.0);
        }
        invalidate(t.id, false);
        self.cx.emit(NexTerminalEvent::Scrolled(offset as f64));
    }

    fn selection_text(&self) -> String {
        let t = self.term();
        let emu = t.emu.borrow();
        emu.terminal()
            .format_selection_alloc(FormatOptions::new())
            .ok()
            .flatten()
            .map(|b| String::from_utf8_lossy(&b).trim_end_matches('\n').to_owned())
            .unwrap_or_default()
    }

    fn selection_changed(&self) {
        let t = self.term();
        let has = t.emu.borrow().terminal().selection().ok().flatten().is_some();
        invalidate(t.id, true);
        self.cx.emit(NexTerminalEvent::SelectionChange(has));
    }

    /// The viewport cell under `pos` (view points), clamped to the screen.
    fn cell_at(&self, pos: Point<Points>) -> (u16, u16) {
        let m = self.metrics.get_untracked();
        let (px_, py_) = self.pad.get_untracked();
        let t = self.term();
        let emu = t.emu.borrow();
        let (cols, rows) = (emu.cols(), emu.rows());
        let x = (pos.x.0 - px_).max(0.0);
        let y = (pos.y.0 - py_).max(0.0);
        let col = ((x / m.cell_w) as u16).min(cols.saturating_sub(1));
        let row = ((y / m.line_h) as u16).min(rows.saturating_sub(1));
        (col, row)
    }

    fn geometry(&self) -> MouseGeometry {
        let m = self.metrics.get_untracked();
        let (px_, py_) = self.pad.get_untracked();
        let (w, h) = self.size.get();
        MouseGeometry { width: w, height: h, cell_w: m.cell_w, cell_h: m.line_h, pad_x: px_, pad_y: py_ }
    }

    /// The surface the selection gesture measures drags against.
    fn gesture_geometry(&self) -> GestureGeometry {
        let m = self.metrics.get_untracked();
        let (px_, _) = self.pad.get_untracked();
        let (_, h) = self.size.get();
        let cols = self.term().emu.borrow().cols() as u32;
        GestureGeometry {
            columns: cols.max(1),
            cell_width: keys::whole_cell(m.cell_w) as u32,
            padding_left: px_ as u32,
            screen_height: (h as u32).max(1),
        }
    }

    /// Where `pos` is for the selection gesture, in `gesture_geometry`'s cells.
    fn gesture_position(&self, pos: Point<Points>) -> (f64, f64) {
        let (px_, _) = self.pad.get_untracked();
        (keys::in_whole_cells(pos.x.0, px_, self.metrics.get_untracked().cell_w) as f64, pos.y.0 as f64)
    }

    fn tracking(&self) -> bool {
        self.term().emu.borrow().terminal().is_mouse_tracking().unwrap_or(false)
    }

    fn report(&self, action: mouse::Action, button: Option<mouse::Button>, mods: &Modifiers, pos: Point<Points>) {
        let t = self.term();
        let bytes = {
            let emu = t.emu.borrow();
            keys::mouse_report(
                &mut self.mouse_encoder.borrow_mut(),
                emu.terminal(),
                self.geometry(),
                action,
                button,
                mods_of(mods),
                pos.x.0,
                pos.y.0,
            )
        };
        if let Some(b) = bytes {
            store().input(t.id, b);
        }
    }

    /// Whether `mods` are the pane-drag modifier the app set.
    fn pane_drag_held(&self, mods: &nsh_core::keymap::Modifiers) -> bool {
        match self.pane_drag_modifier.get_untracked().as_deref() {
            Some("super") => mods.cmd,
            Some("alt") => mods.alt && !mods.ctrl,
            Some("ctrl") => mods.ctrl && !mods.alt,
            Some("ctrl+shift") => mods.ctrl && mods.shift,
            _ => false,
        }
    }

    fn emit_pane_drag(&self, phase: &str, at: Point<Points>) {
        self.cx.emit(NexTerminalEvent::PaneDrag(SharedString::from(phase.to_owned()), at.x.0 as f64, at.y.0 as f64));
    }

    fn press_down(&self, e: &PressEvent) {
        self.sink.focus();
        self.cx.emit(NexTerminalEvent::Press);
        let mods = e.modifiers;
        let (col, row) = self.cell_at(e.position);
        // Ctrl/Cmd-press opens a link, also where the program has the mouse.
        self.pressed_link.take();
        if e.clicks <= 1 && self.open_links.get_untracked() {
            let link = self.link_at(col, row);
            if mods.ctrl || mods.cmd {
                if let Some(url) = link {
                    self.cx.emit(NexTerminalEvent::OpenLink(url.into()));
                    return;
                }
            } else if !mods.shift && !mods.alt {
                // A click does too, once let go without selecting.
                *self.pressed_link.borrow_mut() = link;
            }
        }
        if self.tracking() && !mods.shift {
            self.drag.set(Some(DragKind::Report(mouse::Button::Left)));
            self.last_cell.set(self.cell_at(e.position));
            self.report(mouse::Action::Press, Some(mouse::Button::Left), &mods, e.position);
            return;
        }
        // The pane-drag modifier held: the pane moves, nothing is selected.
        if self.pane_drag_held(&mods) {
            self.drag.set(Some(DragKind::Pane));
            self.pane_cursor.set(Cursor::Default);
            self.emit_pane_drag("start", e.page_position);
            return;
        }
        let (gx, gy) = self.gesture_position(e.position);
        let t = self.term();
        {
            let emu = t.emu.borrow();
            let term = emu.terminal();
            let Ok(grid) = term.grid_ref(viewport(col, row)) else { return };
            if mods.shift && e.clicks <= 1 && term.selection().ok().flatten().is_some() {
                // Extend the selection to here.
                if let Ok(mut drag) = DragEvent::new() {
                    let _ = drag.set_position(gx, gy);
                    if let Ok(Some(sel)) = drag.apply(&mut self.gesture.borrow_mut(), term, grid, self.gesture_geometry()) {
                        let _ = term.set_selection(Some(&sel));
                    }
                }
            } else if let Ok(mut press) = GPress::new() {
                let _ = press.set_position(gx, gy);
                let _ = press.set_time(self.epoch.elapsed());
                let _ = press.set_repeat_interval(Duration::from_millis(500));
                let _ = press.set_repeat_distance(6.0);
                match press.apply(&mut self.gesture.borrow_mut(), term, grid) {
                    Ok(Some(sel)) => {
                        let _ = term.set_selection(Some(&sel));
                    }
                    _ => {
                        let _ = term.set_selection(None);
                    }
                }
            }
        }
        self.drag.set(Some(DragKind::Select));
        self.selection_changed();
    }

    fn mouse_move(&self, e: &MouseEvent) {
        if let Some(DragKind::Pane) = self.drag.get() {
            self.emit_pane_drag("move", e.page_position);
            return;
        }
        // The modifier held over the terminal: the pane can be grabbed.
        let grab = e.pressed_button.is_none() && self.pane_drag_held(&e.modifiers);
        let (col, row) = self.cell_at(e.position);
        let held = e.modifiers.ctrl || e.modifiers.cmd;
        let want = if grab {
            Cursor::Default
        } else if e.pressed_button.is_none() && self.open_links.get_untracked() && (held || !self.tracking()) && self.link_at(col, row).is_some() {
            Cursor::Pointer
        } else {
            Cursor::Text
        };
        if self.pane_cursor.get_untracked() != want {
            self.pane_cursor.set(want);
        }
        match self.drag.get() {
            Some(DragKind::Select) if e.pressed_button.is_some() => {
                let t = self.term();
                // Dragging past the top or bottom scrolls.
                let (_, py_) = self.pad.get_untracked();
                let m = self.metrics.get_untracked();
                let rows = t.emu.borrow().rows() as f32;
                let y = e.position.y.0 - py_;
                if y < 0.0 {
                    t.emu.borrow_mut().scroll(ScrollViewport::Delta(-1));
                } else if y > rows * m.line_h {
                    t.emu.borrow_mut().scroll(ScrollViewport::Delta(1));
                }
                let (gx, gy) = self.gesture_position(e.position);
                {
                    let emu = t.emu.borrow();
                    let term = emu.terminal();
                    if let (Ok(grid), Ok(mut drag)) = (term.grid_ref(viewport(col, row)), DragEvent::new()) {
                        let _ = drag.set_position(gx, gy);
                        let _ = drag.set_rectangle(e.modifiers.alt);
                        if let Ok(Some(sel)) = drag.apply(&mut self.gesture.borrow_mut(), term, grid, self.gesture_geometry()) {
                            let _ = term.set_selection(Some(&sel));
                        }
                    }
                }
                invalidate(t.id, true);
            }
            Some(DragKind::Report(button)) => {
                if self.last_cell.get() != (col, row) {
                    self.last_cell.set((col, row));
                    self.report(mouse::Action::Motion, Some(button), &e.modifiers, e.position);
                }
            }
            _ => {
                if self.tracking() && self.last_cell.get() != (col, row) {
                    self.last_cell.set((col, row));
                    self.report(mouse::Action::Motion, None, &e.modifiers, e.position);
                }
            }
        }
    }

    fn mouse_up(&self, e: &MouseEvent) {
        if let Some(DragKind::Pane) = self.drag.get() {
            self.drag.set(None);
            self.pane_cursor.set(if self.pane_drag_held(&e.modifiers) { Cursor::Default } else { Cursor::Text });
            self.emit_pane_drag("end", e.page_position);
            return;
        }
        match self.drag.take() {
            Some(DragKind::Report(button)) => {
                self.report(mouse::Action::Release, Some(button), &e.modifiers, e.position);
            }
            Some(DragKind::Select) => {
                let (col, row) = self.cell_at(e.position);
                let t = self.term();
                {
                    let emu = t.emu.borrow();
                    let term = emu.terminal();
                    if let Ok(mut release) = ReleaseEvent::new() {
                        let _ = release.apply(&mut self.gesture.borrow_mut(), term, term.grid_ref(viewport(col, row)).ok());
                    }
                }
                self.selection_changed();
                let text = self.selection_text();
                let pressed = self.pressed_link.take();
                if !text.is_empty() {
                    self.cx.emit(NexTerminalEvent::Copy(text.into()));
                } else if let Some(url) = pressed
                    && self.link_at(col, row).as_ref() == Some(&url)
                {
                    self.cx.emit(NexTerminalEvent::OpenLink(url.into()));
                }
            }
            // Ended above.
            Some(DragKind::Pane) | None => {}
        }
    }

    fn wheel(&self, e: &WheelEvent) {
        let m = self.metrics.get_untracked();
        // NSH's wheel `y` is positive toward the end (down), as the DOM's;
        // below, positive is toward the top (wheel up, button four).
        let lines = -match e.delta {
            WheelDelta::Lines(p) => p.y * 3.0,
            WheelDelta::Points(p) => p.y.0 / m.line_h,
        };
        let acc = self.wheel_acc.get() + lines;
        let whole = acc.trunc();
        let rem = acc - whole;
        self.wheel_acc.set(rem);
        let n = whole as i32;
        let t = self.term();
        if self.tracking() && !e.modifiers.shift {
            self.scroll_sub_y.set(0.0);
            if n == 0 {
                return;
            }
            // Positive y scrolls toward the top: wheel up is button four.
            let button = if n > 0 { mouse::Button::Four } else { mouse::Button::Five };
            for _ in 0..n.unsigned_abs().min(10) {
                self.report(mouse::Action::Press, Some(button), &e.modifiers, e.position);
            }
            return;
        }
        let (alt, alt_scroll) = {
            let emu = t.emu.borrow();
            (emu.alt_screen(), emu.mode(Mode::ALT_SCROLL))
        };
        if alt && alt_scroll && !e.modifiers.shift {
            self.scroll_sub_y.set(0.0);
            if n == 0 {
                return;
            }
            let b = Binding {
                key: if n > 0 { gkey::Key::ArrowUp } else { gkey::Key::ArrowDown },
                mods: Mods::empty(),
                codepoint: None,
            };
            for _ in 0..n.unsigned_abs().min(20) {
                self.send_key(&b);
            }
            return;
        }
        if n != 0 {
            self.scroll(ScrollViewport::Delta(-(n as isize)));
        }
        if !alt && self.smooth_scrolling.get_untracked() {
            let (offset, history, _) = t.scroll.get_untracked();
            if history == 0 || (offset == 0 && rem <= 0.0) || (offset >= history && rem >= 0.0) {
                self.wheel_acc.set(0.0);
                self.scroll_sub_y.set(0.0);
            } else {
                // Positive `rem` means scrolling up toward older history:
                // shift content slightly down until the next whole row steps in.
                let px_off = (rem * m.line_h).clamp(-m.line_h * 0.5, m.line_h * 0.5);
                self.scroll_sub_y.set(px_off);
            }
        } else if self.scroll_sub_y.get_untracked() != 0.0 {
            self.scroll_sub_y.set(0.0);
        }
    }

    fn link_at(&self, col: u16, row: u16) -> Option<String> {
        let t = self.term();
        {
            let emu = t.emu.borrow();
            if let Ok(grid) = emu.terminal().grid_ref(viewport(col, row)) {
                let mut buf = vec![0u8; 4096];
                if let Ok(n) = grid.hyperlink_uri(&mut buf)
                    && n > 0
                {
                    return Some(String::from_utf8_lossy(&buf[..n.min(buf.len())]).into_owned());
                }
            }
        }
        // A URL in the text around the point: the row's, with the rows it
        // wraps from and to.
        let wraps = |y: u16| t.emu.borrow().terminal().grid_ref(viewport(0, y)).and_then(|g| g.row()).and_then(|r| r.is_wrapped()).unwrap_or(false);
        let rows = t.emu.borrow().rows();
        let mut first = row;
        while first > 0 && wraps(first - 1) {
            first -= 1;
        }
        let mut last = row;
        while last + 1 < rows && wraps(last) {
            last += 1;
        }
        let mut text = String::new();
        let mut at = 0;
        for y in first..=last {
            let line = self.row_text(y);
            if y == row {
                at = text.len() + line.char_indices().nth(col as usize).map(|(i, _)| i).unwrap_or(0);
            }
            text.push_str(&line);
        }
        find_url(&text, at)
    }

    /// The text of a row on screen, one character per column.
    fn row_text(&self, row: u16) -> String {
        let paint = self.term().row(row as usize).get_untracked();
        let mut chars: Vec<char> = vec![' '; paint.cols as usize];
        for r in &paint.texts {
            if r.centred {
                if let (Some(slot), Some(c)) = (chars.get_mut(r.col as usize), r.text.chars().next()) {
                    *slot = c;
                }
                continue;
            }
            for (i, c) in r.text.chars().enumerate() {
                if let Some(slot) = chars.get_mut(r.col as usize + i) {
                    *slot = c;
                }
            }
        }
        chars.iter().collect()
    }

    /// Recomputes the search's matches and the highlights on screen.
    fn refresh_search(&self, query: &str, new_query: bool) {
        let t = self.term();
        let mut highlights: Highlights = Vec::new();
        let (count, current) = {
            let emu = t.emu.borrow();
            let term = emu.terminal();
            let mut slot = self.search.borrow_mut();
            if query.is_empty() {
                *slot = None;
                (0usize, -1i64)
            } else {
                if slot.is_none() {
                    *slot = Search::new(term).ok();
                }
                let Some(search) = slot.as_mut() else { return };
                if new_query {
                    let _ = search.set_needle(term, Some(query));
                    let _ = search.set_select_scroll(Some(SearchScroll::IfNeeded));
                }
                let _ = search.run(term);
                let count = search.total_matches().unwrap_or(0);
                if new_query && count > 0 {
                    // Finds start at the match nearest the bottom.
                    let _ = search.select_prev(term);
                }
                let selected = search.selected_match(term).ok().flatten();
                let sel_start =
                    selected.as_ref().and_then(|s| term.point_from_grid_ref(&s.start(), PointSpace::Viewport).ok().flatten());
                for m in search.viewport_matches(term).unwrap_or_default() {
                    let (Ok(Some(a)), Ok(Some(b))) = (
                        term.point_from_grid_ref(&m.start(), PointSpace::Viewport),
                        term.point_from_grid_ref(&m.end(), PointSpace::Viewport),
                    ) else {
                        continue;
                    };
                    let current = sel_start.is_some_and(|s| s.x == a.x && s.y == a.y);
                    // A match across rows highlights each row's part.
                    for y in a.y..=b.y {
                        let x0 = if y == a.y { a.x } else { 0 };
                        let x1 = if y == b.y { b.x } else { u16::MAX };
                        highlights.push((y as u16, x0, x1, current));
                    }
                }
                (count, search.selected_index().ok().flatten().map(|i| i as i64).unwrap_or(-1))
            }
        };
        *t.highlights.borrow_mut() = highlights;
        invalidate(t.id, false);
        self.cx.emit(NexTerminalEvent::SearchResults(count as f64, current as f64));
    }

    fn step_match(&self, backwards: bool) {
        let t = self.term();
        let needle = {
            let emu = t.emu.borrow();
            let term = emu.terminal();
            let mut slot = self.search.borrow_mut();
            let Some(search) = slot.as_mut() else { return };
            let _ = if backwards { search.select_prev(term) } else { search.select_next(term) };
            search.needle().ok().flatten().map(str::to_owned).unwrap_or_default()
        };
        self.refresh_search(&needle, false);
        let offset = t.emu.borrow().display_offset();
        self.cx.emit(NexTerminalEvent::Scrolled(offset as f64));
    }

    fn jump_prompt(&self, up: bool) {
        let t = self.term();
        let target = {
            let emu = t.emu.borrow();
            let term = emu.terminal();
            let Ok(sb) = term.scrollbar() else { return };
            let total = sb.total as u32;
            let top = sb.offset as u32;
            let is_prompt = |y: u32| {
                term.grid_ref(GPoint::Screen(PointCoordinate { x: 0, y }))
                    .and_then(|g| g.row())
                    .and_then(|r| r.semantic_prompt())
                    .is_ok_and(|p| matches!(p, RowSemanticPrompt::Prompt))
            };
            let mut found = None;
            if up {
                let mut y = top;
                while y > 0 {
                    y -= 1;
                    if is_prompt(y) {
                        found = Some(y);
                        break;
                    }
                }
            } else {
                let mut y = top + 1;
                while y < total {
                    if is_prompt(y) {
                        found = Some(y);
                        break;
                    }
                    y += 1;
                }
            }
            found
        };
        match target {
            Some(y) => self.scroll(ScrollViewport::Row(y as usize)),
            None if !up => self.scroll(ScrollViewport::Bottom),
            None => {}
        }
    }

    fn sink_changed(&self, text: &str) {
        *self.sink_latest.borrow_mut() = text.to_owned();
        // While composing, the text is the input method's until it ends.
        if self.composing.get() {
            return;
        }
        let typed = {
            let mut sent = self.sink_sent.borrow_mut();
            let typed = if text.starts_with(sent.as_str()) {
                text[sent.len()..].to_owned()
            } else if sent.starts_with(text) {
                // Deleted at the end (a software keyboard's Backspace).
                "\x7f".repeat(sent[text.len()..].chars().count())
            } else {
                let shared: usize =
                    sent.chars().zip(text.chars()).take_while(|(a, b)| a == b).map(|(a, _)| a.len_utf8()).sum();
                text[shared..].to_owned()
            };
            *sent = text.to_owned();
            typed
        };
        if !typed.is_empty() {
            self.send(typed.as_bytes());
        }
        // Keep the hidden input short.
        if text.len() > 256 {
            self.sink_sent.borrow_mut().clear();
            self.sink.set_selection(0, text.encode_utf16().count() as u32);
            self.sink.insert_text("");
        }
    }

    fn sink_composed(&self, c: &Composition) {
        let ended = self.composing.get() && !c.composing;
        self.composing.set(c.composing);
        self.composition.set(c.composing.then(|| c.text.clone()));
        // The commit's change comes before the composition's end, while it
        // is still composing, so it was held: send it now. Without this, a
        // commit the input method makes as it is switched off (the letters
        // typed so far) stayed in the hidden input and went out with the
        // next commit. A cancelled composition changes no text: nothing goes.
        if ended {
            let text = self.sink_latest.borrow().clone();
            self.sink_changed(&text);
        }
    }
}

/// Chinese or Japanese text and its punctuation, which follows a URL with
/// no space between.
fn is_cjk(c: char) -> bool {
    matches!(c, '\u{3000}'..='\u{9fff}' | '\u{ff00}'..='\u{ffef}')
}

/// A URL in `text` covering byte `at`.
fn find_url(text: &str, at: usize) -> Option<String> {
    const SCHEMES: [&str; 5] = ["https://", "http://", "ftp://", "mailto:", "file://"];
    let mut best = None;
    for scheme in SCHEMES {
        let mut from = 0;
        while let Some(i) = text[from..].find(scheme) {
            let start = from + i;
            let end = text[start..]
                .find(|c: char| c.is_whitespace() || "<>\"'`|“”‘’".contains(c) || is_cjk(c))
                .map(|e| start + e)
                .unwrap_or(text.len());
            let mut url = &text[start..end];
            while url.ends_with(['.', ',', ';', ':', ')', ']', '}', '!', '?']) {
                if url.ends_with(')') && url.matches('(').count() >= url.matches(')').count() {
                    break;
                }
                url = &url[..url.len() - 1];
            }
            if at >= start && at < start + url.len() && url.len() > scheme.len() {
                best = Some(url.to_owned());
            }
            from = end.max(start + 1);
            if from >= text.len() {
                break;
            }
        }
    }
    best
}

/// `list` resolved for the canvas's CSS font string: the first family that
/// is installed and monospaced leads, as the cell metrics are measured in
/// it, and the other named families follow, for the canvas to draw the
/// characters it lacks (CJK, symbols, emoji) from them, glyph by glyph. A
/// missing family measures as the system's proportional font, whose `i`
/// and `M` differ in width, so the probe tells both kinds apart.
fn css_family(list: &str) -> String {
    thread_local! {
        static CHOSEN: RefCell<std::collections::HashMap<String, String>> = RefCell::new(Default::default());
    }
    if let Some(hit) = CHOSEN.with_borrow(|m| m.get(list).cloned()) {
        return hit;
    }
    let monospaced = |f: &str| {
        let font = format!("12px {}", quote_family(f));
        let narrow = text_metrics(&font, "iiiiiiiiii").width.0;
        let wide = text_metrics(&font, "MMMMMMMMMM").width.0;
        narrow > 0.0 && (narrow - wide).abs() < 0.5
    };
    let fallback = if cfg!(windows) { "Consolas" } else if cfg!(target_os = "macos") { "Menlo" } else { "monospace" };
    let chosen = family_list(list, monospaced, fallback);
    CHOSEN.with_borrow_mut(|m| m.insert(list.to_owned(), chosen.clone()));
    chosen
}

/// A family name as CSS writes it: quoted when it has a space.
fn quote_family(f: &str) -> String {
    if f.contains(' ') { format!("\"{f}\"") } else { f.to_owned() }
}

/// The CSS family list [`css_family`] gives for `list`: its first named
/// family that is `monospaced` (else `fallback`), then the other named
/// families in their order, deduplicated, generic keywords dropped. The
/// ones before the chosen family stay too: a proportional fallback font
/// (PingFang SC) comes before the defaults in the list and is wanted for
/// the glyphs the chosen family lacks; a missing one is passed over.
fn family_list(list: &str, mut monospaced: impl FnMut(&str) -> bool, fallback: &str) -> String {
    const GENERIC: [&str; 5] = ["monospace", "ui-monospace", "system-ui", "sans-serif", "serif"];
    let named: Vec<&str> = list
        .split(',')
        .map(|f| f.trim().trim_matches('"').trim_matches('\'').trim())
        .filter(|f| !f.is_empty() && !GENERIC.iter().any(|g| f.eq_ignore_ascii_case(g)))
        .collect();
    let first = named.iter().copied().find(|f| monospaced(f)).unwrap_or(fallback);
    let mut seen = vec![first.to_lowercase()];
    let mut out = vec![quote_family(first)];
    for f in named {
        if !seen.contains(&f.to_lowercase()) {
            seen.push(f.to_lowercase());
            out.push(quote_family(f));
        }
    }
    out.join(", ")
}

fn default_family() -> &'static str {
    if cfg!(windows) {
        "Cascadia Mono, Cascadia Code, Consolas, monospace"
    } else if cfg!(target_os = "macos") {
        "SF Mono, Menlo, monospace"
    } else {
        "JetBrains Mono, DejaVu Sans Mono, monospace"
    }
}

/// A terminal pane drawn from the Rex server's terminal `pane` with
/// libghostty: rows of cells in the theme's colours, a cursor, selection,
/// search highlights, links and the keyboard and mouse a terminal takes.
#[component(methods = NexTerminalApi)]
pub fn NexTerminal(props: NexTerminalProps, cx: Scope<NexTerminalEvent>) -> impl IntoElement {
    let metrics = computed(move || {
        let family = props
            .font_family
            .get()
            .map(|f| f.to_string())
            .filter(|f| !f.trim().is_empty())
            .unwrap_or_else(|| default_family().to_owned());
        let family = css_family(&family);
        let size = props.font_size.get().clamp(6.0, 72.0) as f32;
        let font = format!("{size}px {family}");
        let tm = text_metrics(&font, "0000000000");
        let advance = tm.width.0 / 10.0;
        let cell_w = (advance + props.letter_spacing.get() as f32).max(1.0);
        let line_h = (size * props.line_height.get().clamp(0.8, 3.0) as f32).round().max(1.0);
        let (ascent, descent) = (tm.ascent.0, tm.descent.0);
        let baseline = ((line_h - (ascent + descent)) / 2.0 + ascent).round();
        Metrics {
            // Bold is semibold (600): a monospace's 700 fills its counters at
            // terminal sizes, more so with the grayscale antialiasing a
            // canvas gets, and bold text then reads as a smudge.
            bold: format!("600 {font}"),
            italic: format!("italic {font}"),
            bold_italic: format!("italic 600 {font}"),
            font,
            cell_w,
            advance,
            line_h,
            baseline,
            font_size: size,
        }
    });
    let pad = computed(move || (props.padding_x.get().max(0.0) as f32, props.padding_y.get().max(0.0) as f32));
    let theme = computed(move || {
        let mut t = Theme::from_json(&props.theme.get());
        t.dim = props.dim.get().clamp(0.0, 0.9) as f32;
        Rc::new(t)
    });
    let report_focus = computed(move || props.report_focus.get());
    let pane_drag_modifier = computed(move || props.pane_drag_modifier.get());
    let open_links = computed(move || props.open_links.get());
    let smooth_scrolling = computed(move || props.smooth_scrolling.get());

    let v = View_ {
        pane: Rc::new(Cell::new(props.pane.get_untracked() as PaneId)),
        termref: Rc::new(RefCell::new(None)),
        cx,
        sink: element_ref(),
        focused: signal(false),
        pane_cursor: signal(Cursor::Text),
        composition: signal(None),
        metrics,
        pad,
        size: Rc::new(Cell::new((0.0, 0.0))),
        blink_on: signal(true),
        drag: Rc::new(Cell::new(None)),
        sink_sent: Rc::new(RefCell::new(String::new())),
        sink_latest: Rc::new(RefCell::new(String::new())),
        composing: Rc::new(Cell::new(false)),
        wheel_acc: Rc::new(Cell::new(0.0)),
        scroll_sub_y: signal(0.0),
        smooth_scrolling,
        last_cell: Rc::new(Cell::new((u16::MAX, u16::MAX))),
        report_focus,
        pane_drag_modifier,
        open_links,
        pressed_link: Rc::new(RefCell::new(None)),
        key_encoder: Rc::new(RefCell::new(gkey::Encoder::new().expect("key encoder"))),
        mouse_encoder: Rc::new(RefCell::new(mouse::Encoder::new().expect("mouse encoder"))),
        gesture: Rc::new(RefCell::new(Gesture::new().expect("selection gesture"))),
        search: Rc::new(RefCell::new(None)),
        epoch: Instant::now(),
    };
    cx.methods(NexTerminalApi { t: v.clone() });

    // The pane prop may change (a view reused for another pane).
    let term_sig = {
        let v = v.clone();
        computed(move || {
            let id = props.pane.get() as PaneId;
            v.pane.set(id);
            store().term(id).id
        })
    };
    let term = {
        let v = v.clone();
        move || {
            term_sig.get();
            v.term()
        }
    };

    // The theme reaches the emulator (colour queries, palette resolution).
    {
        let term = term.clone();
        effect(move || {
            let th = theme.get();
            let t = term();
            t.set_theme(th);
            invalidate(t.id, true);
        });
    }

    // Terminal keys while the hidden input has the keyboard.
    {
        let v = v.clone();
        effect(move || {
            let option_mode = props.option_as_alt.get();
            if !v.focused.get() {
                return;
            }
            let option_as_alt = match option_mode.as_deref() {
                Some("alt") => true,
                Some("special") => false,
                _ => keys::macos_us_keyboard_layout(),
            };
            let opts = KeyOptions { when: nsh_core::keymap::When::Always, repeat: true, for_focus: true, ..Default::default() };
            for (stroke, binding) in keys::bindings(apple_keys(), option_as_alt) {
                let Ok(parsed) = nsh_core::keymap::Keystroke::parse_with(&stroke, apple_keys()) else { continue };
                if parsed.reserved(os()).is_some() {
                    continue;
                }
                let v = v.clone();
                on_key_with(&stroke, opts, move |_| v.send_key(&binding));
            }
            let up = v.clone();
            on_key_with("shift+pageup", opts, move |_| {
                let rows = up.term().emu.borrow().rows() as isize;
                up.scroll(ScrollViewport::Delta(-(rows - 1)));
            });
            let down = v.clone();
            on_key_with("shift+pagedown", opts, move |_| {
                let rows = down.term().emu.borrow().rows() as isize;
                down.scroll(ScrollViewport::Delta(rows - 1));
            });
        });
    }

    // Focus reports.
    {
        let v = v.clone();
        let last: Rc<Cell<Option<bool>>> = Rc::new(Cell::new(None));
        effect(move || {
            let f = v.focused.get();
            if last.get() == Some(f) {
                return;
            }
            let first = last.get().is_none();
            last.set(Some(f));
            if first {
                return;
            }
            v.cx.emit(NexTerminalEvent::FocusChange(f));
            let t = v.term();
            if t.emu.borrow().mode(Mode::FOCUS_EVENT) && v.report_focus.get_untracked() {
                let mut buf = [0u8; 8];
                let ev = if f { focus::Event::Gained } else { focus::Event::Lost };
                if let Ok(n) = ev.encode(&mut buf) {
                    store().input(t.id, buf[..n].to_vec());
                }
            }
        });
    }

    // Cursor blink: solid while typing, toggling at the configured speed while focused.
    {
        let v = v.clone();
        effect(move || {
            let ms = props.cursor_blink_ms.get();
            let blinking = v.focused.get() && props.cursor_blink.get() && ms > 0.0 && props.active.get();
            v.blink_on.set(true);
            if !blinking {
                return;
            }
            let period = Duration::from_millis((ms as u64).max(100));
            let v = v.clone();
            spawn(async move {
                loop {
                    timer(period).await;
                    v.blink_on.update(|b| *b = !*b);
                }
            });
        });
    }

    // Search: libghostty's, fed as output arrives (at most four times a
    // second), its matches on screen highlighted.
    {
        let v = v.clone();
        let term = term.clone();
        let last_query: Rc<RefCell<Option<String>>> = Rc::new(RefCell::new(None));
        let last_run = Rc::new(Cell::new(None::<Instant>));
        effect(move || {
            let q = props.search.get().map(|s| s.to_string()).unwrap_or_default();
            let t = term();
            t.rev.get();
            let changed = last_query.borrow().as_deref() != Some(q.as_str());
            if !changed {
                if q.is_empty() {
                    return;
                }
                if last_run.get().is_some_and(|at| at.elapsed() < Duration::from_millis(250)) {
                    return;
                }
            }
            *last_query.borrow_mut() = Some(q.clone());
            last_run.set(Some(Instant::now()));
            untracked(|| v.refresh_search(&q, changed));
        });
    }

    // Sizes: the cells the layout fits, asked of the server once they hold
    // for a moment (a drag of a split's edge lays out every frame).
    let pending_size: Rc<Cell<Option<(u16, u16)>>> = Rc::new(Cell::new(None));
    let on_layout = {
        let v = v.clone();
        let term = term.clone();
        move |b: &Bounds<Points>| {
            v.size.set((b.size.width.0, b.size.height.0));
            let m = v.metrics.get_untracked();
            let (px_, py_) = v.pad.get_untracked();
            let cols = (((b.size.width.0 - 2.0 * px_) / m.cell_w).floor() as i32).clamp(2, 1000) as u16;
            let rows = (((b.size.height.0 - 2.0 * py_) / m.line_h).floor() as i32).clamp(1, 500) as u16;
            let first = pending_size.get().is_none() && term().requested.get() == (0, 0);
            pending_size.set(Some((cols, rows)));
            v.cx.emit(NexTerminalEvent::Resize(cols as f64, rows as f64));
            let apply = {
                let pending = pending_size.clone();
                let term = term.clone();
                move || {
                    if let Some((c, r)) = pending.get() {
                        store().request_size(&term(), c, r);
                    }
                }
            };
            if first {
                apply();
            } else {
                set_timeout(Duration::from_millis(60), apply);
            }
        }
    };

    // The rows: one canvas each, bound to that row's paint.
    let rows_view = {
        let term = term.clone();
        let count = {
            let term = term.clone();
            computed(move || term().row_count.get())
        };
        dynamic(move || {
            let n = count.get() as usize;
            let t = term();
            let children: Vec<AnyElement> = (0..n).map(|y| row_view(t.row(y), metrics, y).into_element()).collect();
            view().absolute().top_0().left_0().right_0().bottom_0().children(children).into_element()
        })
    };

    // The cursor, with the character under it for a block cursor.
    let glide = cursor_glide(&v, props.clone(), term.clone());
    let place = {
        let term = term.clone();
        computed(move || {
            let t = term();
            let c = t.cursor.get();
            if !c.visible {
                return None;
            }
            let row = t.row(c.y as usize).get();
            let mut ch = None;
            let mut wide = false;
            let mut bold = false;
            for r in &row.texts {
                if r.centred && r.col == c.x {
                    ch = Some(r.text.clone());
                    wide = r.cells == 2;
                    bold = r.bold;
                } else if !r.centred && c.x >= r.col && c.x < r.col + r.cells {
                    ch = r.text.chars().nth((c.x - r.col) as usize).map(|x| x.to_string());
                    bold = r.bold;
                }
            }
            Some((c, ch.filter(|s| !s.trim().is_empty()), wide, bold))
        })
    };
    let cursor_view = {
        let m = v.metrics;
        let pad = v.pad;
        let focused = v.focused;
        let blink = v.blink_on;
        let composition = v.composition;
        when(
            move || place.with(Option::is_some) && composition.with(Option::is_none),
            move || {
                // The program's DECSCUSR shape wins over the setting unless Force style is on.
                let shape = move || {
                    if props.force_cursor_style.get() {
                        return match props.cursor_shape.get().as_deref() {
                            Some("bar") => "bar",
                            Some("underline") => "underline",
                            _ => "block",
                        };
                    }
                    match (place.with(|p| p.as_ref().map(|p| p.0.style)), props.cursor_shape.get().as_deref()) {
                        (Some("bar"), _) | (Some("block"), Some("bar")) => "bar",
                        (Some("underline"), _) | (Some("block"), Some("underline")) => "underline",
                        (Some("hollow"), _) => "hollow",
                        _ => "block",
                    }
                };
                let has_focus = move || focused.get() && props.active.get();
                let width = move || m.get().cell_w * if place.with(|p| p.as_ref().is_some_and(|p| p.2)) { 2.0 } else { 1.0 };
                let body = canvas(move || {
                    let Some((c, ..)) = place.get() else { return Painter::new() };
                    let (w, h) = (width(), m.get().line_h);
                    if has_focus() && !blink.get() {
                        return Painter::new();
                    }
                    let color = draw::hsla(c.color.unwrap_or_else(|| theme.get().palette.cursor.into()), 1.0);
                    let thickness = (props.cursor_thickness.get() as f32).clamp(1.0, 6.0);
                    let rounded = props.cursor_rounded.get();
                    let block_r = if rounded { (w.min(h) * 0.25).min(3.0) } else { 0.0 };
                    let bar_r = if rounded { thickness * 0.5 } else { 0.0 };
                    let outline = |p: Painter| {
                        let lw = thickness.min(2.0);
                        let inset = lw * 0.5;
                        let rect = Bounds::new(point(px(inset), px(inset)), size(px((w - lw).max(1.0)), px((h - lw).max(1.0))));
                        if block_r > 0.0 {
                            p.stroke_color(color).line_width(px(lw)).begin_path().round_rect(rect, px(block_r)).stroke()
                        } else {
                            p.stroke_color(color).line_width(px(lw)).stroke_rect(rect)
                        }
                    };
                    let fill_box = |p: Painter, x: f32, y: f32, bw: f32, bh: f32, r: f32| {
                        if r > 0.0 {
                            p.fill_color(color)
                                .begin_path()
                                .round_rect(Bounds::new(point(px(x), px(y)), size(px(bw), px(bh))), px(r))
                                .fill()
                        } else {
                            p.fill_color(color).fill_rect(px(x), px(y), px(bw), px(bh))
                        }
                    };
                    let p = Painter::new();
                    if !has_focus() {
                        return outline(p);
                    }
                    match shape() {
                        "bar" => fill_box(p, 0.0, 0.0, thickness.min(w), h, bar_r),
                        "underline" => fill_box(p, 0.0, (h - thickness).max(0.0), w, thickness.min(h), bar_r),
                        "hollow" => outline(p),
                        _ => fill_box(p, 0.0, 0.0, w, h, block_r),
                    }
                })
                .absolute()
                .inset_0();
                // The character stays on its own cell while a block glides
                // over it, clipped to the block.
                let character = canvas(move || {
                    let Some((_, Some(ch), _, bold)) = place.get() else { return Painter::new() };
                    if !has_focus() || !blink.get() || shape() != "block" {
                        return Painter::new();
                    }
                    let m = m.get();
                    Painter::new()
                        .font(m.font_for(bold, false))
                        .text_baseline(CanvasTextBaseline::Alphabetic)
                        .text_align(CanvasTextAlign::Center)
                        .fill_color(draw::hsla(theme.get().cursor_text, 1.0))
                        .fill_text(&ch, px(width() / 2.0), px(m.baseline))
                })
                .absolute()
                .inset_0()
                .bind_translate_x(&glide.to_x.sub(&glide.x))
                .bind_translate_y(&glide.to_y.sub(&glide.y));
                view()
                    .absolute()
                    .left_0()
                    .top_0()
                    .w(move || Length::from(px(width())))
                    .h(move || Length::from(px(m.get().line_h)))
                    .overflow_hidden()
                    .bind_translate_x(&glide.x)
                    .bind_translate_y(&glide.y)
                    .pointer_events(PointerEvents::None)
                    .child(body)
                    .child(character)
            },
        )
    };

    // The cursor's cell, for the hidden input and the composition.
    let at = {
        let term = term.clone();
        computed(move || {
            let c = term().cursor.get();
            (c.x, c.y)
        })
    };

    // The input method's composition, at the cursor.
    let composition_view = {
        let m = v.metrics;
        let pad = v.pad;
        let composition = v.composition;
        when(
            move || composition.with(|c| c.as_ref().is_some_and(|t| !t.is_empty())),
            move || {
                view()
                    .absolute()
                    .left(move || Length::from(px(pad.get().0 + at.get().0 as f32 * m.get().cell_w)))
                    .top(move || Length::from(px(pad.get().1 + at.get().1 as f32 * m.get().line_h)))
                    .h(move || Length::from(px(m.get().line_h)))
                    .justify_center()
                    .bg(move || draw::hsla(theme.get().bg(), 1.0))
                    .pointer_events(PointerEvents::None)
                    .child(
                        text(move || SharedString::from(composition.get().unwrap_or_default()))
                            .underline()
                            .font_family(move || {
                                SharedString::from(m.get().font.split_once(' ').map(|(_, f)| f.to_owned()).unwrap_or_default())
                            })
                            .text_size(move || Length::from(px(m.get().font_size)))
                            .text_color(move || draw::hsla(theme.get().fg(), 1.0)),
                    )
            },
        )
    };

    // The scrollbar, while scrolled back.
    let scrollbar = {
        let term = term.clone();
        let geom = computed(move || {
            let (offset, history, rows) = term().scroll.get();
            if offset == 0 || history == 0 {
                return None;
            }
            let total = (history + rows) as f32;
            let size = (rows as f32 / total).max(0.05);
            let top = (history - offset.min(history)) as f32 / total;
            Some((top, size))
        });
        when(
            move || geom.get().is_some(),
            move || {
                view()
                    .absolute()
                    .right(px(3.0))
                    .w(px(5.0))
                    .rounded_full()
                    .top(move || Length::Definite(DefiniteLength::Fraction(Percentage(geom.get().map(|g| g.0).unwrap_or(0.0)))))
                    .h(move || Length::Definite(DefiniteLength::Fraction(Percentage(geom.get().map(|g| g.1).unwrap_or(0.0)))))
                    .bg(move || draw::hsla(theme.get().fg(), 0.35))
                    .pointer_events(PointerEvents::None)
            },
        )
    };

    // The hidden input: text, pastes and input methods.
    let sink = {
        let (change, compose, paste_v, focus_v, blur) = (v.clone(), v.clone(), v.clone(), v.clone(), v.clone());
        let m = v.metrics;
        let pad = v.pad;
        input()
            .element_ref(&v.sink)
            .absolute()
            .left(move || Length::from(px(pad.get().0 + at.get().0 as f32 * m.get().cell_w)))
            .top(move || Length::from(px(pad.get().1 + at.get().1 as f32 * m.get().line_h)))
            .w(px(1.0))
            .h(move || Length::from(px(m.get().line_h)))
            .pointer_events(PointerEvents::None)
            .p_0()
            .border(px(0.0))
            .bg(AdaptiveColor::TRANSPARENT)
            .text_color(AdaptiveColor::TRANSPARENT)
            .opacity(0.02)
            .caret(false)
            .auto_correct(false)
            .auto_capitalize(AutoCapitalize::None)
            .paste_behavior(PasteBehavior::Report)
            .submit_behavior(SubmitBehavior::Submit)
            .value(String::new())
            .label(move || props.accessibility_label.get().unwrap_or_else(|| "Terminal".into()))
            .on_change(move |text: &str| change.sink_changed(text))
            .on_composition_change(move |c: &Composition| compose.sink_composed(c))
            .on_paste(move |p: &PasteEvent| paste_v.paste_or_key(&p.text, &p.uris))
            .on_focus(move || focus_v.focused.set(true))
            .on_blur(move || blur.focused.set(false))
    };

    let (down, mv, up, wh, ctx) = (v.clone(), v.clone(), v.clone(), v.clone(), v.clone());
    let hover_cx = v.cx.clone();
    let drop_v = v.clone();
    view()
        .overflow_hidden()
        .cursor({
            let c = v.pane_cursor;
            move || c.get()
        })
        .focusable(false)
        .bg(move || draw::hsla(theme.get().bg(), props.background_opacity.get().clamp(0.0, 1.0) as f32))
        .on_layout(on_layout)
        .on_press_down(move |e: &PressEvent| down.press_down(e))
        .on_mouse_move(move |e: &MouseEvent| mv.mouse_move(e))
        .on_mouse_enter({
            let cx = hover_cx.clone();
            move |_: &MouseEvent| cx.emit(NexTerminalEvent::Hover(true))
        })
        .on_mouse_leave({
            let cx = hover_cx.clone();
            move |_: &MouseEvent| cx.emit(NexTerminalEvent::Hover(false))
        })
        .on_mouse_up(move |e: &MouseEvent| up.mouse_up(e))
        .on_wheel(move |e: &WheelEvent| wh.wheel(e))
        .on_file_drag_enter({
            let cx = hover_cx.clone();
            move |_: &FileDragEvent| cx.emit(NexTerminalEvent::FileDrag(true))
        })
        .on_file_drag_leave({
            let cx = hover_cx.clone();
            move || cx.emit(NexTerminalEvent::FileDrag(false))
        })
        .on_file_drop(move |e: &FileDropEvent| drop_v.dropped(e))
        .on_context_menu(move |e: &ContextMenuEvent| {
            ctx.cx.emit(NexTerminalEvent::ContextMenu(e.position.x.0 as f64, e.position.y.0 as f64))
        })
        .child(
            view()
                .absolute()
                .left(move || Length::from(px(v.pad.get().0)))
                .top(move || Length::from(px(v.pad.get().1)))
                .right(move || Length::from(px(v.pad.get().0)))
                .bottom(move || Length::from(px(v.pad.get().1)))
                .overflow_hidden()
                .pointer_events(PointerEvents::None)
                .child(
                    view()
                        .absolute()
                        .left_0()
                        .right_0()
                        .bottom_0()
                        .top(move || Length::from(px(v.scroll_sub_y.get())))
                        .child(rows_view),
                ),
        )
        .child(composition_view)
        .child(cursor_view)
        .child(sink)
        .child(scrollbar)
}

/// Where the cursor is drawn (`x`, `y`: they move on the UI thread) and
/// where it is going, in points from the terminal's corner.
#[derive(Clone, Copy)]
struct Glide {
    x: AnimatedValue,
    y: AnimatedValue,
    to_x: AnimatedValue,
    to_y: AnimatedValue,
}

/// A cursor hidden no longer than this was hidden for a redraw (programs
/// hide it, draw, and show it again): it glides on from where it was.
const REDRAW: Duration = Duration::from_millis(100);

/// The cursor's cell, and what its place on screen is worked out from.
#[derive(Debug, Clone, Copy, PartialEq)]
struct CursorCell {
    pane: PaneId,
    col: u16,
    row: u16,
    /// A cell's width and height, and the padding before the first.
    grid: (f32, f32, f32, f32),
}

impl CursorCell {
    /// Its corner, on whole device pixels: a resting cursor has sharp edges.
    fn corner(&self, ratio: f32) -> (f32, f32) {
        let (w, h, left, top) = self.grid;
        let snap = |v: f32| (v * ratio).round() / ratio;
        (snap(left + self.col as f32 * w), snap(top + self.row as f32 * h))
    }

    /// Whether a cursor last seen at `from` and hidden for `hidden` since
    /// glides here: the program moved it. Another pane's cursor, other
    /// metrics or one long hidden is simply there.
    fn glides_from(&self, from: Option<&CursorCell>, hidden: Duration) -> bool {
        from.is_some_and(|f| f.pane == self.pane && f.grid == self.grid) && hidden <= REDRAW
    }
}

/// Follows the cursor of `term`: springs to each cell it moves to, keeping
/// its speed when the next move comes before it arrives.
fn cursor_glide(v: &View_, props: NexTerminalProps, term: impl Fn() -> Rc<PaneTerm> + 'static) -> Glide {
    let glide = Glide { x: animated_value(0.0), y: animated_value(0.0), to_x: animated_value(0.0), to_y: animated_value(0.0) };
    let (metrics, pad, focused) = (v.metrics, v.pad, v.focused);
    let cell = computed(move || {
        let t = term();
        t.cursor.with(|c| {
            c.visible.then(|| {
                let (cell_w, line_h) = metrics.with(|m| (m.cell_w, m.line_h));
                let (left, top) = pad.get();
                CursorCell { pane: t.id, col: c.x, row: c.y, grid: (cell_w, line_h, left, top) }
            })
        })
    });
    let last: Cell<Option<CursorCell>> = Cell::new(None);
    let hidden_at: Cell<Option<Instant>> = Cell::new(None);
    effect(move || {
        let ratio = pixel_ratio();
        let Some(to) = cell.get() else {
            hidden_at.set(Some(Instant::now()));
            return;
        };
        let hidden = hidden_at.take().map_or(Duration::ZERO, |at| at.elapsed());
        let from = last.replace(Some(to));
        let (x, y) = to.corner(ratio);
        glide.to_x.set(x);
        glide.to_y.set(y);
        let ms = untracked(|| {
            // Only the cursor with the keyboard: output elsewhere is not
            // worth a frame.
            let moves = focused.get() && props.active.get() && !reduce_motion();
            if moves { props.cursor_glide.get() as f32 } else { 0.0 }
        });
        if ms > 0.0 && to.glides_from(from.as_ref(), hidden) {
            let spring = Spring::new(ms);
            glide.x.spring(x, spring);
            glide.y.spring(y, spring);
        } else {
            glide.x.set(x);
            glide.y.set(y);
        }
    });
    glide
}

fn row_view(paint: Signal<Rc<RowPaint>>, m: Memo<Metrics>, row: usize) -> impl IntoElement {
    canvas(move || draw::draw(&paint.get(), &m.get()))
        .absolute()
        .left_0()
        .top(move || Length::from(px(row as f32 * m.get().line_h)))
        .w(move || Length::from(px(paint.with(|p| p.cols) as f32 * m.get().cell_w + 1.0)))
        .h(move || Length::from(px(m.get().line_h)))
        .pointer_events(PointerEvents::None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use nex_core::emu::Emulator;

    #[test]
    fn family_list_leads_with_the_first_monospaced_family() {
        let mono = |f: &str| ["Menlo", "SF Mono", "Meslo LG S"].contains(&f);
        // The font, fallbacks then defaults: the fallbacks follow the font.
        assert_eq!(
            family_list("SF Mono, PingFang SC, Apple Color Emoji, Meslo LG S, Menlo", mono, "Menlo"),
            r#""SF Mono", "PingFang SC", "Apple Color Emoji", "Meslo LG S", Menlo"#
        );
        // No font set: the proportional fallbacks before the first
        // monospaced default still come ahead of the other defaults.
        assert_eq!(
            family_list("PingFang SC, Apple Color Emoji, Meslo LG S, Menlo", mono, "Menlo"),
            r#""Meslo LG S", "PingFang SC", "Apple Color Emoji", Menlo"#
        );
        // Generic keywords and repeats are dropped.
        assert_eq!(
            family_list(r#"Missing Mono, "Menlo", monospace, pingfang sc, Menlo, PingFang SC"#, mono, "Menlo"),
            r#"Menlo, "Missing Mono", "pingfang sc""#
        );
        // Nothing monospaced: the platform's family leads.
        assert_eq!(family_list("Helvetica, PingFang SC, sans-serif", mono, "Menlo"), r#"Menlo, Helvetica, "PingFang SC""#);
        assert_eq!(family_list("", mono, "monospace"), "monospace");
    }

    /// A drag past a word's last letter, far along a row of cells that are
    /// not whole points wide, takes that letter in.
    #[test]
    fn a_drag_takes_in_the_letter_it_passed() {
        let mut emu = Emulator::new(120, 5, 10);
        let line = format!("{}https://a.b/70", "x".repeat(80));
        emu.feed(line.as_bytes());
        let term = emu.terminal();
        let last = line.len() as u16 - 1;
        for (cell, pad) in [(7.8f32, 12.0f32), (8.4, 12.0), (7.22, 0.0), (6.5, 7.5)] {
            let geometry = GestureGeometry { columns: 120, cell_width: keys::whole_cell(cell) as u32, padding_left: pad as u32, screen_height: 100 };
            let at = |col: f32| keys::in_whole_cells(pad + col * cell, pad, cell) as f64;
            // Just into the blank cell after it, and most of the way over it.
            for to in [last as f32 + 1.05, last as f32 + 0.9] {
                let mut gesture = Gesture::new().unwrap();
                let mut press = GPress::new().unwrap();
                press.set_position(at(80.1), 5.0).unwrap();
                press.apply(&mut gesture, term, term.grid_ref(viewport(80, 0)).unwrap()).unwrap();
                let mut drag = DragEvent::new().unwrap();
                drag.set_position(at(to), 5.0).unwrap();
                let sel = drag.apply(&mut gesture, term, term.grid_ref(viewport(to as u16, 0)).unwrap(), geometry).unwrap();
                term.set_selection(sel.as_ref()).unwrap();
                let text = term.format_selection_alloc(FormatOptions::new());
                assert_eq!(text.ok().flatten().map(|t| String::from_utf8_lossy(&t).into_owned()).as_deref(), Some("https://a.b/70"), "{cell} {to}");
            }
        }
    }

    #[test]
    fn the_cursor_glides_only_where_the_program_moved_it() {
        let at = CursorCell { pane: 1, col: 3, row: 2, grid: (7.8, 17.0, 10.0, 6.0) };
        let next = CursorCell { col: 4, ..at };
        assert!(next.glides_from(Some(&at), Duration::ZERO));
        // Hidden while the program redrew, then shown elsewhere.
        assert!(next.glides_from(Some(&at), Duration::from_millis(16)));
        assert!(!next.glides_from(Some(&at), Duration::from_secs(2)));
        // First seen, another pane's, or another font size.
        assert!(!next.glides_from(None, Duration::ZERO));
        assert!(!CursorCell { pane: 2, ..next }.glides_from(Some(&at), Duration::ZERO));
        assert!(!CursorCell { grid: (9.0, 20.0, 10.0, 6.0), ..next }.glides_from(Some(&at), Duration::ZERO));
    }

    #[test]
    fn a_resting_cursor_is_on_whole_pixels() {
        let at = CursorCell { pane: 1, col: 3, row: 2, grid: (7.8, 17.0, 10.0, 6.0) };
        assert_eq!(at.corner(2.0), (33.5, 40.0));
        assert_eq!(at.corner(1.0), (33.0, 40.0));
    }

    #[test]
    fn urls_under_the_pointer() {
        let line = "see https://example.com/a?b=1). and http://x.io";
        assert_eq!(find_url(line, 10).as_deref(), Some("https://example.com/a?b=1"));
        assert_eq!(find_url(line, 40).as_deref(), Some("http://x.io"));
        assert_eq!(find_url(line, 1), None);
        assert_eq!(find_url("(https://a.b/c_(d))", 3).as_deref(), Some("https://a.b/c_(d)"));
        assert_eq!(find_url("见：https://a.b/pull/69。接着", "见：https".len()).as_deref(), Some("https://a.b/pull/69"));
    }
}

// SPDX-License-Identifier: MIT

//! The embedded terminal: a drawing area over a shell on a pty, shown below the
//! file list and toggled with F4. One pane belongs to each tab; closing the
//! pane only hides it, so what the shell is running keeps running.

use std::{
    cell::{Cell, RefCell},
    path::{Path, PathBuf},
    rc::Rc,
    time::Duration,
};

use gtk::{gdk, glib, prelude::*};

use crate::ui::{
    browser::{BrowserView, WeakBrowserView},
    preferences::{PreferenceManager, TERMINAL_DEFAULT_HEIGHT, TERMINAL_MIN_HEIGHT},
};

use super::{
    emulator::Emulator,
    input,
    pty::{ExitReport, HANGUP_GRACE, Session, SessionEvent},
    render::{self, View},
    selection::Selection,
};

/// The grid a pane starts with, before its first allocation.
const DEFAULT_GRID: (u16, u16) = (24, 80);
/// How often the shell's output moves from the pty into the screen.
const DRAIN_INTERVAL: Duration = Duration::from_millis(16);
/// The cursor's blink half-period.
const BLINK_INTERVAL: Duration = Duration::from_millis(500);
/// Lines one wheel notch scrolls through the scrollback.
const WHEEL_LINES: usize = 3;
/// How long a height change waits before it is written to the state file.
const PERSIST_DELAY: Duration = Duration::from_millis(400);

#[derive(Clone)]
pub(in crate::ui) struct TerminalPane {
    state: Rc<PaneState>,
}

struct PaneState {
    area: gtk::DrawingArea,
    input_method: gtk::IMMulticontext,
    split: RefCell<Option<gtk::Paned>>,
    browser: RefCell<Option<WeakBrowserView>>,
    session: RefCell<Option<Rc<Session>>>,
    emulator: RefCell<Emulator>,
    selection: RefCell<Option<Selection>>,
    /// The line the pane shows instead of the shell, once it has gone.
    exit_line: RefCell<Option<String>>,
    /// The grid the pty and the screen currently hold.
    grid: Cell<(u16, u16)>,
    /// Set when the screen changed, so an idle shell costs no repaints.
    dirty: Cell<bool>,
    open: Cell<bool>,
    cursor_on: Cell<bool>,
    saved_height: Cell<i32>,
    /// A position the pane itself set, which GTK reports back afterwards.
    restoring: Cell<Option<i32>>,
    drain_running: Cell<bool>,
    blink_running: Cell<bool>,
    persist_pending: Cell<bool>,
}

impl TerminalPane {
    pub(in crate::ui) fn new() -> Self {
        let area = gtk::DrawingArea::new();
        area.add_css_class(super::PANE_CLASS);
        area.set_focusable(true);
        area.set_hexpand(true);
        area.set_vexpand(true);
        area.set_cursor_from_name(Some("text"));
        // The pane starts closed; only the toggle shows it.
        area.set_visible(false);
        let input_method = gtk::IMMulticontext::new();
        input_method.set_client_widget(Some(&area));
        let state = Rc::new(PaneState {
            area,
            input_method,
            split: RefCell::new(None),
            browser: RefCell::new(None),
            session: RefCell::new(None),
            emulator: RefCell::new(Emulator::new(DEFAULT_GRID.0, DEFAULT_GRID.1)),
            selection: RefCell::new(None),
            exit_line: RefCell::new(None),
            grid: Cell::new(DEFAULT_GRID),
            dirty: Cell::new(false),
            open: Cell::new(false),
            cursor_on: Cell::new(true),
            saved_height: Cell::new(TERMINAL_DEFAULT_HEIGHT),
            restoring: Cell::new(None),
            drain_running: Cell::new(false),
            blink_running: Cell::new(false),
            persist_pending: Cell::new(false),
        });
        state.install();
        Self { state }
    }

    /// The pane's own widget, for focus bookkeeping.
    pub(in crate::ui) fn widget(&self) -> gtk::Widget {
        self.state.area.clone().upcast()
    }

    /// Re-fits the pty grid and repaints once the terminal font changes.
    pub(in crate::ui) fn bind_font_changes(&self, preferences: &Rc<PreferenceManager>) {
        let weak = Rc::downgrade(&self.state);
        preferences.bind_preference(
            &self.state.area,
            PreferenceManager::terminal_font,
            move |_, _| {
                if let Some(state) = weak.upgrade() {
                    state.sync_grid();
                    state.area.queue_draw();
                }
            },
        );
    }

    /// Puts the pane under `split`, which the window layer built around the
    /// browser view, and remembers the height the last window closed with.
    pub(in crate::ui) fn attach_split(&self, split: &gtk::Paned, browser: &BrowserView) {
        let state = &self.state;
        state.split.replace(Some(split.clone()));
        state.browser.replace(Some(browser.downgrade()));
        state.saved_height.set(crate::ui::preferences::terminal_height());
        split.set_end_child(Some(&state.area));
        let weak = Rc::downgrade(state);
        split.connect_position_notify(move |split| {
            if let Some(state) = weak.upgrade() {
                state.divider_moved(split);
            }
        });
    }

    /// Shows the pane, starting its shell in `directory` when it has none yet;
    /// an open pane closes instead, since it keeps whatever it is running.
    pub(in crate::ui) fn open_at(&self, directory: Option<&Path>) {
        if self.state.open.get() {
            self.state.close();
        } else {
            self.state.open(directory);
        }
    }

    /// Whether the pane is showing, which is also whether it holds the keys.
    #[cfg(test)]
    pub(in crate::ui) fn is_open(&self) -> bool {
        self.state.open.get()
    }

    /// Ends the shell behind the pane, as closing a terminal window does.
    pub(in crate::ui) fn shutdown(&self) {
        let Some(session) = self.state.session.borrow_mut().take() else {
            return;
        };
        session.hang_up();
        // A shell that ignored the hangup is killed, then the pty is dropped.
        glib::timeout_add_local_once(HANGUP_GRACE, move || {
            session.kill();
        });
    }
}

impl PaneState {
    fn install(self: &Rc<Self>) {
        let weak = Rc::downgrade(self);
        self.area
            .set_draw_func(move |area, context, _, _| {
                if let Some(state) = weak.upgrade() {
                    state.draw(area, context);
                }
            });
        let weak = Rc::downgrade(self);
        self.input_method.connect_commit(move |_, text| {
            if let Some(state) = weak.upgrade() {
                state.write(text.as_bytes());
            }
        });
        let weak = Rc::downgrade(self);
        let focus = gtk::EventControllerFocus::new();
        focus.connect_enter(move |_| {
            if let Some(state) = weak.upgrade() {
                state.input_method.focus_in();
            }
        });
        let weak = Rc::downgrade(self);
        focus.connect_leave(move |_| {
            if let Some(state) = weak.upgrade() {
                state.input_method.focus_out();
            }
        });
        self.area.add_controller(focus);
        let weak = Rc::downgrade(self);
        let keys = gtk::EventControllerLegacy::new();
        keys.connect_event(move |_, event| {
            weak.upgrade().map_or(glib::Propagation::Proceed, |state| {
                state.key_pressed(event)
            })
        });
        self.area.add_controller(keys);
        let weak = Rc::downgrade(self);
        let wheel = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::VERTICAL);
        wheel.connect_scroll(move |_, _, delta| {
            if let Some(state) = weak.upgrade() {
                state.scrolled(delta);
            }
            glib::Propagation::Stop
        });
        self.area.add_controller(wheel);
        let weak = Rc::downgrade(self);
        let drag = gtk::GestureDrag::new();
        drag.set_button(gdk::BUTTON_PRIMARY);
        drag.connect_drag_begin(move |_, x, y| {
            if let Some(state) = weak.upgrade() {
                state.selection_began(x, y);
            }
        });
        let weak = Rc::downgrade(self);
        drag.connect_drag_update(move |gesture, offset_x, offset_y| {
            if let Some(state) = weak.upgrade() {
                state.selection_dragged(gesture, offset_x, offset_y);
            }
        });
        let weak = Rc::downgrade(self);
        drag.connect_drag_end(move |_, _, _| {
            if let Some(state) = weak.upgrade() {
                state.selection_ended();
            }
        });
        self.area.add_controller(drag);
    }

    fn draw(&self, area: &gtk::DrawingArea, context: &cairo::Context) {
        let emulator = self.emulator.borrow();
        let screen = emulator.screen();
        let selection = self.selection.borrow();
        let exit_line = self.exit_line.borrow();
        // One measurement a frame, shared by the grid and the input method.
        let metrics = render::metrics(area);
        render::paint(
            area,
            context,
            metrics,
            &View {
                screen,
                selection: selection.as_ref(),
                exit_line: exit_line.as_deref(),
                cursor_on: render::cursor_visible(screen, self.cursor_on.get()),
            },
        );
        // The input method draws its own preedit at the cursor.
        let (row, col) = screen.cursor_position();
        self.input_method.set_cursor_location(&gdk::Rectangle::new(
            (f64::from(col) * metrics.width) as i32,
            (f64::from(row) * metrics.height) as i32,
            metrics.width as i32,
            metrics.height as i32,
        ));
    }

    fn open(self: &Rc<Self>, directory: Option<&Path>) {
        if self.open.replace(true) {
            return;
        }
        self.area.set_visible(true);
        if let Some(split) = self.split.borrow().clone()
            && split.height() > 0
        {
            let height = self.saved_height.get().max(TERMINAL_MIN_HEIGHT);
            let position = (split.height() - height).max(0);
            self.restoring.set(Some(position));
            split.set_position(position);
        }
        self.ensure_session(directory);
        self.sync_grid();
        self.start_blink();
        self.area.queue_draw();
        // A surface shown this frame cannot take focus until it is allocated.
        if !self.area.grab_focus() {
            let area = self.area.downgrade();
            glib::idle_add_local_once(move || {
                if let Some(area) = area.upgrade() {
                    area.grab_focus();
                }
            });
        }
    }

    fn close(self: &Rc<Self>) {
        if !self.open.replace(false) {
            return;
        }
        if let Some(split) = self.split.borrow().clone() {
            let height = split.height() - split.position();
            if height >= TERMINAL_MIN_HEIGHT {
                self.saved_height.set(height);
            }
            self.restoring.set(Some(i32::MAX));
            split.set_position(i32::MAX);
        }
        self.area.set_visible(false);
        self.selection.replace(None);
        self.persist_height();
        if let Some(browser) = self.browser() {
            browser.focus_file_view();
        }
    }

    /// The pane owns the divider while it is open, so a drag is the new height.
    fn divider_moved(self: &Rc<Self>, split: &gtk::Paned) {
        if self.restoring.take() == Some(split.position()) {
            return;
        }
        if !self.open.get() || split.height() <= 0 {
            return;
        }
        let height = split.height() - split.position();
        if height < TERMINAL_MIN_HEIGHT {
            return;
        }
        self.saved_height.set(height);
        self.persist_height();
    }

    fn persist_height(self: &Rc<Self>) {
        if self.persist_pending.replace(true) {
            return;
        }
        let weak = Rc::downgrade(self);
        glib::timeout_add_local_once(PERSIST_DELAY, move || {
            if let Some(state) = weak.upgrade() {
                state.persist_pending.set(false);
                crate::ui::preferences::set_terminal_height(state.saved_height.get());
            }
        });
    }

    fn start_blink(self: &Rc<Self>) {
        if self.blink_running.replace(true) {
            return;
        }
        let weak = Rc::downgrade(self);
        glib::timeout_add_local(BLINK_INTERVAL, move || {
            let Some(state) = weak.upgrade() else {
                return glib::ControlFlow::Break;
            };
            if !state.open.get() {
                state.blink_running.set(false);
                return glib::ControlFlow::Break;
            }
            state.cursor_on.set(!state.cursor_on.get());
            state.area.queue_draw();
            glib::ControlFlow::Continue
        });
    }

    /// Starts the shell in the folder the pane was opened for, or in the tab's
    /// own folder for the key; a pane that already has one keeps it.
    fn ensure_session(self: &Rc<Self>, directory: Option<&Path>) {
        if self.session.borrow().is_some() {
            return;
        }
        let directory = directory.map(Path::to_path_buf).or_else(|| {
            self.browser()
                .and_then(|browser| browser.browser().active_location())
                .and_then(|location| location.native_path().map(Path::to_path_buf))
        });
        let (rows, cols) = self.grid.get();
        match Session::spawn(&shell(), directory.as_deref(), rows, cols) {
            Ok(session) => {
                self.session.replace(Some(Rc::new(session)));
                self.exit_line.replace(None);
                self.start_drain();
            }
            Err(error) => {
                tracing::warn!(%error, "unable to start the terminal shell");
                self.exit_line
                    .replace(Some(crate::i18n::tr("Unable to open terminal")));
                self.area.queue_draw();
            }
        }
    }

    fn restart(self: &Rc<Self>) {
        self.exit_line.replace(None);
        self.sync_grid();
        self.ensure_session(None);
        self.area.queue_draw();
    }

    fn start_drain(self: &Rc<Self>) {
        if self.drain_running.replace(true) {
            return;
        }
        let weak = Rc::downgrade(self);
        glib::timeout_add_local(DRAIN_INTERVAL, move || {
            weak.upgrade()
                .map_or(glib::ControlFlow::Break, |state| state.drain())
        });
    }

    fn drain(self: &Rc<Self>) -> glib::ControlFlow {
        loop {
            let Some(session) = self.session.borrow().as_ref().cloned() else {
                break;
            };
            let Some(event) = session.poll() else {
                break;
            };
            match event {
                SessionEvent::Output(bytes) => {
                    let replies = {
                        let mut emulator = self.emulator.borrow_mut();
                        emulator.feed(&bytes);
                        emulator.replies(&bytes, || render::reported_colors(&self.area))
                    };
                    for reply in replies {
                        session.write(&reply);
                    }
                    self.selection.replace(None);
                    self.dirty.set(true);
                }
                SessionEvent::Exited(report) => {
                    self.session.replace(None);
                    self.exit_line.replace(Some(exit_line(report)));
                    self.dirty.set(true);
                }
            }
        }
        self.sync_grid();
        if self.dirty.replace(false) {
            self.area.queue_draw();
        }
        if self.session.borrow().is_some() {
            glib::ControlFlow::Continue
        } else {
            self.drain_running.set(false);
            glib::ControlFlow::Break
        }
    }

    /// Fits the grid the pty is told about to the pane's own allocation.
    fn sync_grid(&self) {
        if !self.open.get() || self.area.width() <= 0 || self.area.height() <= 0 {
            return;
        }
        let metrics = render::metrics(&self.area);
        let banner = if self.exit_line.borrow().is_some() {
            render::banner_height(metrics)
        } else {
            0.0
        };
        let columns = (f64::from(self.area.width()) / metrics.width).floor();
        let rows = ((f64::from(self.area.height()) - banner) / metrics.height).floor();
        let grid = (rows.max(1.0) as u16, columns.max(1.0) as u16);
        if grid == self.grid.get() {
            return;
        }
        self.grid.set(grid);
        self.dirty.set(true);
        self.emulator.borrow_mut().resize(grid.0, grid.1);
        if let Some(session) = self.session.borrow().as_ref() {
            session.resize(grid.0, grid.1);
        }
    }

    fn key_pressed(self: &Rc<Self>, event: &gdk::Event) -> glib::Propagation {
        if event.event_type() != gdk::EventType::KeyPress {
            return glib::Propagation::Proceed;
        }
        let Some(key) = event.downcast_ref::<gdk::KeyEvent>() else {
            return glib::Propagation::Proceed;
        };
        let name = key.keyval();
        let state = key.modifier_state();
        let control = state.contains(gdk::ModifierType::CONTROL_MASK);
        let shift = state.contains(gdk::ModifierType::SHIFT_MASK);
        let alt = state.contains(gdk::ModifierType::ALT_MASK);
        let exited = self.exit_line.borrow().is_some();
        if exited {
            if matches!(name, gdk::Key::Return | gdk::Key::KP_Enter | gdk::Key::ISO_Enter) {
                self.restart();
            } else if name == gdk::Key::Escape {
                self.close();
            }
            return glib::Propagation::Stop;
        }
        if control && shift {
            if matches!(name, gdk::Key::C | gdk::Key::c) {
                self.copy();
                return glib::Propagation::Stop;
            }
            if matches!(name, gdk::Key::V | gdk::Key::v) {
                self.paste();
                return glib::Propagation::Stop;
            }
        }
        // An input method owns its own keys; the terminal only reads what is left.
        if !control && !alt && self.input_method.filter_keypress(event) {
            return glib::Propagation::Stop;
        }
        let encoded = {
            let emulator = self.emulator.borrow();
            input::encode(key, emulator.screen())
        };
        let Some(bytes) = encoded else {
            return glib::Propagation::Proceed;
        };
        self.write(&bytes);
        glib::Propagation::Stop
    }

    fn write(&self, bytes: &[u8]) {
        let Some(session) = self.session.borrow().as_ref().cloned() else {
            return;
        };
        session.write(bytes);
        // Typing returns to the live screen, as a terminal does.
        if self.emulator.borrow().screen().scrollback() > 0 {
            self.emulator.borrow_mut().screen_mut().set_scrollback(0);
            self.area.queue_draw();
        }
    }

    fn scrolled(&self, delta: f64) {
        if self.emulator.borrow().screen().scrollback_capacity() == 0 {
            return;
        }
        let mut emulator = self.emulator.borrow_mut();
        let screen = emulator.screen_mut();
        let offset = screen.scrollback();
        let next = if delta < 0.0 {
            (offset + WHEEL_LINES).min(screen.scrollback_len())
        } else {
            offset.saturating_sub(WHEEL_LINES)
        };
        if next == offset {
            return;
        }
        screen.set_scrollback(next);
        drop(emulator);
        self.area.queue_draw();
    }

    fn selection_began(&self, x: f64, y: f64) {
        let point = self.point_at(x, y);
        self.selection.replace(point.map(Selection::new));
        self.area.queue_draw();
    }

    fn selection_dragged(&self, gesture: &gtk::GestureDrag, offset_x: f64, offset_y: f64) {
        let Some((start_x, start_y)) = gesture.start_point() else {
            return;
        };
        let Some(point) = self.point_at(start_x + offset_x, start_y + offset_y) else {
            return;
        };
        {
            let mut selection = self.selection.borrow_mut();
            let Some(selection) = selection.as_mut() else {
                return;
            };
            selection.drag_to(point);
        }
        self.area.queue_draw();
    }

    fn selection_ended(&self) {
        let empty = self
            .selection
            .borrow()
            .as_ref()
            .is_some_and(Selection::is_empty);
        if empty {
            self.selection.replace(None);
        }
        self.area.queue_draw();
    }

    /// The grid cell a position in the pane lands on.
    fn point_at(&self, x: f64, y: f64) -> Option<super::selection::GridPoint> {
        let emulator = self.emulator.borrow();
        render::cell_at(&self.area, emulator.screen(), x, y)
    }

    fn copy(&self) {
        let text = {
            let emulator = self.emulator.borrow();
            let selection = self.selection.borrow();
            selection
                .as_ref()
                .and_then(|selection| selection.text(emulator.screen()))
        };
        if let Some(text) = text {
            self.area.clipboard().set_text(&text);
        }
    }

    fn paste(self: &Rc<Self>) {
        let area = self.area.clone();
        let weak = Rc::downgrade(self);
        glib::MainContext::default().spawn_local(async move {
            let Ok(Some(text)) = area.clipboard().read_text_future().await else {
                return;
            };
            let Some(state) = weak.upgrade() else {
                return;
            };
            let bracketed = state.emulator.borrow().screen().bracketed_paste();
            state.write(&input::paste(&text, bracketed));
        });
    }

    fn browser(&self) -> Option<BrowserView> {
        self.browser.borrow().as_ref().and_then(WeakBrowserView::upgrade)
    }
}

/// The shell a new terminal starts: the one the session was started with, or
/// the POSIX shell.
fn shell() -> PathBuf {
    std::env::var_os("SHELL")
        .map(PathBuf::from)
        .filter(|shell| !shell.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("/bin/sh").to_path_buf())
}

fn exit_line(report: ExitReport) -> String {
    match report {
        ExitReport::Code(status) => rust_i18n::t!(
            "Process exited with status %{status}. Press Enter to start a new shell, Esc to close the panel.",
            status = status
        )
        .into_owned(),
        ExitReport::Signal(signal) => rust_i18n::t!(
            "Process was killed by signal %{signal}. Press Enter to start a new shell, Esc to close the panel.",
            signal = signal
        )
        .into_owned(),
    }
}

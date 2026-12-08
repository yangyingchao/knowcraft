// SPDX-License-Identifier: MIT

use std::{cell::RefCell, rc::Rc};

use gtk::{gio, prelude::*};

use crate::model::Location;
use crate::ui::{
    blur::BlurBin, browser::BrowserView, preferences::PreferenceManager, preview::PreviewDrawer,
    terminal::TerminalPane,
};

use super::{SidebarView, TypeToSearch, keyboard};

mod input;
mod knowledge_actions;
mod layout;
mod search;
mod settings;
mod tabs;

pub(super) use tabs::{TabWindow, is_tab_shortcut};

pub(super) struct WindowContent {
    pub(super) browser: BrowserView,
    pub(super) sidebar: SidebarView,
    preview: PreviewDrawer,
    /// The embedded terminal below the file list; one per tab.
    terminal: TerminalPane,
    header: layout::Header,
    overlay: gtk::Overlay,
    blurred_root: BlurBin,
    footer: layout::FooterBinding,
    actions: gio::SimpleActionGroup,
    key_controllers: RefCell<Vec<gtk::EventController>>,
}

impl WindowContent {
    pub(super) fn new(
        window: &gtk::ApplicationWindow,
        preferences: &Rc<PreferenceManager>,
    ) -> Self {
        let browser = super::browser_for_window();
        let preview = layout::preview(&browser, preferences);
        let header = layout::Header::new(window, &browser, preferences);
        let sidebar = super::build_sidebar(browser.clone(), preferences.clone(), false);
        let terminal = TerminalPane::new();
        terminal.bind_font_changes(preferences);
        let toggling_terminal = terminal.clone();
        browser.set_terminal_toggle(Rc::new(move |location: Option<Location>| {
            toggling_terminal.open_at(location.as_ref().and_then(Location::native_path));
        }));
        let root = layout::browser_layout(
            &browser,
            &preview,
            &sidebar,
            &terminal,
            &header,
            preferences,
        );
        let footer = layout::FooterBinding::new(window, &root, &browser, preferences);
        input::install_mouse_history(&root, &browser);
        crate::ui::scrolling::install_autoscroll_stop(&root);
        let overlay = gtk::Overlay::new();
        overlay.add_css_class("tab-context");
        let blurred_root = BlurBin::new(&root);
        overlay.set_child(Some(&blurred_root));
        Self {
            browser,
            sidebar,
            preview,
            terminal,
            header,
            overlay,
            blurred_root,
            footer,
            actions: gio::SimpleActionGroup::new(),
            key_controllers: RefCell::new(Vec::new()),
        }
    }

    #[cfg(test)]
    pub(super) fn bind(
        &self,
        window: &gtk::ApplicationWindow,
        preferences: &Rc<PreferenceManager>,
    ) {
        self.bind_context(window, preferences);
        self.activate_actions(window);
        window.set_child(Some(&self.overlay));
        super::install_modal_focus_trap(window);
        crate::ui::keys::install_native_aliases(window);
        self.browser
            .set_as_modal_focus_fallback(window.upcast_ref());
    }

    fn activate_actions(&self, window: &gtk::ApplicationWindow) {
        for name in self.actions.list_actions() {
            if let Some(action) = self.actions.lookup_action(&name) {
                window.add_action(&action);
            }
        }
    }

    fn bind_context(&self, window: &gtk::ApplicationWindow, preferences: &Rc<PreferenceManager>) {
        search::install(window, self);
        install_browser_actions(window, &self.actions, &self.browser, preferences);
        knowledge_actions::install(window, self);
        settings::install(window, self, preferences);
        let click_browser = self.browser.clone();
        let click = gtk::GestureClick::new();
        click.set_propagation_phase(gtk::PropagationPhase::Capture);
        click.connect_pressed(move |gesture, _, x, y| {
            if let Some(window) = gesture.widget() {
                click_browser.dismiss_filter_on_outside_click(&window, x, y);
            }
        });
        self.overlay.add_controller(click);
        input::install_edit_cancellation(&self.overlay, &self.browser);
        let top_bar = crate::ui::top_bar_navigation::TopBarNavigation::new(
            &self.header.content,
            &self.sidebar.widget,
            self.header.sidebar_toggle.upcast_ref(),
        );
        let controllers = keyboard::install_on(
            window,
            &self.overlay,
            &self.sidebar,
            keyboard::DispatcherParts {
                view: self.browser.clone(),
                top_bar,
                preview: self.preview.clone(),
                type_to_search: TypeToSearch {
                    view: self.browser.clone(),
                    preferences: preferences.clone(),
                },
                shortcuts: self.footer.shortcuts.clone(),
                history: crate::services::NavigationHistory::shared(),
            },
        );
        self.key_controllers.borrow_mut().extend(controllers);
    }

    #[cfg(test)]
    pub(super) fn settings_button(&self) -> &gtk::Button {
        &self.header.settings
    }

    #[cfg(test)]
    pub(super) fn minimize_button(&self) -> &gtk::Button {
        &self.header.minimize
    }

    #[cfg(test)]
    pub(super) fn maximize_button(&self) -> &gtk::Button {
        &self.header.maximize
    }

    #[cfg(test)]
    pub(super) fn close_button(&self) -> &gtk::Button {
        &self.header.close
    }

    #[cfg(test)]
    pub(super) fn sidebar_toggle(&self) -> &gtk::ToggleButton {
        self.header.sidebar_toggle.upcast_ref()
    }

    #[cfg(test)]
    pub(super) fn sidebar_visible(&self) -> bool {
        self.sidebar.widget.is_visible()
    }

    #[cfg(test)]
    pub(super) fn overlay(&self) -> &gtk::Overlay {
        &self.overlay
    }

    #[cfg(test)]
    pub(super) fn terminal_is_open(&self) -> bool {
        self.terminal.is_open()
    }

    /// gtk_window_destroy() unrealizes a window but frees it only with its last
    /// reference, which its own closures can hold, so cleanup cannot wait for
    /// the destroy signal.
    #[cfg(test)]
    pub(super) fn connect_cleanup(self, window: &gtk::ApplicationWindow) {
        window.connect_unrealize(move |_| self.dispose());
    }

    /// Frees a closed tab. The tab's widgets and the closures that capture
    /// them form reference cycles that nothing else breaks, so every widget is
    /// disposed as `gtk_window_destroy` disposes a window.
    pub(super) fn destroy(&self) {
        self.dispose();
        dispose_widget_tree(self.overlay.upcast_ref());
    }

    fn dispose(&self) {
        // The tab's shell hangs up with the tab, whatever the pane was showing.
        self.terminal.shutdown();
        for controller in self.key_controllers.take() {
            if let Some(widget) = controller.widget() {
                widget.remove_controller(&controller);
            }
        }
        self.footer.shortcuts.dismiss_prompt();
        self.footer.shortcuts.dispose();
        self.footer.disconnect_clipboard();
        self.preview.clear_target();
        let browser = self.browser.browser();
        browser.bump_navigation_generation();
        browser.clear_observer();
        self.browser.dispose_file_progress();
        browser.cancel_background_operations();
        browser.cancel_file_operation();
        self.browser.finish_navigation_cleanup();
        self.sidebar.disconnect();
        PreferenceManager::shared().release_bindings_within(&self.overlay);
        let controllers = self.overlay.observe_controllers();
        while let Some(controller) = controllers.item(0).and_downcast::<gtk::EventController>() {
            self.overlay.remove_controller(&controller);
        }
    }
}

/// Adds a `win.<name>` action that does nothing while a modal layer other than
/// `own_layer` is on top or an inline edit owns the listing. The key dispatcher
/// runs window actions after yielding to those owners, so the check lives in the
/// action rather than in the dispatcher.
fn add_guarded_window_action(
    window: &gtk::ApplicationWindow,
    actions: &gio::SimpleActionGroup,
    name: &str,
    browser: &BrowserView,
    own_layer: Option<gtk::Widget>,
    run: impl Fn() + 'static,
) {
    let action = gio::SimpleAction::new(name, None);
    let window = window.downgrade();
    let browser = browser.clone();
    action.connect_activate(move |_, _| {
        let Some(window) = window.upgrade() else {
            return;
        };
        if super::foreign_modal_visible(&window, own_layer.as_ref())
            || browser.inline_edit_is_open()
        {
            return;
        }
        run();
    });
    actions.add_action(&action);
}

fn install_browser_actions(
    window: &gtk::ApplicationWindow,
    actions: &gio::SimpleActionGroup,
    browser: &BrowserView,
    preferences: &Rc<PreferenceManager>,
) {
    let editor_view = browser.clone();
    add_guarded_window_action(window, actions, "open-in-editor", browser, None, move || {
        editor_view.open_in_editor();
    });
    let terminal_view = browser.clone();
    add_guarded_window_action(window, actions, "open-terminal", browser, None, move || {
        terminal_view.open_terminal();
    });
    let external_terminal_view = browser.clone();
    add_guarded_window_action(
        window,
        actions,
        "open-terminal-external",
        browser,
        None,
        move || {
            external_terminal_view.open_external_terminal();
        },
    );
    let file_manager_view = browser.clone();
    add_guarded_window_action(
        window,
        actions,
        "open-file-manager",
        browser,
        None,
        move || {
            file_manager_view.open_file_manager();
        },
    );
    let refresh_view = browser.clone();
    add_guarded_window_action(window, actions, "refresh", browser, None, move || {
        refresh_view.refresh();
    });
    let toggle_preferences = preferences.clone();
    add_guarded_window_action(
        window,
        actions,
        "toggle-arrow-scope",
        browser,
        None,
        move || {
            let next = !toggle_preferences.arrow_navigation_scoped();
            toggle_preferences.set_arrow_navigation_scoped(next);
        },
    );
}

/// Disposes `root`, which must no longer have a parent, and whatever of its tree
/// survives that. Dispose drops a widget's signal handlers and controllers, so
/// a cycle through closures capturing the widget is broken while references
/// to it remain. Widgets nothing else holds are freed by their parent's
/// dispose, as on window destruction; a widget its parent keeps, such as a
/// range's slider, is left to that parent.
#[expect(
    unsafe_code,
    reason = "glib-rs marks g_object_run_dispose unsafe because later use of the object is undefined"
)]
fn dispose_widget_tree(root: &gtk::Widget) {
    let mut tree = vec![root.downgrade()];
    let mut index = 0;
    while let Some(widget) = tree.get(index).and_then(glib::WeakRef::upgrade) {
        let mut child = widget.first_child();
        while let Some(current) = child {
            child = current.next_sibling();
            tree.push(current.downgrade());
        }
        index += 1;
    }
    for widget in tree.iter().filter_map(glib::WeakRef::upgrade) {
        if widget.parent().is_some() {
            continue;
        }
        let controllers = widget.observe_controllers();
        while let Some(controller) = controllers.item(0).and_downcast::<gtk::EventController>() {
            widget.remove_controller(&controller);
        }
        // SAFETY: the tab is closed and nothing presents these widgets again;
        // they stay valid objects until their last reference is dropped.
        unsafe { widget.run_dispose() };
    }
}

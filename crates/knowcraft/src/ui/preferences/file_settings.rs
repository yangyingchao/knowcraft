// SPDX-License-Identifier: MIT

//! Folders and files: startup folder and tabs, folder colors and icons, devices, drops, dates, and updates.

use super::*;

impl PreferenceManager {
    pub fn folder_peeking(&self) -> bool {
        self.preferences.borrow().folder_peeking
    }

    pub fn set_folder_peeking(&self, enabled: bool) {
        self.preferences.borrow_mut().folder_peeking = enabled;
        self.save_preferences();
    }

    pub fn folder_color(&self, path: &Path) -> Option<FolderColorValue> {
        let (colors, _) = ui_state::item_customizations();
        if colors.is_empty() {
            return None;
        }
        FolderColorValue::parse(colors.get(path.to_string_lossy().as_ref())?)
    }

    pub fn set_folder_color(&self, path: &Path, color: Option<FolderColorValue>) {
        self.set_folder_colors(&[path.to_path_buf()], color);
    }

    pub fn set_folder_colors(&self, paths: &[PathBuf], color: Option<FolderColorValue>) {
        if paths.is_empty() {
            return;
        }
        let stored = color.as_ref().map(FolderColorValue::to_preference_string);
        let changed = ui_state::update_item_customizations(|colors, _| {
            let mut changed = false;
            for path in paths {
                let key = path.to_string_lossy().into_owned();
                match &stored {
                    Some(color) => {
                        let previous = colors.insert(key, color.clone());
                        changed |= previous.as_ref() != Some(color);
                    }
                    None => changed |= colors.remove(&key).is_some(),
                }
            }
            changed
        });
        if changed {
            ui_state::save_item_customizations();
            self.publish_state_change();
        }
        super::super::thumbnail::refresh_customized_icons(paths);
    }

    pub fn custom_icon(&self, path: &Path) -> Option<String> {
        let (_, icons) = ui_state::item_customizations();
        if icons.is_empty() {
            return None;
        }
        icons
            .get(path.to_string_lossy().as_ref())
            .filter(|name| crate::assets::icons::is_customization_choice(name))
            .cloned()
    }

    pub fn set_custom_icon(&self, path: &Path, icon_name: Option<&str>) {
        let name = icon_name
            .filter(|name| crate::assets::icons::is_customization_choice(name))
            .map(str::to_owned);
        let key = path.to_string_lossy().into_owned();
        let changed = ui_state::update_item_customizations(|_, icons| match &name {
            Some(name) => {
                let previous = icons.insert(key.clone(), name.clone());
                previous.as_ref() != Some(name)
            }
            None => icons.remove(&key).is_some(),
        });
        if changed {
            ui_state::save_item_customizations();
            self.publish_state_change();
        }
        super::super::thumbnail::refresh_customized_icons(&[path.to_path_buf()]);
    }

    pub fn clear_item_customization(&self, path: &Path) {
        let key = path.to_string_lossy().into_owned();
        let changed = ui_state::update_item_customizations(|colors, icons| {
            let color = colors.remove(&key).is_some();
            color | icons.remove(&key).is_some()
        });
        if changed {
            ui_state::save_item_customizations();
            self.publish_state_change();
        }
        super::super::thumbnail::refresh_customized_icons(&[path.to_path_buf()]);
    }

    pub fn watch_network_folders(&self) -> bool {
        self.preferences.borrow().watch_network_folders
    }

    pub fn set_watch_network_folders(&self, enabled: bool) {
        self.preferences.borrow_mut().watch_network_folders = enabled;
        self.save_preferences();
    }

    pub fn restore_tabs(&self) -> bool {
        self.preferences.borrow().restore_tabs
    }

    pub fn set_restore_tabs(&self, enabled: bool) {
        self.preferences.borrow_mut().restore_tabs = enabled;
        if !enabled {
            super::super::tabs_session::remove();
        }
        self.save_preferences();
    }

    pub(in crate::ui) fn device_label(&self, device_id: &str) -> Option<String> {
        ui_state::device_labels()
            .get(device_id)
            .filter(|label| !label.trim().is_empty() && is_storable_label(label))
            .cloned()
    }

    pub(in crate::ui) fn set_device_label(&self, device_id: &str, label: &str) {
        let label = label.trim();
        if device_id.is_empty() || !is_storable_label(label) {
            return;
        }
        let stored = (!label.is_empty()).then(|| label.to_owned());
        let changed = ui_state::update_device_labels(|labels| match &stored {
            Some(label) => {
                let previous = labels.insert(device_id.to_owned(), label.clone());
                previous.as_ref() != Some(label)
            }
            None => labels.remove(device_id).is_some(),
        });
        if changed {
            self.publish_state_change();
        }
    }

    pub(in crate::ui) fn send_to_recent_destinations(&self, device_id: &str) -> Vec<PathBuf> {
        ui_state::send_to_recent_destinations(device_id)
    }

    pub(in crate::ui) fn remember_send_to_destination(
        &self,
        device_id: &str,
        relative_path: &Path,
        remove_relative_path: Option<&Path>,
    ) {
        ui_state::remember_send_to_destination(device_id, relative_path, remove_relative_path);
    }

    pub fn open_folder_after_drop(&self) -> bool {
        self.preferences.borrow().open_folder_after_drop
    }

    pub fn set_open_folder_after_drop(&self, enabled: bool) {
        self.preferences.borrow_mut().open_folder_after_drop = enabled;
        self.save_preferences();
    }

    /// The editor command the user set; `None` falls back to `$EDITOR`/`$VISUAL`.
    pub fn external_editor(&self) -> Option<String> {
        self.preferences.borrow().external_editor.clone()
    }

    pub fn set_external_editor(&self, editor: Option<String>) {
        if self.external_editor() == editor {
            return;
        }
        self.preferences.borrow_mut().external_editor = editor;
        self.save_preferences();
    }

    pub fn date_format(&self) -> crate::util::DateFormat {
        crate::util::DateFormat::parse(&self.preferences.borrow().date_format)
    }

    pub fn set_date_format(&self, format: crate::util::DateFormat) {
        if self.date_format() == format {
            return;
        }
        self.preferences.borrow_mut().date_format = format.as_str().to_owned();
        crate::util::set_date_format(format);
        self.save_preferences();
    }

    pub fn cross_volume_drop_strategy(&self) -> CrossVolumeDropStrategy {
        CrossVolumeDropStrategy::parse(&self.preferences.borrow().cross_volume_drop_strategy)
    }

    pub fn set_cross_volume_drop_strategy(&self, strategy: CrossVolumeDropStrategy) {
        if self.cross_volume_drop_strategy() == strategy {
            return;
        }
        self.preferences.borrow_mut().cross_volume_drop_strategy = strategy.as_str().to_owned();
        self.save_preferences();
    }
}

/// Device labels are short single-line names.
fn is_storable_label(label: &str) -> bool {
    label.chars().count() <= 255 && !label.chars().any(char::is_control)
}

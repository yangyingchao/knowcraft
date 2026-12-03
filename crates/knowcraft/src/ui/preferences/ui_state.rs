// SPDX-License-Identifier: MIT

//! Transient window state in `state.toml`: how the window looked last time, not
//! what the user chose on a settings page. It holds the widths, column choices
//! and sidebar switches the window itself produces, the preview panel's own
//! view toggles, which have no settings page, and the values that used to live
//! in `preview.toml` and `settings.toml`.

use std::{
    cell::RefCell,
    collections::HashMap,
    fs, io,
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};

use crate::storage::{atomic_write, file_stamp, state_directory, writer};

use super::super::{
    browser_modes::{BrowserDensity, FrameDensity},
    icons_cell::{MAX_ICONS_THUMBNAIL_SIZE, MIN_ICONS_THUMBNAIL_SIZE},
};
use super::{
    DensityScale, ListColumnId, ListColumns, default_browser_density, default_frame_density,
    default_full_volume, default_icons_thumbnail_size, default_list_column_order, normalized_volume,
    sanitize_list_column_order, sanitize_list_hidden_columns, store_density, stored_density,
};

const FILE_NAME: &str = "state.toml";
/// Where the preview width was saved before the state file existed.
const LEGACY_PREVIEW_FILE: &str = "preview.toml";
/// The only version of the legacy preview file this version understands.
const LEGACY_PREVIEW_VERSION: u32 = 1;
/// Wider than any supported viewport; larger values signal a damaged file.
const WIDTH_SENTINEL: i32 = 16_384;

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
struct StoredState {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    preview_width: Option<i32>,
    /// 内嵌终端面板的高度：只是窗口自己产生的值，用户没打开过终端就什么都不写。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    terminal_height: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    browser_list_columns: Option<ListColumns>,
    /// 预览面板底部的相关文献区块是否显示；默认显示，所以只存用户关掉过的状态。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    preview_related_documents: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    chooser_column_width: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    browser_column_width: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    chooser_list_columns: Option<ListColumns>,
    /// `None` means the default order.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    list_column_order: Option<Vec<ListColumnId>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    list_hidden_columns: Option<Vec<ListColumnId>>,
    /// The sidebar and its sections: `None` keeps the default, so a window that
    /// never touched them writes nothing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    sidebar_expanded: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    sidebar_compact: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    sidebar_pinned_collapsed: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    sidebar_devices_collapsed: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    sidebar_places_collapsed: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    sidebar_knowcraft_collapsed: Option<bool>,
    /// The browsing view's own switches and the preview panel's controls.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    show_hidden: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    preview_muted: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    preview_volume: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    preview_text_wrap: Option<bool>,
    /// 每台设备最近投递过的目录：用出来的记录，不是设置页里的选项。
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    send_to_recent_destinations: HashMap<String, Vec<PathBuf>>,
    /// 列表密度：标题栏外观菜单里的滑杆。`None` 是默认密度。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    browser_density: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    browser_density_custom_px: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    frame_density: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    frame_density_custom_px: Option<u8>,
    /// 列表是否按文件类型分组：外观菜单的开关，默认关。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    group_by_type: Option<bool>,
    /// 图标视图的默认缩略图尺寸；每个文件夹自己的尺寸在 folder-views.toml。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    icons_thumbnail_size: Option<i32>,
    /// 文件夹外观与设备名：按绝对路径、设备 id 记的用出来的键。
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    folder_colors: HashMap<String, String>,
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    custom_icons: HashMap<String, String>,
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    device_labels: HashMap<String, String>,
}

#[derive(Deserialize)]
struct LegacyPreview {
    #[serde(default)]
    version: u32,
    #[serde(default)]
    preview_width: i32,
}

thread_local! {
    static STORED: RefCell<Option<StoredState>> = const { RefCell::new(None) };
}

pub(in crate::ui) fn path() -> PathBuf {
    state_directory().join(FILE_NAME)
}

pub(in crate::ui) fn preview_width() -> Option<i32> {
    load_once().preview_width
}

pub(in crate::ui) fn set_preview_width(width: i32) {
    if !valid_width(width) {
        return;
    }
    let changed = update(|state| state.preview_width.replace(width) != Some(width));
    if changed {
        save_key("preview_width");
    }
}

/// 内嵌终端面板的最小高度。
pub(in crate::ui) const TERMINAL_MIN_HEIGHT: i32 = 120;
/// 内嵌终端面板第一次打开时的高度。
pub(in crate::ui) const TERMINAL_DEFAULT_HEIGHT: i32 = 240;

/// 内嵌终端面板的高度；比最小值还小的存档值按最小值处理。
pub(in crate::ui) fn terminal_height() -> i32 {
    load_once()
        .terminal_height
        .unwrap_or(TERMINAL_DEFAULT_HEIGHT)
        .max(TERMINAL_MIN_HEIGHT)
}

pub(in crate::ui) fn set_terminal_height(height: i32) {
    let height = height.max(TERMINAL_MIN_HEIGHT);
    if update(|state| state.terminal_height.replace(height) != Some(height)) {
        save_key("terminal_height");
    }
}

pub(in crate::ui) fn browser_list_columns() -> Option<ListColumns> {
    load_once().browser_list_columns
}

pub(in crate::ui) fn set_browser_list_columns(columns: Option<ListColumns>) {
    let columns = columns.filter(ListColumns::is_valid);
    let changed =
        update(|state| std::mem::replace(&mut state.browser_list_columns, columns) != columns);
    if changed {
        save_key("browser_list_columns");
    }
}

/// Loads the state now, so a save that drops migrated values cannot precede it.
pub(in crate::ui) fn prime() {
    let _ = load_once();
}

/// 预览面板底部的相关文献区块是否显示；文件里没有这一项时默认显示。
pub(in crate::ui) fn preview_related_documents() -> bool {
    load_once().preview_related_documents.unwrap_or(true)
}

pub(in crate::ui) fn set_preview_related_documents(shown: bool) {
    let changed = update(|state| state.preview_related_documents.replace(shown) != Some(shown));
    if changed {
        save_key("preview_related_documents");
    }
}

/// The sidebar groups whose collapse state the window remembers.
#[derive(Clone, Copy, Debug)]
pub(in crate::ui) enum SidebarSection {
    Pinned,
    Devices,
    Places,
    Knowcraft,
}

impl SidebarSection {
    fn stored(self, state: &StoredState) -> &Option<bool> {
        match self {
            Self::Pinned => &state.sidebar_pinned_collapsed,
            Self::Devices => &state.sidebar_devices_collapsed,
            Self::Places => &state.sidebar_places_collapsed,
            Self::Knowcraft => &state.sidebar_knowcraft_collapsed,
        }
    }

    fn stored_mut(self, state: &mut StoredState) -> &mut Option<bool> {
        match self {
            Self::Pinned => &mut state.sidebar_pinned_collapsed,
            Self::Devices => &mut state.sidebar_devices_collapsed,
            Self::Places => &mut state.sidebar_places_collapsed,
            Self::Knowcraft => &mut state.sidebar_knowcraft_collapsed,
        }
    }

    fn key(self) -> &'static str {
        match self {
            Self::Pinned => "sidebar_pinned_collapsed",
            Self::Devices => "sidebar_devices_collapsed",
            Self::Places => "sidebar_places_collapsed",
            Self::Knowcraft => "sidebar_knowcraft_collapsed",
        }
    }
}

pub(in crate::ui) fn chooser_column_width() -> Option<i32> {
    load_once().chooser_column_width
}

pub(in crate::ui) fn set_chooser_column_width(width: Option<i32>) {
    let width = positive_width(width);
    if update(|state| std::mem::replace(&mut state.chooser_column_width, width) != width) {
        save_key("chooser_column_width");
    }
}

pub(in crate::ui) fn browser_column_width() -> Option<i32> {
    load_once().browser_column_width
}

pub(in crate::ui) fn set_browser_column_width(width: Option<i32>) {
    let width = positive_width(width);
    if update(|state| std::mem::replace(&mut state.browser_column_width, width) != width) {
        save_key("browser_column_width");
    }
}

pub(in crate::ui) fn chooser_list_columns() -> Option<ListColumns> {
    load_once().chooser_list_columns
}

pub(in crate::ui) fn set_chooser_list_columns(columns: Option<ListColumns>) {
    let columns = columns.filter(ListColumns::is_valid);
    if update(|state| std::mem::replace(&mut state.chooser_list_columns, columns) != columns) {
        save_key("chooser_list_columns");
    }
}

pub(in crate::ui) fn list_column_order() -> Vec<ListColumnId> {
    match load_once().list_column_order {
        Some(order) => sanitize_list_column_order(&order),
        None => default_list_column_order(),
    }
}

pub(in crate::ui) fn set_list_column_order(order: Vec<ListColumnId>) {
    let order = sanitize_list_column_order(&order);
    let stored = (order != default_list_column_order()).then_some(order);
    if update(|state| std::mem::replace(&mut state.list_column_order, stored.clone()) != stored) {
        save_key("list_column_order");
    }
}

pub(in crate::ui) fn list_hidden_columns() -> Vec<ListColumnId> {
    sanitize_list_hidden_columns(&load_once().list_hidden_columns.unwrap_or_default())
}

pub(in crate::ui) fn set_list_hidden_columns(hidden: Vec<ListColumnId>) {
    let hidden = sanitize_list_hidden_columns(&hidden);
    let stored = (!hidden.is_empty()).then_some(hidden);
    if update(|state| std::mem::replace(&mut state.list_hidden_columns, stored.clone()) != stored) {
        save_key("list_hidden_columns");
    }
}

pub(in crate::ui) fn sidebar_expanded() -> bool {
    load_once().sidebar_expanded.unwrap_or(true)
}

pub(in crate::ui) fn set_sidebar_expanded(expanded: bool) {
    let stored = (!expanded).then_some(false);
    if update(|state| std::mem::replace(&mut state.sidebar_expanded, stored) != stored) {
        save_key("sidebar_expanded");
    }
}

pub(in crate::ui) fn sidebar_compact() -> bool {
    load_once().sidebar_compact.unwrap_or(false)
}

pub(in crate::ui) fn set_sidebar_compact(compact: bool) {
    let stored = compact.then_some(true);
    if update(|state| std::mem::replace(&mut state.sidebar_compact, stored) != stored) {
        save_key("sidebar_compact");
    }
}

pub(in crate::ui) fn show_hidden() -> bool {
    load_once().show_hidden.unwrap_or(false)
}

pub(in crate::ui) fn set_show_hidden(shown: bool) {
    let changed = update(|state| {
        let slot = &mut state.show_hidden;
        std::mem::replace(slot, shown.then_some(true)) != shown.then_some(true)
    });
    if changed {
        save_key("show_hidden");
    }
}

pub(in crate::ui) fn preview_muted() -> bool {
    load_once().preview_muted.unwrap_or(false)
}

pub(in crate::ui) fn set_preview_muted(muted: bool) {
    let stored = muted.then_some(true);
    if update(|state| std::mem::replace(&mut state.preview_muted, stored) != stored) {
        save_key("preview_muted");
    }
}

pub(in crate::ui) fn preview_volume() -> f64 {
    normalized_volume(
        load_once()
            .preview_volume
            .unwrap_or_else(default_full_volume),
    )
}

pub(in crate::ui) fn set_preview_volume(volume: f64) {
    let volume = normalized_volume(volume);
    let stored = (volume != default_full_volume()).then_some(volume);
    if update(|state| std::mem::replace(&mut state.preview_volume, stored) != stored) {
        save_key("preview_volume");
    }
}

pub(in crate::ui) fn preview_text_wrap() -> bool {
    load_once().preview_text_wrap.unwrap_or(false)
}

pub(in crate::ui) fn set_preview_text_wrap(wrapped: bool) {
    let stored = wrapped.then_some(true);
    if update(|state| std::mem::replace(&mut state.preview_text_wrap, stored) != stored) {
        save_key("preview_text_wrap");
    }
}

pub(in crate::ui) fn send_to_recent_destinations(device_id: &str) -> Vec<PathBuf> {
    load_once()
        .send_to_recent_destinations
        .get(device_id)
        .cloned()
        .unwrap_or_default()
}

/// 记下这台设备最近投递过的目录：同一台设备里去重，只留最近几次。
pub(in crate::ui) fn remember_send_to_destination(
    device_id: &str,
    relative_path: &Path,
    remove_relative_path: Option<&Path>,
) {
    if !super::is_valid_send_to_relative_path(relative_path) {
        return;
    }
    let changed = update(|state| {
        let recent = state
            .send_to_recent_destinations
            .entry(device_id.to_owned())
            .or_default();
        let mut updated: Vec<PathBuf> = recent
            .iter()
            .filter(|path| *path != relative_path && Some(path.as_path()) != remove_relative_path)
            .cloned()
            .collect();
        updated.insert(0, relative_path.to_path_buf());
        updated.truncate(super::SEND_TO_RECENT_DESTINATIONS_LIMIT);
        std::mem::replace(recent, updated.clone()) != updated
    });
    if changed {
        save_key("send_to_recent_destinations");
    }
}

/// 密度存成「模式 + 自定义像素」两个键；默认密度两个键都不写。
fn density_values<D: DensityScale>(
    density: D,
    default_mode: fn() -> String,
) -> (Option<String>, Option<u8>) {
    let mut mode = String::new();
    let mut custom_px = 0;
    store_density(density, &mut mode, &mut custom_px);
    let custom = mode == "custom";
    (
        (mode != default_mode()).then_some(mode),
        custom.then_some(custom_px),
    )
}

fn set_density<D: DensityScale>(
    density: D,
    default_mode: fn() -> String,
    slot: fn(&mut StoredState) -> (&mut Option<String>, &mut Option<u8>),
    keys: [&'static str; 2],
) -> bool {
    let (mode, custom_px) = density_values(density, default_mode);
    let changed = update(|state| {
        let (mode_slot, px_slot) = slot(state);
        let old_mode = std::mem::replace(mode_slot, mode.clone());
        let old_px = std::mem::replace(px_slot, custom_px);
        old_mode != mode || old_px != custom_px
    });
    if changed {
        save_keys(&keys);
    }
    changed
}

pub(in crate::ui) fn browser_density() -> BrowserDensity {
    let default = default_browser_density();
    let state = load_once();
    stored_density(
        state.browser_density.as_deref().unwrap_or(&default),
        state.browser_density_custom_px.unwrap_or(0),
    )
}

pub(in crate::ui) fn set_browser_density(density: BrowserDensity) -> bool {
    set_density(
        density,
        default_browser_density,
        |state| {
            (
                &mut state.browser_density,
                &mut state.browser_density_custom_px,
            )
        },
        ["browser_density", "browser_density_custom_px"],
    )
}

pub(in crate::ui) fn frame_density() -> FrameDensity {
    let default = default_frame_density();
    let state = load_once();
    stored_density(
        state.frame_density.as_deref().unwrap_or(&default),
        state.frame_density_custom_px.unwrap_or(0),
    )
}

pub(in crate::ui) fn set_frame_density(density: FrameDensity) -> bool {
    set_density(
        density,
        default_frame_density,
        |state| {
            (
                &mut state.frame_density,
                &mut state.frame_density_custom_px,
            )
        },
        ["frame_density", "frame_density_custom_px"],
    )
}

pub(in crate::ui) fn group_by_type() -> bool {
    load_once().group_by_type.unwrap_or(false)
}

pub(in crate::ui) fn set_group_by_type(enabled: bool) -> bool {
    let stored = enabled.then_some(true);
    let changed = update(|state| std::mem::replace(&mut state.group_by_type, stored) != stored);
    if changed {
        save_key("group_by_type");
    }
    changed
}

pub(in crate::ui) fn icons_thumbnail_size() -> i32 {
    load_once()
        .icons_thumbnail_size
        .map(normalized_icons_size)
        .unwrap_or_else(default_icons_thumbnail_size)
}

pub(in crate::ui) fn set_icons_thumbnail_size(size: i32) -> bool {
    let size = normalized_icons_size(size);
    let stored = (size != default_icons_thumbnail_size()).then_some(size);
    let changed =
        update(|state| std::mem::replace(&mut state.icons_thumbnail_size, stored) != stored);
    if changed {
        save_key("icons_thumbnail_size");
    }
    changed
}

fn normalized_icons_size(size: i32) -> i32 {
    size.clamp(MIN_ICONS_THUMBNAIL_SIZE, MAX_ICONS_THUMBNAIL_SIZE)
}

/// 文件夹外观按绝对路径存两张表；这里只取值，改动走 [`update_item_customizations`]。
pub(in crate::ui) fn item_customizations() -> (HashMap<String, String>, HashMap<String, String>) {
    let state = load_once();
    (state.folder_colors, state.custom_icons)
}

/// 就地改这两张表，不落盘；调用方决定何时 [`save_item_customizations`]。
pub(in crate::ui) fn update_item_customizations(
    change: impl FnOnce(&mut HashMap<String, String>, &mut HashMap<String, String>) -> bool,
) -> bool {
    update(|state| change(&mut state.folder_colors, &mut state.custom_icons))
}

/// 两张表一起写完，一次读改写，不留中间状态。
pub(in crate::ui) fn save_item_customizations() {
    save_keys(&["folder_colors", "custom_icons"]);
}

pub(in crate::ui) fn device_labels() -> HashMap<String, String> {
    load_once().device_labels
}

/// 设备名按设备 id 一张表，改了就落盘。
pub(in crate::ui) fn update_device_labels(
    change: impl FnOnce(&mut HashMap<String, String>) -> bool,
) -> bool {
    let changed = update(|state| change(&mut state.device_labels));
    if changed {
        save_key("device_labels");
    }
    changed
}

pub(in crate::ui) fn sidebar_section_collapsed(section: SidebarSection) -> bool {
    section.stored(&load_once()).unwrap_or(false)
}

pub(in crate::ui) fn set_sidebar_section_collapsed(section: SidebarSection, collapsed: bool) {
    let stored = collapsed.then_some(true);
    let changed = update(|state| {
        let slot = section.stored_mut(state);
        std::mem::replace(slot, stored) != stored
    });
    if changed {
        save_key(section.key());
    }
}

fn load_once() -> StoredState {
    STORED.with(|slot| {
        if slot.borrow().is_none() {
            let state = read_state();
            *slot.borrow_mut() = Some(state);
        }
        slot.borrow().as_ref().expect("state loaded").clone()
    })
}

fn update(change: impl FnOnce(&mut StoredState) -> bool) -> bool {
    load_once();
    STORED.with(|slot| change(slot.borrow_mut().as_mut().expect("state loaded")))
}

fn read_state() -> StoredState {
    let path = path();
    writer::note(&path, file_stamp(&path));
    let mut state = match fs::read_to_string(&path) {
        Ok(contents) => toml::from_str(&contents).unwrap_or_else(|error| {
            tracing::warn!(%error, path = %path.display(), "window state is damaged; starting fresh");
            StoredState::default()
        }),
        Err(error) if error.kind() == io::ErrorKind::NotFound => StoredState::default(),
        Err(error) => {
            tracing::warn!(%error, path = %path.display(), "unable to read window state");
            StoredState::default()
        }
    };
    // Keys that used to live in `settings.toml` are read from there once; the
    // next save writes them here and retires them from the settings file.
    let earlier = legacy_settings();
    state.preview_width = state
        .preview_width
        .filter(|width| valid_width(*width))
        .or_else(legacy_preview_width);
    state.browser_list_columns = state
        .browser_list_columns
        .filter(ListColumns::is_valid)
        .or_else(|| legacy(&earlier, "browser_list_columns"));
    state.chooser_column_width = positive_width(state.chooser_column_width)
        .or_else(|| positive_width(legacy(&earlier, "chooser_column_width")));
    state.browser_column_width = positive_width(state.browser_column_width)
        .or_else(|| positive_width(legacy(&earlier, "browser_column_width")));
    state.chooser_list_columns = state
        .chooser_list_columns
        .filter(ListColumns::is_valid)
        .or_else(|| legacy(&earlier, "chooser_list_columns"));
    state.list_column_order = state
        .list_column_order
        .or_else(|| legacy(&earlier, "list_column_order"));
    state.list_hidden_columns = state
        .list_hidden_columns
        .or_else(|| legacy(&earlier, "list_hidden_columns"));
    state.preview_volume = state
        .preview_volume
        .map(normalized_volume)
        .or_else(|| legacy(&earlier, "preview_volume"));
    for (stored, key) in [
        (&mut state.sidebar_expanded, "sidebar_expanded"),
        (&mut state.sidebar_compact, "sidebar_compact"),
        (
            &mut state.sidebar_pinned_collapsed,
            "sidebar_pinned_collapsed",
        ),
        (
            &mut state.sidebar_devices_collapsed,
            "sidebar_devices_collapsed",
        ),
        (
            &mut state.sidebar_places_collapsed,
            "sidebar_places_collapsed",
        ),
        (
            &mut state.sidebar_knowcraft_collapsed,
            "sidebar_knowcraft_collapsed",
        ),
        (&mut state.show_hidden, "show_hidden"),
        (&mut state.preview_muted, "preview_muted"),
        (&mut state.preview_text_wrap, "preview_text_wrap"),
    ] {
        *stored = stored.or_else(|| legacy(&earlier, key));
    }
    state
}

/// Reads one value from the `[gui]` table a key lived in before moving here.
fn legacy<T: serde::de::DeserializeOwned>(table: &toml::Table, key: &str) -> Option<T> {
    table.get(key)?.clone().try_into().ok()
}

/// The settings file's `[gui]` table, or an empty table when it is unreadable.
fn legacy_settings() -> toml::Table {
    let Ok(contents) = fs::read_to_string(super::settings_path()) else {
        return toml::Table::new();
    };
    let Ok(document) = toml::from_str::<toml::Table>(&contents) else {
        return toml::Table::new();
    };
    match document.get(super::GUI_SECTION) {
        Some(toml::Value::Table(gui)) => gui.clone(),
        _ => document,
    }
}

fn positive_width(width: Option<i32>) -> Option<i32> {
    width.filter(|width| *width > 0)
}

fn legacy_preview_width() -> Option<i32> {
    let path = state_directory().join(LEGACY_PREVIEW_FILE);
    let contents = fs::read_to_string(path).ok()?;
    let stored: LegacyPreview = toml::from_str(&contents).ok()?;
    (stored.version == LEGACY_PREVIEW_VERSION && valid_width(stored.preview_width))
        .then_some(stored.preview_width)
}

/// Only sanity checks live here; the layout clamps the width to the window.
fn valid_width(width: i32) -> bool {
    (1..=WIDTH_SENTINEL).contains(&width)
}

/// Writes one key, keeping the keys another process saved in the meantime.
fn save_key(key: &'static str) {
    save_keys(&[key]);
}

/// 一次读改写写完这几个键：两张表一起变时不留下只写一半的状态。
fn save_keys(keys: &[&'static str]) {
    let Ok(table) = toml::Table::try_from(load_once()) else {
        tracing::warn!(?keys, "unable to encode window state");
        return;
    };
    let values = keys
        .iter()
        .map(|key| (*key, table.get(*key).cloned()))
        .collect::<Vec<_>>();
    let path = path();
    drop(writer::run(move || write_keys(&path, &values)));
}

fn write_keys(path: &Path, values: &[(&str, Option<toml::Value>)]) {
    match rewrite(path, values) {
        Ok(()) => {
            writer::note(path, file_stamp(path));
            remove_legacy_preview();
        }
        Err(error) => {
            tracing::warn!(%error, path = %path.display(), "unable to save window state");
        }
    }
}

fn rewrite(path: &Path, values: &[(&str, Option<toml::Value>)]) -> io::Result<()> {
    let mut table = match fs::read_to_string(path) {
        Ok(contents) => toml::from_str(&contents).unwrap_or_else(|error| {
            tracing::warn!(%error, path = %path.display(), "replacing damaged window state");
            toml::Table::new()
        }),
        Err(error) if error.kind() == io::ErrorKind::NotFound => toml::Table::new(),
        Err(error) => return Err(error),
    };
    for (key, value) in values {
        match value {
            Some(value) => {
                table.insert((*key).to_owned(), value.clone());
            }
            None => {
                table.remove(*key);
            }
        }
    }
    let contents = toml::to_string_pretty(&table).map_err(io::Error::other)?;
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    atomic_write(path, contents.as_bytes())
}

fn remove_legacy_preview() {
    let path = state_directory().join(LEGACY_PREVIEW_FILE);
    if !path.is_file() {
        return;
    }
    if let Err(error) = fs::remove_file(&path) {
        tracing::warn!(%error, path = %path.display(), "unable to remove the old preview width file");
    }
}

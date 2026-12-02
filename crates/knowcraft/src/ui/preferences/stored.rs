// SPDX-License-Identifier: MIT

//! How settings are stored: string forms of modes, densities and sorts, and the ranges values are kept within.

use super::*;

pub(super) fn stored_density<D: DensityScale>(mode: &str, custom_px: u8) -> D {
    match mode {
        "airy" => D::from_px(D::AIRY_PX),
        "custom" => D::from_px(custom_px),
        _ => D::from_px(D::COMPACT_PX),
    }
}

pub(super) fn store_density<D: DensityScale>(density: D, mode: &mut String, custom_px: &mut u8) {
    let px = density.px();
    *mode = if px == D::COMPACT_PX {
        "compact"
    } else if px == D::AIRY_PX {
        "airy"
    } else {
        *custom_px = px;
        "custom"
    }
    .to_owned();
}

pub(super) fn normalized_volume(volume: f64) -> f64 {
    if volume.is_finite() {
        volume.clamp(0.0, 1.0)
    } else {
        1.0
    }
}

pub(in crate::ui) const SEARCH_TIME_LIMIT_CHOICES: [(&str, u32); 6] = [
    ("10 s", 10),
    ("30 s", 30),
    ("1 min", 60),
    ("5 min", 300),
    ("15 min", 900),
    ("No limit", 0),
];

pub(in crate::ui) const SEARCH_ENTRY_LIMIT_CHOICES: [(&str, u32); 5] = [
    ("200,000", 200_000),
    ("500,000", 500_000),
    ("1,000,000", 1_000_000),
    ("5,000,000", 5_000_000),
    ("No limit", 0),
];

/// Text preferences treat a blank value as unset: a blank font family keeps the
/// bundled default, and a blank editor command falls back to the environment.
pub(super) fn normalized_optional_text(text: Option<String>) -> Option<String> {
    text
        .map(|text| text.trim().to_owned())
        .filter(|text| !text.is_empty())
}

/// Unlisted limits round up to the next choice; 0 and anything past the largest
/// choice mean no limit.
pub(super) fn normalized_search_limit(value: u32, choices: &[(&str, u32)]) -> u32 {
    if value == 0 {
        return 0;
    }
    choices
        .iter()
        .map(|(_, limit)| *limit)
        .filter(|limit| *limit != 0)
        .find(|limit| *limit >= value)
        .unwrap_or(0)
}

pub(super) fn sort_preferences(preferences: &Preferences) -> ViewPreferences {
    let sorting = SortKey::from_stored(&preferences.sort_key)
        .zip(SortDirection::from_stored(&preferences.sort_direction))
        .unwrap_or((SortKey::Name, SortDirection::Ascending));
    ViewPreferences {
        show_hidden: ui_state::show_hidden(),
        folders_first: preferences.folders_first,
        sort_key: sorting.0,
        sort_direction: sorting.1,
    }
}

pub(super) fn store_sort(
    preferences: &mut Preferences,
    (sort_key, sort_direction): (SortKey, SortDirection),
) -> bool {
    let Some(stored_key) = sort_key.stored_name() else {
        return false;
    };
    preferences.sort_key = stored_key.to_owned();
    preferences.sort_direction = sort_direction.stored_name().to_owned();
    true
}

pub(super) fn configured_video_preview_backend(preferences: &Preferences) -> MediaPreviewBackend {
    match preferences.video_preview_backend.as_str() {
        "vaapi" => MediaPreviewBackend::VaApi,
        "vulkan" => MediaPreviewBackend::Vulkan,
        _ => MediaPreviewBackend::Automatic,
    }
}

pub(super) fn configured_hardware_acceleration(
    preferences: &Preferences,
    polaris_available: bool,
) -> bool {
    preferences
        .hardware_accelerated_video_previews
        .unwrap_or(!polaris_available)
}

impl Preferences {
    /// Brings loaded values back within the ranges and column sets the interface accepts.
    pub(super) fn normalize_loaded(&mut self) {
        self.search_time_limit =
            normalized_search_limit(self.search_time_limit, &SEARCH_TIME_LIMIT_CHOICES);
        self.search_entry_limit =
            normalized_search_limit(self.search_entry_limit, &SEARCH_ENTRY_LIMIT_CHOICES);
        self.thumbnail_workers = self
            .thumbnail_workers
            .clamp(1, crate::sandbox::browser::MAX_WORKERS);
        self.icons_thumbnail_size = self
            .icons_thumbnail_size
            .clamp(MIN_ICONS_THUMBNAIL_SIZE, MAX_ICONS_THUMBNAIL_SIZE);
        self.interface_font = normalized_optional_text(self.interface_font.take());
        self.external_editor = normalized_optional_text(self.external_editor.take());
    }
}

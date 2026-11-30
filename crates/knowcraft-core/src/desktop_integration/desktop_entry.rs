// SPDX-License-Identifier: MIT

//! desktop 入口与图标的安装、恢复。

use std::path::PathBuf;

use super::{
    context::SetupContext,
    error::Error,
    files::{install_file, restore_file},
    resources,
    state::State,
    DESKTOP_ID,
};

const ENTRY_BACKUP: &str = "desktop-entry";
const ICON_BACKUP: &str = "desktop-icon";

pub(crate) fn entry_target(context: &SetupContext) -> PathBuf {
    context.data_home.join("applications").join(DESKTOP_ID)
}

pub(crate) fn icon_target(context: &SetupContext) -> PathBuf {
    context
        .data_home
        .join("icons/hicolor/scalable/apps")
        .join(DESKTOP_ID.replace(".desktop", ".svg"))
}

/// desktop 入口是否存在于任意 applications 目录，包括系统打包安装。
pub(crate) fn entry_present(context: &SetupContext) -> bool {
    context
        .applications_directories()
        .iter()
        .any(|directory| directory.join(DESKTOP_ID).is_file())
}

/// 我们管理的用户级 desktop 入口是否存在。
pub(crate) fn entry_installed(context: &SetupContext) -> bool {
    entry_target(context).is_file()
}

pub(crate) fn icon_installed(context: &SetupContext) -> bool {
    icon_target(context).is_file()
}

pub(crate) fn install(context: &SetupContext, state: &mut State) -> Result<(), Error> {
    let desktop = state.desktop.get_or_insert_with(Default::default);
    let entry = install_file(
        context,
        &entry_target(context),
        resources::DESKTOP_ENTRY,
        ENTRY_BACKUP,
        desktop.entry.take(),
    )?;
    let icon = install_file(
        context,
        &icon_target(context),
        resources::DESKTOP_ICON,
        ICON_BACKUP,
        desktop.icon.take(),
    )?;
    desktop.entry = Some(entry);
    desktop.icon = Some(icon);
    Ok(())
}

/// 返回是否有用户修改导致文件被保留。
pub(crate) fn uninstall(context: &SetupContext, state: &mut State) -> Result<bool, Error> {
    let Some(desktop) = state.desktop.as_mut() else {
        return Ok(false);
    };
    let mut preserved = false;
    if let Some(record) = desktop.entry.take() {
        preserved |= restore_file(context, &record, ENTRY_BACKUP)?;
    }
    if let Some(record) = desktop.icon.take() {
        preserved |= restore_file(context, &record, ICON_BACKUP)?;
    }
    if desktop.entry.is_none() && desktop.icon.is_none() {
        state.desktop = None;
    }
    Ok(preserved)
}

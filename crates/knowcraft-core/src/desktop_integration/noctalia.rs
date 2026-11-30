// SPDX-License-Identifier: MIT

//! noctalia 用户模板的安装与卸载。
//!
//! 只占用用户 noctalia 配置目录里的两个位置：`knowcraft.toml`（注册条目）与模板本体
//! `templates/knowcraft/`；`templates.toml` 等既有文件不动。`knowcraft.toml` 里登记
//! `[theme.templates.user.knowcraft]`，noctalia 依该条目把当前调色板渲染成 knowcraft 的
//! 自定义主题。登记与摘除按行处理，文件里的其它内容原样保留。

use std::{fmt::Write as _, fs, path::PathBuf};

use super::{
    context::{atomic_write, remove_empty_directory, remove_if_exists, SetupContext},
    error::Error,
    error::ErrorCode,
    files, resources,
    state::{read_bytes, State},
};

const TEMPLATE_DIRECTORY: &str = "templates/knowcraft";
const TEMPLATE_FILE: &str = "noctalia.toml";
const REGISTRY_FILE: &str = "knowcraft.toml";
const TEMPLATE_BACKUP: &str = "noctalia-template";
const HEADER: &str = "[theme.templates.user.knowcraft]";
const OUTPUT_PATH: &str = "$XDG_CONFIG_HOME/knowcraft/themes/noctalia.toml";
const PRE_HOOK: &str = r#"mkdir -p "${XDG_CONFIG_HOME:-$HOME/.config}/knowcraft/themes""#;

/// noctalia 模板的安装状态。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct NoctaliaStatus {
    /// 模板本体是否在位。
    pub template: bool,
    /// 注册文件里是否有我们的条目。
    pub registered: bool,
}

fn config_directory(context: &SetupContext) -> PathBuf {
    context.config_home.join("noctalia")
}

pub(crate) fn template_target(context: &SetupContext) -> PathBuf {
    config_directory(context)
        .join(TEMPLATE_DIRECTORY)
        .join(TEMPLATE_FILE)
}

fn registry_target(context: &SetupContext) -> PathBuf {
    config_directory(context).join(REGISTRY_FILE)
}

/// 注册条目的实际读写路径。这个文件可能被 dot-files 收成软链，直接 `atomic_write`
/// 的 rename 会把软链换成普通文件，所以先解析到真实文件；文件不存在时按原路径创建。
fn registry_path(context: &SetupContext) -> PathBuf {
    let path = registry_target(context);
    fs::canonicalize(&path).unwrap_or(path)
}

/// 注册块，字段与 noctalia 的用户模板一致；不写 `index`，单文件没有渲染顺序依赖。
fn registration() -> String {
    let mut block = String::new();
    let _ = writeln!(block, "{HEADER}");
    let _ = writeln!(block, "enabled = true");
    let _ = writeln!(
        block,
        "input_path = \"{TEMPLATE_DIRECTORY}/{TEMPLATE_FILE}\""
    );
    let _ = writeln!(block, "output_path = \"{OUTPUT_PATH}\"");
    // 用 TOML 字面串，避免 pre_hook 里的双引号需要再转义一层。
    let _ = writeln!(block, "pre_hook = '{PRE_HOOK}'");
    block
}

pub(crate) fn status(context: &SetupContext) -> NoctaliaStatus {
    NoctaliaStatus {
        template: template_target(context).is_file(),
        registered: read_registry(&registry_path(context))
            .is_ok_and(|contents| block_bounds(&contents).is_some()),
    }
}

pub(crate) fn install(context: &SetupContext, state: &mut State) -> Result<(), Error> {
    let noctalia = state.noctalia.get_or_insert_with(Default::default);
    noctalia.template = Some(files::install_file(
        context,
        &template_target(context),
        resources::NOCTALIA_TEMPLATE.as_bytes(),
        TEMPLATE_BACKUP,
        noctalia.template.take(),
    )?);

    let registry = registry_path(context);
    let contents = read_registry(&registry)?;
    let updated = update_registry(&contents, true);
    if updated != contents {
        atomic_write(&registry, updated.as_bytes())
            .map_err(|error| Error::io("write", &registry, &error))?;
    }
    Ok(())
}

/// 返回模板本体是否因内容被改过而保留。
pub(crate) fn uninstall(context: &SetupContext, state: &mut State) -> Result<bool, Error> {
    let Some(noctalia) = state.noctalia.as_mut() else {
        return Ok(false);
    };
    // 软链背后的文件由 dot-files 之类外部管理，只改内容，不删文件。
    let linked = registry_target(context).is_symlink();
    let registry = registry_path(context);
    let contents = read_registry(&registry)?;
    let updated = update_registry(&contents, false);
    if updated != contents {
        // 只剩我们那一块（或本来就空）时把自建的文件删掉，否则写回用户自己的内容。
        if updated.trim().is_empty() && !linked {
            remove_if_exists(&registry)?;
        } else {
            atomic_write(&registry, updated.as_bytes())
                .map_err(|error| Error::io("write", &registry, &error))?;
        }
    }

    let preserved = match noctalia.template.take() {
        Some(record) => files::restore_file(context, &record, TEMPLATE_BACKUP)?,
        None => false,
    };
    if noctalia.template.is_none() {
        state.noctalia = None;
        remove_empty_directory(&config_directory(context).join(TEMPLATE_DIRECTORY))?;
    }
    Ok(preserved)
}

/// 登记或摘除注册块，其余内容（含注释与其它条目）按行原样保留。
pub(crate) fn update_registry(contents: &str, register: bool) -> String {
    match block_bounds(contents) {
        Some((start, end)) => {
            let before = &contents[..start];
            let after = &contents[end..];
            match register {
                true => format!("{before}{}{after}", registration()),
                false => format!("{before}{after}"),
            }
        }
        None if !register => contents.to_owned(),
        None => {
            // 只补一个换行让注册块自成一行；不加分隔空行，卸载时才能原样还原。
            let mut text = contents.to_owned();
            if !text.is_empty() && !text.ends_with('\n') {
                text.push('\n');
            }
            text + &registration()
        }
    }
}

/// 注册块在 `contents` 里的字节范围：标题行起到下一个表头（或文件末尾）前。
fn block_bounds(contents: &str) -> Option<(usize, usize)> {
    let mut start = None;
    let mut offset = 0;
    for line in contents.split_inclusive('\n') {
        let trimmed = line.trim();
        match start {
            None if trimmed == HEADER => start = Some(offset),
            Some(begin) if trimmed.starts_with('[') => return Some((begin, offset)),
            _ => {}
        }
        offset += line.len();
    }
    start.map(|begin| (begin, contents.len()))
}

fn read_registry(path: &std::path::Path) -> Result<String, Error> {
    let Some(bytes) = read_bytes(path)? else {
        return Ok(String::new());
    };
    String::from_utf8(bytes).map_err(|error| {
        Error::new(
            ErrorCode::InvalidState,
            format!("{} is not valid UTF-8: {error}", path.display()),
        )
    })
}

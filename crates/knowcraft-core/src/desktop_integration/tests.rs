// SPDX-License-Identifier: MIT

use std::{
    fs,
    os::unix::fs::{symlink, PermissionsExt as _},
    path::Path,
};

use super::{
    context::SetupContext, desktop_entry, error::ErrorCode, file_manager, noctalia, portal,
    resources, state, Component, DESKTOP_ID,
};

fn context(root: &Path) -> SetupContext {
    let data_home = root.join("data");
    let config_home = root.join("config");
    SetupContext {
        data_home: data_home.clone(),
        config_home,
        search_roots: Vec::new(),
        config_names: vec!["portals.conf".to_owned()],
        data_dirs: vec![data_home],
    }
}

#[test]
fn desktop_install_restores_a_previous_symlink_without_following_it() {
    let root = tempfile::tempdir().expect("root");
    let context = context(root.path());
    let applications = context.data_home.join("applications");
    fs::create_dir_all(&applications).expect("applications");
    let target = root.path().join("linked.desktop");
    fs::write(&target, b"linked\n").expect("linked");
    let entry = applications.join(DESKTOP_ID);
    symlink(&target, &entry).expect("symlink");

    let mut state = state::State::default();
    desktop_entry::install(&context, &mut state).expect("install");
    assert_eq!(fs::read(&target).expect("target"), b"linked\n");
    assert!(!fs::symlink_metadata(&entry)
        .expect("entry")
        .file_type()
        .is_symlink());

    assert!(!desktop_entry::uninstall(&context, &mut state).expect("uninstall"));
    let metadata = fs::symlink_metadata(&entry).expect("restored entry");
    assert!(metadata.file_type().is_symlink());
    assert_eq!(fs::read_link(&entry).expect("link"), target);
}

#[test]
fn desktop_uninstall_keeps_a_file_changed_after_installation() {
    let root = tempfile::tempdir().expect("root");
    let context = context(root.path());
    let mut state = state::State::default();
    desktop_entry::install(&context, &mut state).expect("install");
    let entry = desktop_entry::entry_target(&context);
    fs::write(&entry, b"changed\n").expect("change");

    assert!(desktop_entry::uninstall(&context, &mut state).expect("uninstall"));
    assert_eq!(fs::read(&entry).expect("kept"), b"changed\n");
}

#[test]
fn file_manager_refuses_to_install_without_a_desktop_entry() {
    let root = tempfile::tempdir().expect("root");
    let context = context(root.path());
    let mut state = state::State::default();
    let error = file_manager::install(&context, Path::new("/bin/sh"), &mut state)
        .expect_err("missing desktop entry");
    assert_eq!(error.code(), ErrorCode::DesktopEntryMissing);
    assert!(!context
        .data_home
        .join("dbus-1/services")
        .join(super::FILE_MANAGER_SERVICE_NAME)
        .exists());
}

#[test]
fn config_update_enables_and_disables_without_losing_comments() {
    let original = "[preferred]\n# keep me\ndefault=gtk;gnome\n";
    let enabled = portal::update_config(original, true).expect("enable");
    assert!(enabled.contains("# keep me"));
    assert!(enabled.contains("org.freedesktop.impl.portal.FileChooser=knowcraft;gtk;gnome;"));
    let disabled = portal::update_config(&enabled, false).expect("disable");
    assert!(disabled.contains("# keep me"));
    assert!(!disabled.contains("knowcraft"));
}

#[test]
fn legacy_state_files_are_merged_and_removed() {
    let root = tempfile::tempdir().expect("root");
    let context = context(root.path());
    let portal_directory = context.data_home.join("knowcraft/portal-install");
    let file_manager_directory = context.data_home.join("knowcraft/file-manager-install");
    fs::create_dir_all(&portal_directory).expect("portal dir");
    fs::create_dir_all(&file_manager_directory).expect("file manager dir");
    fs::write(
        portal_directory.join("state.toml"),
        "target_name = \"portals.conf\"\ntarget_existed = false\noriginal = \"\"\ninstalled = \"installed\"\n",
    )
    .expect("portal state");
    fs::write(
        file_manager_directory.join("state.toml"),
        "previous_default = \"gtk.desktop\"\n",
    )
    .expect("file manager state");

    let state = state::load(&context, state::LoadMode::Migrate).expect("migrate");
    assert_eq!(
        state
            .portal
            .as_ref()
            .map(|portal| portal.target_name.as_str()),
        Some("portals.conf")
    );
    assert_eq!(
        state
            .file_manager
            .as_ref()
            .and_then(|manager| manager.previous_default.as_deref()),
        Some("gtk.desktop")
    );
    assert!(state::state_file(&context).is_file());
    assert!(!portal_directory.join("state.toml").exists());
    assert!(!file_manager_directory.join("state.toml").exists());
}

#[test]
fn component_round_trips_its_name() {
    for component in Component::ALL {
        assert_eq!(Component::parse(component.as_str()), Some(component));
    }
    assert_eq!(Component::parse("all"), None);
}

#[test]
fn noctalia_install_writes_the_template_and_registers_it() {
    let root = tempfile::tempdir().expect("root");
    let context = context(root.path());
    let mut state = state::State::default();

    noctalia::install(&context, &mut state).expect("install");
    let template = noctalia::template_target(&context);
    assert_eq!(
        fs::read_to_string(&template).expect("template"),
        resources::NOCTALIA_TEMPLATE
    );
    let registry = context.config_home.join("noctalia").join("knowcraft.toml");
    let contents = fs::read_to_string(&registry).expect("registry");
    assert!(contents.contains("[theme.templates.user.knowcraft]"));
    assert!(contents.contains("input_path = \"templates/knowcraft/noctalia.toml\""));
    assert!(contents.contains("output_path = \"$XDG_CONFIG_HOME/knowcraft/themes/noctalia.toml\""));
    // 双引号里再套双引号会让整个文件解析失败，noctalia 会连带丢掉所有用户模板。
    assert!(contents
        .contains("pre_hook = 'mkdir -p \"${XDG_CONFIG_HOME:-$HOME/.config}/knowcraft/themes\"'"));
    toml::from_str::<toml::Value>(&contents).expect("注册文件必须是合法 TOML");
    assert!(!contents.contains("index = "), "单文件模板没有渲染顺序依赖");
    assert_eq!(
        noctalia::status(&context),
        noctalia::NoctaliaStatus {
            template: true,
            registered: true
        }
    );

    // 重复安装不改写已有内容。
    let before = fs::read_to_string(&registry).expect("registry");
    noctalia::install(&context, &mut state).expect("reinstall");
    assert_eq!(fs::read_to_string(&registry).expect("registry"), before);

    assert!(!noctalia::uninstall(&context, &mut state).expect("uninstall"));
    assert!(!template.exists());
    assert!(!registry.exists(), "只剩我们那一块时删掉整个文件");
    assert_eq!(
        noctalia::status(&context),
        noctalia::NoctaliaStatus {
            template: false,
            registered: false
        }
    );
}

#[test]
fn noctalia_registration_keeps_user_entries_and_comments() {
    let root = tempfile::tempdir().expect("root");
    let context = context(root.path());
    let mut state = state::State::default();
    let registry = context.config_home.join("noctalia").join("knowcraft.toml");
    fs::create_dir_all(registry.parent().expect("parent")).expect("config dir");
    let original = "# keep me\n\n[theme.templates.user.fcitx5]\nenabled = true\ninput_path = \"templates/fcitx5/theme.conf\"\nindex = 3\n";
    fs::write(&registry, original).expect("registry");

    noctalia::install(&context, &mut state).expect("install");
    let contents = fs::read_to_string(&registry).expect("registry");
    assert!(contents.contains("# keep me"));
    assert!(contents.contains("[theme.templates.user.fcitx5]"));
    assert!(contents.contains("index = 3"));
    assert!(contents.contains("[theme.templates.user.knowcraft]"));

    assert!(!noctalia::uninstall(&context, &mut state).expect("uninstall"));
    assert_eq!(
        fs::read_to_string(&registry).expect("registry"),
        original,
        "用户自己的条目与注释原样保留"
    );
}

#[test]
fn noctalia_uninstall_keeps_a_template_changed_after_installation() {
    let root = tempfile::tempdir().expect("root");
    let context = context(root.path());
    let mut state = state::State::default();
    noctalia::install(&context, &mut state).expect("install");
    let template = noctalia::template_target(&context);
    fs::write(&template, b"name = \"Mine\"\n").expect("change");

    assert!(noctalia::uninstall(&context, &mut state).expect("uninstall"));
    assert_eq!(
        fs::read_to_string(&template).expect("template"),
        "name = \"Mine\"\n"
    );
    assert!(
        !context.config_home.join("noctalia/knowcraft.toml").exists(),
        "注册条目仍按我们的记录摘掉"
    );
}

#[test]
fn noctalia_registration_follows_a_symlinked_registry() {
    let root = tempfile::tempdir().expect("root");
    let context = context(root.path());
    let mut state = state::State::default();
    // dot-files 风格：注册文件是指向仓库的软链。
    let directory = context.config_home.join("noctalia");
    fs::create_dir_all(&directory).expect("config dir");
    let target = root.path().join("dotfiles-knowcraft.toml");
    let original = "# keep me\n\n[theme.templates.user.fcitx5]\nenabled = true\n";
    fs::write(&target, original).expect("target");
    let registry = directory.join("knowcraft.toml");
    symlink(&target, &registry).expect("symlink");

    noctalia::install(&context, &mut state).expect("install");
    assert!(
        fs::symlink_metadata(&registry)
            .expect("registry")
            .file_type()
            .is_symlink(),
        "安装不能把软链换成普通文件"
    );
    assert!(
        fs::read_to_string(&target)
            .expect("target")
            .contains("[theme.templates.user.knowcraft]"),
        "改动落在软链指向的真实文件里"
    );

    assert!(!noctalia::uninstall(&context, &mut state).expect("uninstall"));
    assert!(fs::symlink_metadata(&registry)
        .expect("registry")
        .file_type()
        .is_symlink());
    assert_eq!(fs::read_to_string(&target).expect("target"), original);
    assert!(!noctalia::status(&context).registered);
}

#[test]
fn noctalia_registration_replaces_a_stale_block_in_place() {
    let original = "[theme.templates.user.fcitx5]\nindex = 3\n\n[theme.templates.user.knowcraft]\nenabled = false\n\n[theme.templates.user.other]\nindex = 9\n";
    let registered = noctalia::update_registry(original, true);
    assert!(!registered.contains("enabled = false"));
    assert!(registered.contains("enabled = true"));
    assert!(
        registered
            .find("[theme.templates.user.knowcraft]")
            .expect("block")
            < registered
                .find("[theme.templates.user.other]")
                .expect("other"),
        "刷新后的块留在原位置"
    );
    assert_eq!(
        noctalia::update_registry(&registered, false),
        "[theme.templates.user.fcitx5]\nindex = 3\n\n[theme.templates.user.other]\nindex = 9\n",
        "摘掉注册块，前后条目按原样拼接"
    );
}

#[test]
fn secure_executable_keeps_a_symlinked_entry_point() {
    let root = tempfile::tempdir().expect("root");
    let target = root.path().join("knowcraft-v1");
    fs::write(&target, b"#!").expect("target");
    fs::set_permissions(&target, fs::Permissions::from_mode(0o755)).expect("mode");
    let link = root.path().join("knowcraft");
    symlink(&target, &link).expect("link");

    let resolved = super::context::secure_executable_for_user(
        &link,
        rustix::process::geteuid().as_raw(),
        &|_| true,
    )
    .expect("resolve");
    assert_eq!(resolved, link);
    assert!(fs::symlink_metadata(&resolved)
        .expect("metadata")
        .file_type()
        .is_symlink());
}

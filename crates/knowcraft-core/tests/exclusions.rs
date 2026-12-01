use std::path::{Path, PathBuf};

use knowcraft_core::exclusions::IndexExclusions;

struct Fixture {
    _root: tempfile::TempDir,
    data_dir: PathBuf,
    settings: PathBuf,
}

fn fixture(entries: &[&str]) -> Fixture {
    let root = tempfile::tempdir().unwrap();
    let data_dir = root.path().join("Knowledge");
    std::fs::create_dir_all(&data_dir).unwrap();
    let settings = root.path().join("settings.toml");
    let list = entries
        .iter()
        .map(|entry| format!("\"{entry}\""))
        .collect::<Vec<_>>()
        .join(", ");
    std::fs::write(&settings, format!("index_exclusions = [{list}]\n")).unwrap();
    Fixture {
        _root: root,
        data_dir,
        settings,
    }
}

#[test]
fn builtin_list_excludes_git_and_tool_caches() {
    let fixture = fixture(&[]);
    let exclusions = IndexExclusions::from_settings(&fixture.settings, &fixture.data_dir);
    for path in ["library/repo/.git/config", "library/repo/node_modules/a.js"] {
        assert!(
            exclusions.is_excluded(&fixture.data_dir.join(path), false),
            "{path}"
        );
    }
    assert!(exclusions.is_excluded(&fixture.data_dir.join("library/repo/target/a"), false));
}

#[test]
fn user_entries_exclude_even_without_bang_prefix() {
    let fixture = fixture(&["**/drafts/", "!**/scratch/"]);
    let exclusions = IndexExclusions::from_settings(&fixture.settings, &fixture.data_dir);
    assert!(exclusions.is_excluded(&fixture.data_dir.join("notes/drafts/a.md"), false));
    assert!(exclusions.is_excluded(&fixture.data_dir.join("notes/scratch/a.md"), false));
    assert!(!exclusions.is_excluded(&fixture.data_dir.join("notes/keep.md"), false));
}

#[test]
fn invalid_glob_is_skipped_and_others_still_apply() {
    let fixture = fixture(&["[", "**/drafts/"]);
    let exclusions = IndexExclusions::from_settings(&fixture.settings, &fixture.data_dir);
    assert!(exclusions.is_excluded(&fixture.data_dir.join("notes/drafts/a.md"), false));
    assert!(!exclusions.is_excluded(&fixture.data_dir.join("notes/keep.md"), false));
}

#[test]
fn paths_outside_the_data_dir_are_never_excluded() {
    let fixture = fixture(&[]);
    let exclusions = IndexExclusions::from_settings(&fixture.settings, &fixture.data_dir);
    assert!(!exclusions.is_excluded(Path::new("/tmp/elsewhere/.git/config"), false));
    assert!(!exclusions.is_excluded(Path::new("/tmp/elsewhere/node_modules/a.js"), false));
}

#[test]
fn current_reuses_the_cached_collection() {
    let fixture = fixture(&[]);
    let first = IndexExclusions::current(&fixture.data_dir);
    let second = IndexExclusions::current(&fixture.data_dir);
    assert!(std::sync::Arc::ptr_eq(&first, &second));
}

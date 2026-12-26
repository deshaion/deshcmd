use super::*;
use serde_json::{Value, json};
use tempfile::tempdir;

fn package(root: &Path, id: &str, edit: impl FnOnce(&mut Value)) -> PathBuf {
    let dir = root.join(id);
    fs::create_dir_all(&dir).unwrap();
    let name = format!("viewer.{}", env::consts::DLL_EXTENSION);
    fs::write(dir.join(&name), b"not a loadable library").unwrap();
    let mut manifest = json!({
        "schema":1,"abi_major":1,"id":id,"version":"1.0",
        "extensions":["MD","md"],"libraries":{(TARGET):name},"views":["document.v1"]
    });
    edit(&mut manifest);
    fs::write(dir.join("plugin.json"), manifest.to_string()).unwrap();
    dir.canonicalize().unwrap()
}

#[test]
fn portable_roots_and_target_selection() {
    let tmp = tempdir().unwrap();
    let roots = plugin_roots(&tmp.path().join("app"), tmp.path());
    assert_eq!(roots[0], tmp.path().join("plugins"));
    let dir = package(&roots[0], "org.example.md", |m| {
        m["prefetch"] = json!("nearby")
    });
    let catalog = Catalog::scan(&roots[..2]);
    assert!(catalog.errors.is_empty());
    assert_eq!(catalog.packages.len(), 1);
    assert_eq!(catalog.packages[0].prefetch, Prefetch::Nearby);
    let file = Path::new("notes.Md");
    assert!(catalog.registry(|_| false).resolve(file, None).is_none());
    let registry = catalog.registry(|_| true);
    assert_eq!(registry.resolve(file, None).unwrap().directory, dir);
    assert!(registry.resolve(Path::new("unknown"), None).is_none());
}

#[test]
fn duplicates_require_choice_and_disabled_copies_cannot_shadow() {
    let tmp = tempdir().unwrap();
    let roots = [tmp.path().join("a"), tmp.path().join("b")];
    let first = package(&roots[0], "same", |_| {});
    let other = package(&roots[1], "same", |_| {});
    let catalog = Catalog::scan(&roots);
    let all = catalog.registry(|_| true);
    let file = Path::new("README.md");
    assert!(all.resolve(file, None).is_none());
    assert_eq!(all.resolve(file, Some(&other)).unwrap().directory, other);
    let enabled = catalog.registry(|p| p.directory == first);
    assert!(enabled.resolve(file, Some(&other)).is_none());
    assert_eq!(enabled.resolve(file, None).unwrap().prefetch, Prefetch::Off);
}

#[test]
fn broken_packages_do_not_hide_valid_neighbors() {
    let tmp = tempdir().unwrap();
    let root = tmp.path();
    package(root, "good", |_| {});
    package(root, "wrong", |m| m["libraries"] = json!({}));
    package(root, "abi", |m| m["abi_major"] = json!(2));
    package(root, "schema", |m| m["schema"] = json!(2));
    package(root, "identity", |m| m["id"] = json!("good"));
    package(root, "badext", |m| m["extensions"] = json!([".md"]));
    package(root, "views", |m| m["views"] = json!(["unknown"]));
    package(root, "escape", |m| {
        m["libraries"][TARGET] = json!(format!("../good/viewer.{}", env::consts::DLL_EXTENSION))
    });
    let huge = package(root, "huge", |_| {});
    fs::write(
        huge.join("plugin.json"),
        vec![b' '; MAX_MANIFEST as usize + 1],
    )
    .unwrap();
    let catalog = Catalog::scan(&[root.to_owned(), root.join("missing")]);
    assert_eq!(catalog.errors.len(), 8);
    assert_eq!(catalog.packages.len(), 1);
    assert_eq!(catalog.packages[0].id, "good");
}

#[cfg(unix)]
#[test]
fn rejects_symlinks_to_external_files() {
    use std::os::unix::fs::symlink;
    let tmp = tempdir().unwrap();
    let root = tmp.path().join("plugins");
    let dir = package(&root, "viewer", |_| {});
    let library = dir.join(format!("viewer.{}", env::consts::DLL_EXTENSION));
    let outside = tmp.path().join(library.file_name().unwrap());
    fs::rename(&library, &outside).unwrap();
    symlink(outside, library).unwrap();
    let catalog = Catalog::scan(&[root]);
    assert!(catalog.packages.is_empty());
    assert_eq!(catalog.errors.len(), 1);
}

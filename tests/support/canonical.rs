//! Read the annotations produced by actual imports.
use std::fs;
use std::path::{Path, PathBuf};

/// Pointer documents under sources/, or an empty list when that path is not a directory.
pub fn pointer_paths(root: &Path) -> Vec<PathBuf> {
    let sources = root.join("sources");
    if !sources.is_dir() {
        return Vec::new();
    }
    let mut paths = Vec::new();
    for entry in fs::read_dir(sources).unwrap() {
        let entry = entry.unwrap();
        if entry.path().extension().is_some_and(|ext| ext == "md") {
            paths.push(entry.path());
        }
    }
    paths
}

/// Read the only annotation in a single-import fixture.
pub fn pointer(root: &Path) -> (PathBuf, serde_yaml::Value) {
    let [path] = pointer_paths(root)
        .try_into()
        .expect("one annotation for the only import");
    let text = fs::read_to_string(&path).unwrap();
    let frontmatter = text
        .strip_prefix("---\n")
        .unwrap()
        .split_once("\n---")
        .unwrap()
        .0;
    (path, serde_yaml::from_str(frontmatter).unwrap())
}

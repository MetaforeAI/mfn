//! AST quality gate over every maintained Rust target in the release workspace.
mod limits;
use std::path::{Path, PathBuf};

#[test]
fn supported_rust_obeys_file_definition_and_control_nesting_limits() {
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
    assert_eq!(
        std::env::current_dir().unwrap().canonicalize().unwrap(),
        manifest.canonicalize().unwrap(),
        "stale Cargo binary references another source candidate"
    );
    let root = manifest.parent().unwrap();
    let mut files = Vec::new();
    for package in [
        ".",
        "mfn-core",
        "mfn-binary-protocol",
        "mfn-persistence",
        "mfn-integration",
        "layer2-rust-dsr",
        "layer4-rust-cpe",
        "layer5-rust-psr",
    ] {
        for target in ["src", "tests", "examples", "benches"] {
            let directory = root.join(package).join(target);
            if directory.is_dir() {
                collect(&directory, &mut files);
            }
        }
    }
    files.sort();
    files.dedup();
    let failures = files
        .iter()
        .flat_map(|path| limits::check(path))
        .collect::<Vec<_>>();
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

fn collect(directory: &Path, files: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(directory).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            collect(&path, files);
        } else if path.extension().is_some_and(|extension| extension == "rs") {
            files.push(path);
        }
    }
}

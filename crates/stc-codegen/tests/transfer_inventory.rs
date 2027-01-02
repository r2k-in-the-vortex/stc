//! Review boundary for raw IR operations. Compare actual call expressions
//! within each function so swapping a destination also requires review.
//! See tests/transfer/README.md for the exemption rationale.
use std::path::Path;

fn collect(source: &str, file: &str, sites: &mut Vec<String>) {
    let mut function = "";
    let mut rest = source;
    while let Some((line, tail)) = rest.split_once('\n') {
        rest = tail;
        if line.trim_start().starts_with("//") {
            continue;
        }
        if let Some((prefix, decl)) = line.split_once("fn ")
            && (prefix.is_empty() || prefix.ends_with(char::is_whitespace))
            && let Some((name, _)) = decl.split_once('(')
        {
            function = name;
        }
        if file == "ir.rs" && function == "malformed_operands_fail_function_validation" {
            continue;
        }
        for op in [
            ".store(",
            ".memcpy(",
            ".call_ptr(",
            "\"store {",
            "call void @llvm.memcpy.",
        ] {
            for (pos, _) in line.match_indices(op) {
                let start = source.len() - tail.len() - line.len() - 1 + pos;
                let call = source[start..].split(';').next().unwrap();
                let compact: String = call.split_whitespace().collect();
                sites.push(format!("{file} {function} {compact}"));
            }
        }
    }
}

fn scan(root: &Path, folder: &Path, sites: &mut Vec<String>) {
    for entry in folder.read_dir().unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            scan(root, &path, sites);
        } else if path.extension().is_some_and(|ext| ext == "rs") {
            let file = path
                .strip_prefix(root)
                .unwrap()
                .to_str()
                .unwrap()
                .replace('\\', "/");
            let source = std::fs::read_to_string(&path).unwrap();
            collect(&source, &file, sites);
        }
    }
}

#[test]
fn only_reviewed_raw_operations() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut sites = vec![];
    scan(&root, &root, &mut sites);
    sites.sort();
    let reviewed = include_str!("../../../tests/transfer/raw-sites.txt")
        .lines()
        .collect::<Vec<_>>();
    assert_eq!(
        sites, reviewed,
        "Review new raw transfers or use store_payload"
    );
}

#[test]
fn guard_catches_a_new_raw_write() {
    let mut sites = vec![];
    collect(
        "fn emit() {\n let trap_fn = resolve();\n f.store(\n &bad, &destination, None);\n}\n",
        "sample.rs",
        &mut sites,
    );
    assert_eq!(sites, ["sample.rs emit .store(&bad,&destination,None)"]);
}

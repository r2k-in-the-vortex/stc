//! Exercise real compiler modules against independently encoded storage.
#[path = "../../../../tests/transfer/expectations.rs"]
mod expectations;

use super::{
    TestDir, build_ok, clang, host_guard, host_platform, open_candidate, root_id, write_u32,
};
use stc_runtime::{Host, LoadMode, ManifestStore};
use std::fmt::Write;

fn width(t: &str) -> usize {
    match t {
        "SINT" | "USINT" | "BOOL" | "CHAR" | "BYTE" => 1,
        "INT" | "UINT" | "WCHAR" | "WORD" => 2,
        "DINT" | "UDINT" | "REAL" | "UCHAR" | "DWORD" => 4,
        "STRING[8]" => 12,
        "WSTRING[8]" => 20,
        "USTRING[8]" => 36,
        _ => 8,
    }
}

fn bounds(t: &str) -> (i128, i128) {
    let n = 1i128 << (8 * width(t));
    if t.starts_with('U') {
        (0, n - 1)
    } else {
        (-n / 2, n / 2 - 1)
    }
}

fn cases(src: &str, dst: &str) -> Vec<i128> {
    if src.ends_with("INT") {
        let (a, b) = bounds(src);
        let (c, d) = bounds(dst);
        let mut v = vec![a, b, -2, -1, 0, 1, 16_777_217, c - 1, c, d, d + 1];
        v.retain(|x| (a..=b).contains(x));
        v.sort_unstable();
        v.dedup();
        v
    } else {
        vec![match src {
            "BOOL" => 1,
            "REAL" => i128::from((-1.25_f32).to_bits()),
            "LREAL" => i128::from((-1.25_f64).to_bits()),
            "STRING[8]" | "WSTRING[8]" | "USTRING[8]" => 1 + (65i128 << 32),
            "BYTE" | "WORD" | "DWORD" | "LWORD" => -1,
            _ => 65,
        }]
    }
}

// D-064 integer narrowing checks the mathematical range. Equal widths
// preserve bits and widening extends according to the source signedness.
#[allow(clippy::cast_precision_loss)]
fn expected(src: &str, dst: &str, x: i128) -> Option<i128> {
    let (lo, hi) = if dst.ends_with("INT") {
        bounds(dst)
    } else {
        (0, 0)
    };
    if dst.ends_with("INT") && width(src) > width(dst) && !(lo..=hi).contains(&x) {
        return None;
    }
    Some(match (src, dst) {
        ("DATE", "LDATE") => x * 86_400_000_000_000,
        ("REAL", "LREAL") => i128::from((-1.25_f64).to_bits()),
        (s, "REAL") if s.ends_with("INT") => i128::from((x as f32).to_bits()),
        (s, "LREAL") if s.ends_with("INT") => i128::from((x as f64).to_bits()),
        (s, _) if matches!(s, "BYTE" | "WORD" | "DWORD" | "LWORD") => (1i128 << (width(s) * 8)) - 1,
        _ => x,
    })
}

fn encode(t: &str, x: i128) -> Vec<u8> {
    let mut v = x.to_le_bytes().to_vec();
    v.resize(width(t), 0);
    v
}

fn run(pairs: &[(&str, &str, u8)], release: bool) {
    let directory = TestDir::new(if release { "matrix_opt" } else { "matrix_dbg" });
    let mut globals = String::from("VAR_GLOBAL Sel : DINT;");
    let mut defs = String::new();
    let mut body = String::from("PROGRAM Main VAR ok : BOOL; END_VAR CASE Sel OF\n");
    for (i, &(s, d, mode)) in pairs.iter().enumerate() {
        writeln!(globals, "Src{i} : {s}; Dst{i} : ARRAY[0..2] OF {d};").unwrap();
        // Explicit-only pairs exercise the conversion inside the producer,
        // never smuggle narrowing through the output binding itself.
        let (out, expr) = if mode == b'E' {
            (d, format!("{s}_TO_{d}(Src{i})"))
        } else {
            (s, format!("Src{i}"))
        };
        writeln!(defs,"FUNCTION Send{i} : BOOL VAR_OUTPUT V : {out}; END_VAR V := {expr}; Send{i} := TRUE; END_FUNCTION
FUNCTION Take{i} : {d} VAR_INPUT V : {d}; END_VAR Take{i} := V; END_FUNCTION").unwrap();
        let k = i * 3;
        writeln!(
            body,
            "{k}: Dst{i}[1] := {expr};
{}: ok := Send{i}(V => Dst{i}[1]);
{}: Dst{i}[1] := Take{i}({expr});",
            k + 1,
            k + 2
        )
        .unwrap();
    }
    let file = directory.source(
        "matrix",
        &format!("{globals} END_VAR\n{defs}\n{body} END_CASE; END_PROGRAM"),
    );
    build_ok(
        &directory,
        &file,
        "matrix",
        if release { &["--release"] } else { &[] },
    );
    let platform = host_platform();
    let mut host = Host::new(platform.clone(), ManifestStore::memory());
    host.load(
        open_candidate(&directory, "matrix", &platform),
        LoadMode::Auto,
    )
    .unwrap();
    let manifest = directory.manifest("matrix");
    let selector = root_id(&manifest, "_ROOT::SEL");
    let mut counts = [0; 2];
    for (i, &(s, d, _)) in pairs.iter().enumerate() {
        let src = root_id(&manifest, &format!("_ROOT::SRC{i}"));
        let dst = root_id(&manifest, &format!("_ROOT::DST{i}"));
        for x in cases(s, d) {
            for route in 0..3 {
                let label = format!("{s} -> {d}, x={x}, route={route}, release={release}");
                write_u32(&mut host, selector, u32::try_from(i * 3 + route).unwrap());
                host.root_storage_mut(src)
                    .unwrap()
                    .copy_from_slice(&encode(s, x));
                let w = width(d);
                let mut want = vec![0xa5; 3 * w];
                host.root_storage_mut(dst).unwrap().copy_from_slice(&want);
                let result = host.cycle();
                if let Some(y) = expected(s, d, x) {
                    result.unwrap_or_else(|e| panic!("{label}: {e:?}"));
                    want[w..2 * w].copy_from_slice(&encode(d, y));
                    counts[0] += 1;
                } else {
                    let error = result.expect_err(&label);
                    assert!(
                        format!("{error:?}").contains("code 3 at span "),
                        "{label}: {error:?}"
                    );
                    counts[1] += 1;
                }
                assert_eq!(host.root_storage(dst).unwrap(), want, "{label}");
            }
        }
    }
    eprintln!(
        "release={release}, pairs={}, writes and traps={counts:?}",
        pairs.len()
    );
}

fn matrix(full: bool) {
    if clang().is_none() {
        assert!(!full, "clang required");
        return;
    }
    let _guard = host_guard();
    let pairs: Vec<_> = expectations::pairs()
        .filter(|&(s, d, m)| {
            (m == b'I' || (s.ends_with("INT") && d.ends_with("INT")))
                && (full
                    || matches!(
                        (s, d),
                        ("INT", "DINT")
                            | ("DINT", "USINT")
                            | ("LINT", "REAL")
                            | ("BOOL", "BOOL")
                            | ("DATE", "LDATE")
                            | ("STRING[8]", "STRING[8]")
                    ))
        })
        .collect();
    for release in [false, true] {
        run(&pairs, release);
    }
}

#[test]
fn representative_native_transfers() {
    matrix(false);
}

#[test]
#[ignore = "full native matrix, required before phase acceptance"]
fn full_native_transfers() {
    matrix(true);
}

#[test]
fn unaligned_reference_transfer() {
    if clang().is_none() {
        return;
    }
    let _guard = host_guard();
    for release in [false, true] {
        let directory = TestDir::new("unaligned_transfer");
        let file = directory.source(
            "unaligned",
            "
VAR_GLOBAL Buffer : ARRAY[0..2] OF DINT; Dest : REF_TO DINT; Src : INT := -2; END_VAR
PROGRAM Main
    IF Dest = NULL THEN Dest := REF(Buffer[0]); ELSE Dest^ := Src; END_IF;
END_PROGRAM",
        );
        build_ok(
            &directory,
            &file,
            "unaligned",
            if release { &["--release"] } else { &[] },
        );
        let platform = host_platform();
        let mut host = Host::new(platform.clone(), ManifestStore::memory());
        host.load(
            open_candidate(&directory, "unaligned", &platform),
            LoadMode::Auto,
        )
        .unwrap();
        let manifest = directory.manifest("unaligned");
        let dst = root_id(&manifest, "_ROOT::DEST");
        let buffer = root_id(&manifest, "_ROOT::BUFFER");
        host.cycle().unwrap();
        // The host supplies an unaligned view by changing only the byte
        // offset (field 2 of PlaceDescriptor) of a real root reference.
        let bytes = host.root_storage_mut(buffer).unwrap();
        bytes.fill(0xa5);
        assert!(bytes.as_ptr().addr().is_multiple_of(4));
        host.root_storage_mut(dst).unwrap()[8..16].copy_from_slice(&1_i64.to_le_bytes());
        host.cycle().unwrap();
        let mut expected = [0xa5; 12];
        expected[1..5].copy_from_slice(&(-2i32).to_le_bytes());
        assert_eq!(host.root_storage(buffer).unwrap(), expected);
    }
}

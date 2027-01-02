//! Each fixture has one suspect edge. A diagnostic on any unrelated token
//! cannot make a rejection test pass.
mod common;
#[path = "../../../tests/transfer/expectations.rs"]
mod expectations;

use common::analyze_source;

fn check(source: &str, region: &str, accepted: bool) {
    let (analysis, sink) = analyze_source(source);
    let start = source.rfind(region).unwrap();
    let end = start + region.len();
    let errors: Vec<_> = sink.iter().filter(|d| d.is_error()).collect();
    if accepted {
        assert!(errors.is_empty(), "{source} {errors:?}");
        analysis
            .hir
            .check_codegen_invariants()
            .unwrap_or_else(|msg| panic!("{source}: {msg}"));
    } else {
        assert!(
            errors.iter().any(|d| {
                let span = d.primary;
                (span.start as usize) < end
                    && (span.end as usize) > start
                    && span.start < span.end
                    && span.end as usize <= source.len()
            }),
            "expected rejection at {region} in {source}: {errors:?}"
        );
    }
}

fn exercise(src: &str, dst: &str, mode: u8) {
    let value = mode == b'I';
    let vars = format!("VAR_GLOBAL Alpha : {src}; Beta : {dst}; END_VAR");
    let main =
        |body: &str| format!("{vars} PROGRAM Main VAR ok : BOOL; END_VAR {body} END_PROGRAM");
    let program = main("Beta := Alpha;");
    check(&program, "Beta := Alpha", value);
    let hir = common::assert_clean(&main("")).hir;
    let globals: Vec<_> = hir
        .defs
        .iter()
        .filter_map(|def| match def.kind {
            stc_hir::DefKind::Global { ty, .. } => Some(ty),
            _ => None,
        })
        .collect();
    assert_eq!(globals.len(), 2);
    assert_eq!(
        hir.can_convert(globals[1], globals[0]),
        mode != b'-',
        "{src} -> {dst}"
    );
    check(
        &format!("{vars} FUNCTION ResultFn : {dst} ResultFn := Alpha; END_FUNCTION"),
        "ResultFn := Alpha",
        value,
    );

    for (decl, binding, body, accepted) in [
        (
            format!("VAR_INPUT V : {dst}; END_VAR"),
            "V := Alpha",
            "",
            value,
        ),
        (
            format!("VAR_OUTPUT V : {src}; END_VAR"),
            "V => Beta",
            "V := Alpha;",
            value,
        ),
        (
            format!("VAR_IN_OUT V : {dst}; END_VAR"),
            "V := Alpha",
            "",
            src == dst,
        ),
    ] {
        let call = format!("Transfer({binding})");
        let function =
            format!("FUNCTION Transfer : BOOL {decl} {body} Transfer := TRUE; END_FUNCTION");
        check(
            &format!("{function} {}", main(&format!("ok := {call};"))),
            &call,
            accepted,
        );
        let method = format!(
            "CLASS Obj METHOD PUBLIC Transfer : BOOL {decl} {body} Transfer := TRUE; END_METHOD END_CLASS"
        );
        let method_call = format!("inst.{call}");
        check(
            &format!(
                "{method} {vars} PROGRAM Main VAR inst : Obj; ok : BOOL; END_VAR ok := {method_call}; END_PROGRAM"
            ),
            &method_call,
            accepted,
        );
        let block = format!("FUNCTION_BLOCK Device {decl} {body} END_FUNCTION_BLOCK");
        let fb_call = format!("inst({binding})");
        check(
            &format!(
                "{block} {vars} PROGRAM Main VAR inst : Device; END_VAR {fb_call}; END_PROGRAM"
            ),
            &fb_call,
            accepted,
        );
        if !decl.starts_with("VAR_IN_OUT") {
            let config = format!(
                "CONFIGURATION C RESOURCE R ON Cpu PROGRAM inst : Main ({binding}); END_RESOURCE END_CONFIGURATION"
            );
            check(
                &format!("{vars} PROGRAM Main {decl} {body} END_PROGRAM {config}"),
                binding,
                accepted,
            );
        }
    }
}

#[test]
fn representative_transfer_routes() {
    for (src, dst, mode) in expectations::pairs().filter(|&(s, d, _)| {
        matches!(
            (s, d),
            ("INT", "DINT")
                | ("DINT", "INT")
                | ("BOOL", "BOOL")
                | ("UINT", "INT")
                | ("WORD", "BYTE")
                | ("DINT", "STRING[8]")
                | ("TIME", "LTIME")
                | ("DATE", "LTOD")
                | ("TOD", "LDATE")
                | ("DT", "LDT")
                | ("UCHAR", "UCHAR")
                | ("LREAL", "INT")
                | ("STRING[8]", "STRING[8]")
        )
    }) {
        exercise(src, dst, mode);
    }
}

#[test]
#[ignore = "full ordered transfer matrix, required before phase acceptance"]
fn full_transfer_routes() {
    let mut counts = [0usize; 3];
    for (src, dst, mode) in expectations::pairs() {
        exercise(src, dst, mode);
        counts[match mode {
            b'I' => 0,
            b'E' => 1,
            _ => 2,
        }] += 1;
    }
    eprintln!("implicit, explicit-only, forbidden: {counts:?}");
    assert_eq!(counts.iter().sum::<usize>(), 29 * 29);
}

#[test]
fn integer_promotion_matrix() {
    // Indices into the first eight rows of TYPES. A dash means that no
    // integer type covers both ranges. Inspect operands even for comparison.
    let rows = [
        "0123123-", "1123123-", "2223223-", "3333333-", "11234567", "22235567", "33336667",
        "----7777",
    ];
    for (i, row) in rows.iter().enumerate() {
        for (j, cell) in row.bytes().enumerate() {
            let (a, b) = (expectations::TYPES[i], expectations::TYPES[j]);
            let expected = if cell == b'-' {
                "LINT"
            } else {
                expectations::TYPES[usize::from(cell - b'0')]
            };
            let source = format!(
                "PROGRAM P VAR x : {a}; y : {b}; z : {expected}; flag : BOOL; END_VAR
            z := x + y; flag := x < y; z := MAX(x,y); END_PROGRAM"
            );
            if cell == b'-' {
                common::assert_error(&source, stc_sema::codes::TYPE_INVALID_OPERAND);
                continue;
            }
            let hir = common::assert_clean(&source).hir;
            hir.check_codegen_invariants().unwrap();
            let ty = hir.types.int(cell < b'4', 8 << ((cell - b'0') % 4));
            let mut binaries = 0;
            for expr in &hir.exprs {
                if let stc_hir::ExprKindHir::Binary { lhs, rhs, .. } = expr.kind {
                    assert_eq!(hir.expr(lhs).ty, ty, "{source}");
                    assert_eq!(hir.expr(rhs).ty, ty, "{source}");
                    binaries += 1;
                }
            }
            assert_eq!(binaries, 2);
        }
    }
}

//! D-300. Check values that bypass the ordinary assignment syntax.
mod common;
use common::{assert_clean, assert_error};
use stc_hir::{DefKind, ExprKindHir, StmtKindHir};
use stc_sema::codes;

#[test]
fn check_constant_boundaries_before_codegen() {
    for code in [
        "VAR_GLOBAL G : INT := 40000; END_VAR",
        "PROGRAM Main VAR V : INT := 40000; END_VAR END_PROGRAM",
        "FUNCTION F : INT VAR_INPUT N : INT := 40000; END_VAR F := N; END_FUNCTION",
        "FUNCTION F : INT VAR V : INT := 40000; END_VAR F := V; END_FUNCTION",
        "PROGRAM P VAR x : SINT; END_VAR x := 200 + 1; END_PROGRAM",
        "FUNCTION F : INT VAR_INPUT N : INT; END_VAR F := N; END_FUNCTION PROGRAM P VAR x : INT; END_VAR x := F(40000); END_PROGRAM",
        "FUNCTION F : INT F := -40000; END_FUNCTION",
        "PROGRAM Main VAR I : INT; END_VAR FOR I := -40000 TO 1 DO END_FOR; END_PROGRAM",
        "PROGRAM Main VAR I : INT; END_VAR FOR I := 1 TO 40000 DO END_FOR; END_PROGRAM",
        "PROGRAM Main VAR I : INT; END_VAR FOR I := 1 TO 2 BY -40000 DO END_FOR; END_PROGRAM",
    ] {
        assert_error(code, codes::CONST_FAILURE);
    }
    assert_error(
        "PROGRAM Main VAR V : INT := REAL#1.5; END_VAR END_PROGRAM",
        codes::TYPE_MISMATCH,
    );
    assert_error(
        "PROGRAM Main VAR I AT %IW0 : INT; END_VAR FOR I := 1 TO 2 DO END_FOR; END_PROGRAM",
        codes::IO_INPUT_WRITE,
    );
}

#[test]
fn release_gate_checks_loop_operands_and_declaration_types() {
    let source="VAR_GLOBAL G : INT := 1; Wide : DINT := 2; END_VAR
        FUNCTION F : INT VAR_INPUT N : INT := 1; END_VAR VAR V : INT := 1; END_VAR F := N; END_FUNCTION
        PROGRAM Main VAR I : INT := 1; END_VAR
            FOR I := -Wide TO Wide BY -1 DO END_FOR;
        END_PROGRAM";
    let hir = assert_clean(source).hir;
    hir.check_codegen_invariants().unwrap();
    let wide = hir
        .defs
        .iter()
        .find_map(|d| match d.kind {
            DefKind::Global { init, ty, .. } if ty == hir.types.int(true, 32) => init,
            _ => None,
        })
        .unwrap();
    for fault in [
        "global", "field", "local", "default", "start", "end", "step",
    ] {
        let mut bad = assert_clean(source).hir;
        match fault {
            "global" => {
                for d in &mut bad.defs {
                    if let DefKind::Global { init, .. } = &mut d.kind {
                        *init = Some(wide);
                    }
                }
            }
            "field" => {
                bad.fields
                    .iter_mut()
                    .find(|f| f.init.is_some())
                    .unwrap()
                    .init = Some(wide)
            }
            "local" => {
                bad.locals
                    .iter_mut()
                    .find(|v| v.init.is_some())
                    .unwrap()
                    .init = Some(wide)
            }
            "default" => {
                bad.params
                    .iter_mut()
                    .find(|v| v.default.is_some())
                    .unwrap()
                    .default = Some(wide)
            }
            _ => {
                for stmt in &mut bad.stmts {
                    if let StmtKindHir::For {
                        start, end, step, ..
                    } = &mut stmt.kind
                    {
                        let operand = match fault {
                            "start" => start,
                            "end" => end,
                            _ => step,
                        };
                        assert!(matches!(hir.expr(*operand).kind, ExprKindHir::Cast { .. }));
                        *operand = wide;
                    }
                }
            }
        }
        bad.check_invariants().unwrap();
        bad.check_codegen_invariants().expect_err(fault);
    }
}

#[test]
fn typed_literals_keep_their_source_type() {
    assert_error(
        "PROGRAM Main VAR D : DATE := LDATE#1970-01-02; END_VAR END_PROGRAM",
        codes::TYPE_MISMATCH,
    );
    for (ty, value) in [("BOOL", "INT#1"), ("BYTE", "WORD#1"), ("INT", "REAL#1.5")] {
        for code in [
            format!("PROGRAM P VAR x : {ty} := {value}; END_VAR END_PROGRAM"),
            format!("PROGRAM P VAR x : {ty}; END_VAR x := {value}; END_PROGRAM"),
            format!(
                "FUNCTION F : {ty} VAR_INPUT N : {ty}; END_VAR F := N; END_FUNCTION PROGRAM P VAR x : {ty}; END_VAR x := F({value}); END_PROGRAM"
            ),
        ] {
            assert!(common::analyze_source(&code).1.has_errors(), "{code}");
        }
    }
    assert_clean(
        "PROGRAM P VAR x : BOOL := 1; y : BYTE := 1; z : DINT := INT#1; END_VAR x := 0; y := WORD_TO_BYTE(WORD#1); z := INT#1; END_PROGRAM",
    );
}

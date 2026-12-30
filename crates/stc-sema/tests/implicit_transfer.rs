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
        "FUNCTION F : INT F := -40000; END_FUNCTION",
        "PROGRAM Main VAR I : INT; END_VAR FOR I := -40000 TO 1 DO END_FOR; END_PROGRAM",
        "PROGRAM Main VAR I : INT; END_VAR FOR I := 1 TO 40000 DO END_FOR; END_PROGRAM",
        "PROGRAM Main VAR I : INT; END_VAR FOR I := 1 TO 2 BY -40000 DO END_FOR; END_PROGRAM",
    ] {
        assert_error(code, codes::CONST_FAILURE);
    }
    assert_error(
        "FUNCTION F : INT VAR_INPUT N : INT; END_VAR F := N; END_FUNCTION PROGRAM P VAR x : INT; END_VAR x := F(40000); END_PROGRAM",
        codes::CALL_ARITY,
    );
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
    let source="VAR_GLOBAL G : INT := 1; Wide : DINT := 2; Narrow : SINT := 1; END_VAR
        FUNCTION F : INT VAR_INPUT N : INT := 1; END_VAR VAR V : INT := 1; END_VAR F := N; END_FUNCTION
        PROGRAM Main VAR I : INT := 1; END_VAR
            FOR I := -Narrow TO Narrow BY SINT#1 DO END_FOR;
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

#[test]
fn untyped_real_literals_keep_destination_context() {
    assert_clean("PROGRAM Main VAR realvar : REAL := 0.2; END_VAR realvar := 0.2; END_PROGRAM");
    let program = |rhs: &str| {
        format!(
            "VAR_GLOBAL CONSTANT C : LREAL := 0.2; END_VAR
    PROGRAM Main VAR realvar : REAL; END_VAR realvar := {rhs}; END_PROGRAM"
        )
    };
    for rhs in ["C", "LREAL#0.2"] {
        assert_error(&program(rhs), codes::CONV_EXPLICIT);
    }
    assert_clean(&program("LREAL_TO_REAL(C)"));
}

#[test]
fn missing_conversion_or_constraint_fails_before_lowering() {
    for ty in ["DINT", "Limited"] {
        let mut hir = assert_clean(&format!(
            "TYPE Limited : INT (0..10); END_TYPE
        PROGRAM Main VAR x : INT; y : {ty}; END_VAR y := x; END_PROGRAM"
        ))
        .hir;
        hir.check_codegen_invariants().unwrap();
        let StmtKindHir::Assign { value, .. } = &mut hir.stmts[0].kind else {
            panic!("expected assignment")
        };
        let ExprKindHir::Cast { operand, .. } = hir.exprs[value.index()].kind else {
            panic!("expected conversion to {ty}")
        };
        *value = operand;
        hir.check_invariants().unwrap();
        assert!(
            hir.check_codegen_invariants()
                .unwrap_err()
                .contains("missing or incompatible")
        );
    }
}

#[test]
fn incompatible_alias_fails_before_lowering() {
    let mut hir = assert_clean(
        "FUNCTION F : BOOL VAR_IN_OUT x : INT; y : DINT; END_VAR F := TRUE; END_FUNCTION
    PROGRAM Main VAR a : INT; b : DINT; ok : BOOL; END_VAR ok := F(a,b); END_PROGRAM",
    )
    .hir;
    hir.check_codegen_invariants().unwrap();
    let args = hir
        .exprs
        .iter_mut()
        .find_map(|e| match &mut e.kind {
            ExprKindHir::Call { args, .. } => Some(args),
            _ => None,
        })
        .unwrap();
    args[0].value = args[1].value;
    args[0].target = args[1].target;
    hir.check_invariants().unwrap();
    assert!(hir.check_codegen_invariants().unwrap_err().contains("call"));
}

#[test]
fn integer_context_respects_signed_literals_and_typed_constants() {
    assert_clean(
        "FUNCTION F : INT VAR_INPUT x : INT; END_VAR F := x; END_FUNCTION
    PROGRAM Main VAR i : INT := -32768; u : UINT := 1; END_VAR
    i := F(-1); i := -32768; u := 1; u := INT_TO_UINT(INT#-1); END_PROGRAM",
    );
    for expr in ["N", "SINT_TO_INT(SINT#1)"] {
        assert_error(
            &format!(
                "VAR_GLOBAL CONSTANT N : INT := 1; END_VAR VAR_GLOBAL U : UINT := {expr}; END_VAR"
            ),
            codes::CONV_EXPLICIT,
        );
    }
    assert_error(
        "PROGRAM Main VAR i : INT; END_VAR i := -DINT#1; END_PROGRAM",
        codes::CONV_EXPLICIT,
    );
}

#[test]
fn comparisons_widen_in_either_order() {
    assert_clean(
        "PROGRAM Main VAR i : INT; u : UINT; d : DINT; b : BOOL; END_VAR
        b := i < d; b := d > i; b := u < d; b := d > u;
        b := LT(i,d); b := GT(d,i); b := LT(u,d); b := GT(d,u);
    END_PROGRAM",
    )
    .hir
    .check_codegen_invariants()
    .unwrap();
}

#[test]
fn common_integer_is_lossless_and_independent_of_order() {
    let program = |body: &str| {
        format!(
            "PROGRAM Main VAR i : INT; u : UINT; d : DINT; ud : UDINT; l : LINT; big : ULINT; b : BOOL; END_VAR {body} END_PROGRAM"
        )
    };
    for body in [
        "d := u + i; d := i MOD u; l := ud + d; l := i + ud;",
        "b := i < u; b := u > i; b := LT(i,u); b := GE(u,i);",
        "d := ADD(i,u); d := MAX(u,i); d := MIN(i,u); d := SEL(b,u,i);",
        "d := LIMIT(i,u,1); d := MUX(0,i,u);",
        "u := u + 1; u := 1 + u; u := MAX(u,1); u := SEL(b,1,u); u := SEL(b,u,1);",
        "big := big + 1; big := INT_TO_ULINT(i) + big;",
    ] {
        assert_clean(&program(body))
            .hir
            .check_codegen_invariants()
            .unwrap();
    }
    for body in [
        "l := big + i;",
        "b := i < big;",
        "b := GE(big,i);",
        "l := MAX(i,big);",
        "l := SEL(b,big,l);",
    ] {
        assert_error(&program(body), codes::TYPE_INVALID_OPERAND);
    }
    assert_error(&program("i := i + u;"), codes::CONV_EXPLICIT);
    assert_clean(
        "VAR_GLOBAL CONSTANT A : DINT := INT#-1 + UINT#65535; B : UINT := 1 + UINT#2; END_VAR",
    );
    for expr in ["INT#-1 + ULINT#1", "INT#-1 < ULINT#1"] {
        let ty = if expr.contains('<') { "BOOL" } else { "LINT" };
        assert_error(
            &format!("VAR_GLOBAL CONSTANT X : {ty} := {expr}; END_VAR"),
            codes::TYPE_INVALID_OPERAND,
        );
    }
}

//! D-300. A declaration bound to storage does not perform a value conversion.
mod common;
use common::{assert_clean, assert_error};
use stc_hir::{DefKind, ExprKindHir};
use stc_sema::codes;

fn rejects(source: &str, code: &str, binding: &str) {
    let (_, diagnostics) = assert_error(source, code);
    let span = diagnostics.iter().find(|d| d.code == code).unwrap().primary;
    let text = &source[span.start as usize..span.end as usize];
    assert!(
        text.contains(binding),
        "{text:?} did not include {binding:?}"
    );
}

#[test]
fn external_checks_the_global_even_when_declared_later() {
    let template = "PROGRAM Main VAR_EXTERNAL g : INT; END_VAR g := 1; END_PROGRAM
        VAR_GLOBAL g : INT; END_VAR";
    assert_clean(template);
    for ty in ["DINT", "UINT", "REAL"] {
        rejects(
            &template.replace("VAR_GLOBAL g : INT", &format!("VAR_GLOBAL g : {ty}")),
            codes::TYPE_MISMATCH,
            "g",
        );
    }
    let text = "VAR_GLOBAL g : STRING[5]; END_VAR PROGRAM Main VAR_EXTERNAL g : STRING[6]; END_VAR END_PROGRAM";
    rejects(text, codes::TYPE_MISMATCH, "g");
    let constant = template.replace("VAR_EXTERNAL", "VAR_EXTERNAL CONSTANT");
    rejects(&constant, codes::TYPE_ASSIGN, "g");
    assert_clean(&constant.replace("g := 1;", ""));
    rejects(
        "VAR_GLOBAL CONSTANT g : INT := 1; END_VAR PROGRAM Main VAR_EXTERNAL g : INT; END_VAR END_PROGRAM",
        codes::TYPE_ASSIGN,
        "g",
    );
}

const SOURCE: &str = "
    PROGRAM Main
    VAR_EXTERNAL g : INT; END_VAR
    VAR x : INT; sample AT %IW2 : INT; END_VAR
    VAR_ACCESS
        current : x : INT READ_WRITE;
        raw : %IW4 : INT READ_ONLY;
    END_VAR
    END_PROGRAM
    VAR_GLOBAL g : INT; END_VAR
    CONFIGURATION C
    RESOURCE R ON CPU
        PROGRAM inst : Main;
    END_RESOURCE
    VAR_ACCESS
        exported : inst.sample : INT READ_ONLY;
    END_VAR
    VAR_CONFIG
        inst.x AT %MW0 : INT := 2;
    END_VAR
    END_CONFIGURATION";

#[test]
fn access_and_configuration_paths_keep_type_and_permissions() {
    assert_clean(SOURCE);
    for path in ["current : x", "exported : inst.sample", "inst.x AT %MW0"] {
        rejects(
            &SOURCE.replace(&format!("{path} : INT"), &format!("{path} : DINT")),
            codes::TYPE_MISMATCH,
            path,
        );
    }
    for path in ["raw : %IW4", "exported : inst.sample"] {
        rejects(
            &SOURCE.replace(
                &format!("{path} : INT READ_ONLY"),
                &format!("{path} : INT READ_WRITE"),
            ),
            codes::IO_INPUT_WRITE,
            path,
        );
    }
    rejects(
        &SOURCE.replace("%MW0", "%IW0"),
        codes::TYPE_ASSIGN,
        "inst.x",
    );
}

#[test]
fn rebind_requires_compatible_pointees_but_deref_converts_values() {
    let source =
        "PROGRAM Main VAR x : INT; r : REF_TO INT; END_VAR r := REF(x); r^ := DINT#2; END_PROGRAM";
    assert_clean(source);
    rejects(
        &source.replace("REF_TO INT", "REF_TO DINT"),
        codes::TYPE_ASSIGN,
        "REF(x)",
    );
    rejects(
        &source.replace("x : INT", "x AT %IW0 : INT"),
        codes::REF_RULE,
        "REF(x)",
    );
    rejects(
        "FUNCTION F : INT VAR p : POINTER TO INT; END_VAR p := ADR(g); F := p^; END_FUNCTION VAR_GLOBAL g AT %IW0 : INT; END_VAR",
        codes::REF_RULE,
        "ADR(g)",
    );
}

#[test]
fn malformed_aliases_and_aggregate_elements_fail_the_release_gate() {
    for fault in ["external", "access", "location", "config"] {
        let mut bad = assert_clean(SOURCE).hir;
        let wide = bad.types.int(true, 32);
        match fault {
            "external" => {
                bad.locals
                    .iter_mut()
                    .find(|l| l.external_target.is_some())
                    .unwrap()
                    .ty = wide
            }
            "access" => {
                for def in &mut bad.defs {
                    if let DefKind::Configuration { config } = &mut def.kind {
                        config.var_access[0].read_only = false;
                    }
                }
            }
            "location" => {
                for expr in &mut bad.exprs {
                    if let ExprKindHir::Place(stc_hir::PlaceHir::Direct(a)) = &mut expr.kind {
                        a.size = Some(stc_hir::DirectSize::DWord);
                    }
                }
            }
            _ => {
                for def in &mut bad.defs {
                    if let DefKind::Configuration { config } = &mut def.kind {
                        config.config_inits[0].ty = wide;
                        config.config_inits[0].init = None;
                    }
                }
            }
        }
        bad.check_invariants().unwrap();
        bad.check_codegen_invariants().expect_err(fault);
    }
    for fault in ["element", "capacity", "field"] {
        let mut bad = assert_clean(
            "TYPE Data : STRUCT nums : ARRAY[1..2] OF INT; END_STRUCT; END_TYPE
        PROGRAM Main VAR d : Data := (nums := [1, 2]); wide : DINT := 3; END_VAR END_PROGRAM",
        )
        .hir;
        let wide = bad
            .fields
            .iter()
            .find(|f| f.ty == bad.types.int(true, 32))
            .unwrap()
            .init
            .unwrap();

        for expr in &mut bad.exprs {
            match &mut expr.kind {
                ExprKindHir::ArrayInit { elements } if fault == "element" => elements[0] = wide,
                ExprKindHir::ArrayInit { elements } if fault == "capacity" => {
                    elements.push(elements[0])
                }
                ExprKindHir::StructInit { fields } if fault == "field" => fields[0].1 = wide,
                _ => {}
            }
        }
        bad.check_invariants().unwrap();
        bad.check_codegen_invariants().expect_err(fault);
    }
}

#[test]
fn dotted_initializer_preserves_path_and_interleaved_source_order() {
    let hir = assert_clean("TYPE Inner : STRUCT x : INT; y : DINT; END_STRUCT;
            Outer : STRUCT nested : Inner; z : INT; END_STRUCT; END_TYPE
            PROGRAM Main VAR d : Outer := (nested.x := 1, z := 2, nested.y := 3); END_VAR END_PROGRAM").hir;
    let root = hir.fields.iter().find_map(|field| field.init).unwrap();
    let ExprKindHir::StructInit { fields } = &hir.expr(root).kind else {
        panic!()
    };
    assert_eq!(fields.len(), 3);
    assert_eq!(fields[0].0, fields[2].0);
    assert_ne!(fields[0].0, fields[1].0);
    for (i, width) in [(0, 16), (2, 32)] {
        let ExprKindHir::StructInit { fields: nested } = &hir.expr(fields[i].1).kind else {
            panic!()
        };
        assert_eq!(nested.len(), 1);
        assert_eq!(hir.expr(nested[0].1).ty, hir.types.int(true, width));
    }
}

#[test]
fn check_reference_and_array_initializer_leaf_conversions() {
    rejects(
        "VAR_GLOBAL g : INT; r : REF_TO DINT := REF(g); END_VAR",
        codes::TYPE_MISMATCH,
        "REF(g)",
    );
    rejects(
        "PROGRAM Main VAR a : ARRAY[1..2] OF INT := [1, NULL]; END_VAR END_PROGRAM",
        codes::TYPE_MISMATCH,
        "NULL",
    );
    rejects(
        "PROGRAM Main VAR a : ARRAY[1..2] OF BYTE := [1, WORD#2]; END_VAR END_PROGRAM",
        codes::TYPE_MISMATCH,
        "WORD#2",
    );
}

#[test]
fn constant_local_cannot_be_used_as_writable_storage() {
    rejects(
        "FUNCTION F : INT VAR CONSTANT x : INT := 0; END_VAR x := 2; F := x; END_FUNCTION",
        codes::TYPE_ASSIGN,
        "x := 2",
    );
    rejects(
        "FUNCTION F : INT VAR CONSTANT x : INT := 0; END_VAR VAR r : REF_TO INT; END_VAR r := REF(x); F := x; END_FUNCTION",
        codes::REF_RULE,
        "REF(x)",
    );
}

#[test]
fn forged_reference_and_pointer_targets_are_rejected() {
    for (constructor, ty) in [("REF", "REF_TO"), ("ADR", "POINTER TO")] {
        let source = format!(
            "FUNCTION F : INT VAR x : INT; other : DINT; p : {ty} INT; END_VAR
            other := 1; p := {constructor}(x); F := p^; END_FUNCTION"
        );
        let mut hir = assert_clean(&source).hir;
        let replacement = hir
            .stmts
            .iter()
            .find_map(|stmt| match stmt.kind {
                stc_hir::StmtKindHir::Assign { place, .. }
                    if hir.expr(place).ty == hir.types.int(true, 32) =>
                {
                    Some(place)
                }
                _ => None,
            })
            .unwrap();
        for expr in &mut hir.exprs {
            if let ExprKindHir::Ref { target } | ExprKindHir::AddressOf { target } = &mut expr.kind
            {
                *target = replacement;
            }
        }
        hir.check_invariants().unwrap();
        hir.check_codegen_invariants().expect_err(constructor);
    }
}

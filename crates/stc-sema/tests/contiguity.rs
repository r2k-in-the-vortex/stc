//! D-304: only callers that need a contiguous address must supply one.
mod common;
use common::{assert_clean, assert_error};
use stc_sema::codes;

const PAIR: &str = "TYPE Pair : STRUCT x : INT; y : INT; END_STRUCT; END_TYPE";
const ADDRESS: &str = "
FUNCTION Address : BOOL VAR_IN_OUT v : Pair; END_VAR VAR p : POINTER TO Pair; END_VAR
    p := ADR(v); Address := TRUE;
END_FUNCTION";

fn rejects_at(source: &str, actual: &str) {
    let (analysis, diagnostics) = assert_error(source, codes::REF_RULE);
    let errors: Vec<_> = diagnostics.iter().filter(|d| d.is_error()).collect();
    assert_eq!(errors.len(), 1, "{errors:?}");
    let span = errors[0].primary;
    assert_eq!(&source[span.start as usize..span.end as usize], actual);
    assert_eq!(analysis.hir.split_address_violations(), vec![span]);
    analysis.hir.check_codegen_invariants().unwrap_err();
}

#[test]
fn address_demand_follows_only_the_forwarded_argument() {
    let source = format!(
        "{PAIR}
VAR_GLOBAL stored : Pair; END_VAR
FUNCTION Forward : BOOL VAR_IN_OUT a, b : Pair; END_VAR
    Forward := Address(b);
END_FUNCTION
FUNCTION Invoke : BOOL VAR temp : Pair; END_VAR
    Invoke := Forward(temp, stored);
END_FUNCTION
{ADDRESS}"
    );
    rejects_at(&source, "stored");
    assert_clean(&source.replace("temp, stored", "stored, temp"));
    assert_clean(
        &source
            .replace("POINTER TO Pair", "POINTER TO INT")
            .replace("ADR(v)", "ADR(v.x)"),
    );
    rejects_at(
        &source
            .replace("POINTER TO Pair", "REF_TO Pair")
            .replace("ADR(v)", "REF(v)"),
        "stored",
    );
}

#[test]
fn address_demand_follows_fb_and_indexed_subobject() {
    let source = format!(
        "{PAIR}
TYPE Batch : STRUCT items : ARRAY[1..3] OF Pair; END_STRUCT; END_TYPE
FUNCTION_BLOCK Reader VAR_IN_OUT data : Batch; END_VAR VAR idx : INT; ok : BOOL; END_VAR
    ok := Address(data.items[idx]);
END_FUNCTION_BLOCK
PROGRAM Main VAR reader1 : Reader; batch1 : Batch; END_VAR
    reader1(data := batch1);
END_PROGRAM
{ADDRESS}"
    );
    rejects_at(&source, "batch1");
    assert_clean(
        &source
            .replace("POINTER TO Pair", "POINTER TO INT")
            .replace("ADR(v)", "ADR(v.y)"),
    );
}

#[test]
fn virtual_and_interface_calls_include_overrides() {
    for ty in ["I", "Base"] {
        let source = format!(
            "{PAIR}
INTERFACE I METHOD Read : BOOL VAR_IN_OUT v : Pair; END_VAR END_METHOD END_INTERFACE
CLASS Base IMPLEMENTS I
METHOD PUBLIC Read : BOOL VAR_IN_OUT v : Pair; END_VAR Read := TRUE; END_METHOD
END_CLASS
CLASS Child EXTENDS Base
METHOD PUBLIC OVERRIDE Read : BOOL VAR_IN_OUT v : Pair; END_VAR Read := Address(v); END_METHOD
END_CLASS
PROGRAM Main VAR obj : {ty}; data : Pair; ok : BOOL; END_VAR
    ok := obj.Read(data);
END_PROGRAM {ADDRESS}"
        );
        rejects_at(&source, "data");
        assert_clean(&source.replace("Read := Address(v);", "Read := SUPER.Read(v);"));
    }
}

#[test]
fn super_call_follows_base_implementation() {
    let source = format!("{PAIR}
CLASS Base METHOD PUBLIC Read : BOOL VAR_IN_OUT v : Pair; END_VAR Read := Address(v); END_METHOD END_CLASS
CLASS Child EXTENDS Base
METHOD PUBLIC Relay : BOOL VAR_IN_OUT v : Pair; END_VAR Relay := SUPER.Read(v); END_METHOD
END_CLASS
PROGRAM Main VAR obj : Child; data : Pair; ok : BOOL; END_VAR
    ok := obj.Relay(data);
END_PROGRAM {ADDRESS}");
    rejects_at(&source, "data");
}

#[test]
fn unrelated_overrides_do_not_impose_address_requirements() {
    assert_clean(&format!(
        "{PAIR}
CLASS Base METHOD PUBLIC Read : BOOL VAR_IN_OUT v : Pair; END_VAR Read := TRUE; END_METHOD END_CLASS
CLASS Sibling EXTENDS Base
METHOD PUBLIC OVERRIDE Read : BOOL VAR_IN_OUT v : Pair; END_VAR Read := Address(v); END_METHOD
END_CLASS
CLASS Child EXTENDS Base END_CLASS
PROGRAM Main VAR obj : Child; data : Pair; ok : BOOL; END_VAR
    ok := obj.Read(data);
END_PROGRAM {ADDRESS}"
    ));
}

#[test]
fn fb_direct_address_requires_contiguity_at_the_binding() {
    let source = format!(
        "{PAIR}
FUNCTION_BLOCK Reader VAR_IN_OUT data : Pair; END_VAR VAR_TEMP p : POINTER TO Pair; END_VAR
    p := ADR(data);
END_FUNCTION_BLOCK
PROGRAM Main VAR reader1 : Reader; data1 : Pair; END_VAR
    reader1(data := data1);
END_PROGRAM"
    );
    rejects_at(&source, "data1");
}

#[test]
fn external_fb_method_address() {
    let source = format!(
        "{PAIR}
FUNCTION_BLOCK Reader VAR_IN_OUT data : Pair; END_VAR
METHOD PUBLIC Inspect : BOOL VAR p : POINTER TO Pair; END_VAR
    p := ADR(data); Inspect := TRUE;
END_METHOD
END_FUNCTION_BLOCK
PROGRAM Main VAR reader1 : Reader; ok : BOOL; END_VAR
    ok := reader1.Inspect();
END_PROGRAM"
    );
    assert_clean(&source);
    rejects_at(
        &source
            .replace("ok := reader1.Inspect();", "reader1(data := other);")
            .replace("ok : BOOL;", "other : Pair;"),
        "other",
    );
}

#[test]
fn external_fb_field_has_no_contiguous_invocation_binding() {
    let source = format!(
        "{PAIR}
FUNCTION_BLOCK Reader VAR_IN_OUT data : Pair; END_VAR END_FUNCTION_BLOCK
PROGRAM Main VAR reader1 : Reader; ok : BOOL; END_VAR
    ok := Address(reader1.data);
END_PROGRAM {ADDRESS}"
    );
    rejects_at(&source, "reader1.data");
}

#[test]
fn recursive_forwarding_propagates_demands_once_per_binding() {
    let source = format!(
        "{PAIR}
FUNCTION Bounce : BOOL VAR_IN_OUT v : Pair; END_VAR Bounce := Relay(v); END_FUNCTION
FUNCTION Relay : BOOL VAR_IN_OUT v : Pair; END_VAR
    IF v.x > 0 THEN Relay := Bounce(v); ELSE Relay := Address(v); END_IF;
END_FUNCTION
PROGRAM Main VAR data : Pair; ok : BOOL; END_VAR ok := Relay(data); END_PROGRAM {ADDRESS}"
    );
    rejects_at(&source, "data");
}

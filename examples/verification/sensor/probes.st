(* Compiler-only probes. None is required to prove ScaleSensor. *)
FUNCTION Difference : DINT
VAR_INPUT a, b : DINT; END_VAR
    Difference := a - b;
END_FUNCTION

FUNCTION Reordered : DINT
VAR_INPUT x : DINT; END_VAR
    Reordered := Difference(b := DINT#12 / x, a := DINT#2147483647 + (DINT#1 - x));
END_FUNCTION

FUNCTION GuardedRatio : BOOL
VAR_INPUT x : DINT; END_VAR
    GuardedRatio := (x <> 0) AND ((DINT#12 / x) > DINT#2);
END_FUNCTION

FUNCTION Choice : DINT
VAR_INPUT x : DINT; END_VAR
    Choice := MUX(x, DINT#42, DINT#88, DINT#99);
END_FUNCTION

FUNCTION SelectValue : DINT
VAR_INPUT x : DINT; END_VAR
    SelectValue := SEL(x = 0, DINT#12 / x, DINT#0);
END_FUNCTION

FUNCTION SelectIndex : DINT
VAR_INPUT x : DINT; END_VAR
    SelectIndex := MUX(DINT#0, DINT#3, DINT#12 / x, DINT#4);
END_FUNCTION

FUNCTION ReversedBounds : DINT
VAR_INPUT x : DINT; END_VAR
    ReversedBounds := LIMIT(DINT#10, x, DINT#2);
END_FUNCTION

FUNCTION Magnitude : DINT
VAR_INPUT x : DINT; END_VAR
    Magnitude := MAX(DINT#2, MIN(ABS(x), DINT#99));
END_FUNCTION

FUNCTION Remainder : DINT
VAR_INPUT x : DINT; END_VAR
    Remainder := DINT#-2147483648 MOD x;
END_FUNCTION

FUNCTION SmallCount : UINT
VAR_INPUT x : DINT; END_VAR
    SmallCount := DINT_TO_UINT(x);
END_FUNCTION

FUNCTION WrapSign : DINT
VAR_INPUT x : DINT; END_VAR
    WrapSign := UDINT_TO_DINT(DINT_TO_UDINT(x));
END_FUNCTION

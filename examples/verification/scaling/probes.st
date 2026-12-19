(* The deliberately broken scaler multiplies before clamping. *)
FUNCTION Faulty : DINT
VAR_INPUT raw : DINT; END_VAR
VAR product : DINT; END_VAR
    product := raw * 10000;
    IF raw < 0 THEN
        Faulty := 0;
    ELSIF raw > 4095 THEN
        Faulty := 10000;
    ELSE
        Faulty := product / 4095;
    END_IF;
END_FUNCTION

FUNCTION Guarded : BOOL
VAR_INPUT x : DINT; enabled : BOOL; END_VAR
    Guarded := enabled AND ((x = 0) OR ((10 / x) > 1));
END_FUNCTION

FUNCTION Adjust : DINT
VAR_INPUT x : DINT; END_VAR
VAR delta : DINT := 2; END_VAR
    IF (x <> 0) AND (x <= 5) THEN
        Adjust := -x + delta;
    ELSIF x >= 6 THEN
        Adjust := x - delta;
    END_IF;
END_FUNCTION

FUNCTION Toggle : BOOL
VAR_INPUT a, b : BOOL; END_VAR
    Toggle := (NOT a) XOR b;
END_FUNCTION

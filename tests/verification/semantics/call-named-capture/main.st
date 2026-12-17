VAR_GLOBAL
  Count : DINT;
  R : DINT;
END_VAR

FUNCTION Bump : BOOL
  Count := Count + 1;
  Bump := TRUE;
END_FUNCTION

FUNCTION Capture : DINT
VAR_INPUT
  enabled : BOOL;
  sample : DINT;
END_VAR
  IF enabled THEN
    Capture := sample;
  END_IF;
END_FUNCTION

PROGRAM Main
  Count := 7;
  R := Capture(sample := Count, enabled := Bump());
END_PROGRAM

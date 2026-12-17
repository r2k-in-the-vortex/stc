FUNCTION Difference : DINT
VAR_INPUT
  a : DINT;
  b : DINT;
END_VAR
  Difference := a - b;
END_FUNCTION

VAR_GLOBAL
  R : DINT;
END_VAR
PROGRAM Main
VAR
  x : DINT;
  maxVal : DINT;
END_VAR
  maxVal := DINT#2147483647;
  R := Difference(b := 10 / x, a := maxVal + 1);
END_PROGRAM

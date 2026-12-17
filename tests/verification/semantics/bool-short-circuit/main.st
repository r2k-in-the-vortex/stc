VAR_GLOBAL
  AndR : BOOL;
  OrR : BOOL;
END_VAR
PROGRAM Main
VAR
  x : DINT;
END_VAR
  AndR := (x <> 0) AND ((10 / x) > 1);
  OrR := (x = 0) OR ((10 / x) > 1);
END_PROGRAM

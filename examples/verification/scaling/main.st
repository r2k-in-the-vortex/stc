FUNCTION Scale : DINT
VAR_INPUT
    raw : DINT;
END_VAR
VAR
    bounded : DINT;
END_VAR
    IF raw < 0 THEN
        bounded := 0;
    ELSIF raw > 4095 THEN
        bounded := 4095;
    ELSE
        bounded := raw;
    END_IF;
    Scale := (bounded * 10000) / 4095;
END_FUNCTION

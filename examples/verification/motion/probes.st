TYPE
    Band : USINT (0..200);
    Sample : STRUCT
        Code : DINT := -7;
        Active : BOOL := TRUE;
    END_STRUCT;
END_TYPE

FUNCTION Twice : DINT
VAR_INPUT n : DINT; END_VAR
    Twice := n * 2;
END_FUNCTION

FUNCTION_BLOCK Recorder
VAR_INPUT
    Reading : Sample;
    Raw : USINT;
END_VAR
VAR_OUTPUT
    Saved : Sample := (Active := FALSE);
    Level : Band;
    Count : DINT;
END_VAR
VAR_TEMP
    Delta : DINT := 7;
END_VAR
    Level := Raw;
    CASE Reading.Code OF
        1, 3..5:
            Saved.Code := Twice(Reading.Code);
            Saved.Active := Reading.Active;
        8:
            Saved.Active := FALSE;
    END_CASE;
    CASE Reading.Code OF
        0: Delta := 1;
        ELSE Delta := Delta + 1;
    END_CASE;
    Count := Count + Delta;
END_FUNCTION_BLOCK

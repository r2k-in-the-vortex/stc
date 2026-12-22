FUNCTION_BLOCK StrokeCounter
VAR_OUTPUT RETAIN
    Total : DINT := 17;
END_VAR
VAR_OUTPUT NON_RETAIN
    Session : DINT := 14;
END_VAR
    Total := Total + 1;
    Session := Session + 2;
END_FUNCTION_BLOCK

PROGRAM Main
VAR
    Counter : StrokeCounter;
    BeforeTotal AT %QD0 : DINT;
    BeforeSession AT %QD1 : DINT;
    AfterTotal AT %QD2 : DINT;
    AfterSession AT %QD3 : DINT;
END_VAR
    BeforeTotal := Counter.Total;
    BeforeSession := Counter.Session;
    Counter();
    AfterTotal := Counter.Total;
    AfterSession := Counter.Session;
END_PROGRAM

CONFIGURATION C
RESOURCE R ON Cpu
    PROGRAM inst : Main;
END_RESOURCE
END_CONFIGURATION

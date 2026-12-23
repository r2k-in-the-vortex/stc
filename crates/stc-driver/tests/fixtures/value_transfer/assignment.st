TYPE Pair : STRUCT X : DINT; END_STRUCT; END_TYPE
VAR_GLOBAL
    TestResult : DINT;
    G, RefValue, PtrValue : DINT;
    TestGlobal, TestLocal, TestRecord, TestArray, TestReference, TestPointer, TestImage, TestMemory : DINT;
END_VAR
FUNCTION Widen : DINT
VAR_INPUT N : INT; END_VAR
    Widen := N;
END_FUNCTION

PROGRAM Main
VAR
    N : INT := -2;
    L : DINT;
    Rec : Pair;
    Arr : ARRAY[1..2] OF DINT;
    R : REF_TO DINT;
    Image AT %QD0 : DINT;
    Mem AT %MD0 : DINT;
END_VAR
VAR_TEMP P : POINTER TO DINT; END_VAR
    R := REF(RefValue);
    P := ADR(PtrValue);
    TestResult := Widen(N);
    G := 65536;
    G := N;
    TestGlobal := G;
    L := 65536;
    L := N;
    TestLocal := L;
    Rec.X := 65536;
    Rec.X := N;
    TestRecord := Rec.X;
    Arr[1] := 65536;
    Arr[1] := N;
    TestArray := Arr[1];
    R^ := 65536;
    R^ := N;
    TestReference := R^;
    P^ := 65536;
    P^ := N;
    TestPointer := P^;
    Image := 65536;
    Image := N;
    TestImage := Image;
    Mem := 65536;
    Mem := N;
    TestMemory := Mem;
END_PROGRAM

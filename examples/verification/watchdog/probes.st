FUNCTION_BLOCK Accumulate
VAR_INPUT
    Amount : DINT := 7;
    Enabled : BOOL := TRUE;
END_VAR
VAR_OUTPUT
    Total : DINT := 1;
    Active : BOOL;
END_VAR
VAR_TEMP
    Increment : DINT := 1;
END_VAR
    Active := Enabled;
    IF Enabled THEN Total := Total + Amount + Increment; END_IF;
    Increment := 0;
END_FUNCTION_BLOCK

FUNCTION_BLOCK Batch
VAR_INPUT
    Run : BOOL;
    Update : BOOL;
    RepeatCall : BOOL;
    Value : DINT;
END_VAR
VAR_OUTPUT
    Total : DINT := 1;
    Idle : BOOL := TRUE;
END_VAR
VAR
    Counter : Accumulate;
END_VAR
    IF Run THEN
        IF Update THEN
            Counter(Value, TRUE);
        ELSE
            Counter();
        END_IF;
        IF RepeatCall THEN Counter(); END_IF;
        Total := Counter.Total;
        Idle := NOT Counter.Active;
    END_IF;
END_FUNCTION_BLOCK

FUNCTION_BLOCK Station
VAR_INPUT
    Run : BOOL;
    Update : BOOL;
    RepeatCall : BOOL;
    Value : DINT;
END_VAR
VAR_OUTPUT
    Result : DINT;
    Running : BOOL;
END_VAR
VAR
    Work : Batch;
END_VAR
    Work(Value := Value, RepeatCall := RepeatCall, Update := Update, Run := Run,
         Total => Result, NOT Idle => Running);
END_FUNCTION_BLOCK

FUNCTION_BLOCK TrapOrder
VAR_INPUT
    MaxValue : DINT;
    Divisor : DINT;
    DivideFirst : BOOL;
END_VAR
VAR
    Counter : Accumulate;
END_VAR
    IF DivideFirst THEN
        Counter(Enabled := (1 / Divisor > 0), Amount := MaxValue + 1);
    ELSE
        Counter(Amount := MaxValue + 1, Enabled := (1 / Divisor > 0));
    END_IF;
END_FUNCTION_BLOCK

(* Output copies exercise signed and unsigned widening and an independent
   destination constraint. A partial write of INT#-2 would leave 131070. *)
TYPE SampleBand : DINT (0..10); END_TYPE

FUNCTION_BLOCK SampleSource
VAR_INPUT Raw : INT; END_VAR
VAR_OUTPUT
    SignedReading : INT;
    Count : UINT;
    Flags : BYTE;
    Reading : INT;
END_VAR
    SignedReading := -2;
    Count := UINT#65535;
    Flags := BYTE#255;
    Reading := Raw;
END_FUNCTION_BLOCK

FUNCTION_BLOCK SampleReceiver
VAR_INPUT Raw : INT; END_VAR
VAR_OUTPUT
    Wide : DINT := 65536;
    Positive : DINT := -1;
    Mask : WORD;
    Checked : SampleBand := 7;
END_VAR
VAR Source : SampleSource; END_VAR
    Source(Raw := Raw, SignedReading => Wide, Count => Positive,
           Flags => Mask, Reading => Checked);
END_FUNCTION_BLOCK

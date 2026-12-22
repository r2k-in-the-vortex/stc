TYPE
    CylinderMode : (Idle := 0, Extending := 10, Retracting := 20,
                    ExtendAlarm := 30, RetractAlarm := 40);
END_TYPE

FUNCTION_BLOCK Cylinder
VAR_INPUT
    StartExtend, StartRetract : BOOL;
    AtExtended, AtRetracted : BOOL;
    RESET, Cancel : BOOL;
END_VAR
VAR_OUTPUT
    ExtendCmd, RetractCmd : BOOL;
    ExtensionFault, RetractionFault : BOOL;
END_VAR
VAR
    Mode : CylinderMode := Idle;
    Elapsed : DINT := 0;
    PrevExtend, PrevRetract : BOOL;
END_VAR

    IF RESET THEN
        Mode := Idle;
        Elapsed := 0;
    ELSE
        CASE Mode OF
            Idle:
                IF NOT Cancel THEN
                    IF StartExtend AND NOT StartRetract AND NOT PrevExtend AND NOT AtExtended THEN
                        Mode := Extending;
                        Elapsed := 0;
                    ELSIF StartRetract AND NOT StartExtend AND NOT PrevRetract AND NOT AtRetracted THEN
                        Mode := Retracting;
                        Elapsed := 0;
                    END_IF;
                END_IF;
            Extending:
                IF Cancel OR AtExtended THEN
                    Mode := Idle;
                ELSIF Elapsed >= 99 THEN
                    Mode := ExtendAlarm;
                ELSE
                    Elapsed := Elapsed + 1;
                END_IF;
            Retracting:
                IF Cancel OR AtRetracted THEN
                    Mode := Idle;
                ELSIF Elapsed >= 99 THEN
                    Mode := RetractAlarm;
                ELSE
                    Elapsed := Elapsed + 1;
                END_IF;
        END_CASE;
    END_IF;

    PrevExtend := StartExtend;
    PrevRetract := StartRetract;
    ExtendCmd := Mode = Extending;
    RetractCmd := Mode = Retracting;
    ExtensionFault := Mode = ExtendAlarm;
    RetractionFault := Mode = RetractAlarm;
END_FUNCTION_BLOCK

FUNCTION_BLOCK ReversingDrive
VAR_INPUT
    Forward, Reverse, Stop : BOOL;
END_VAR
VAR_OUTPUT
    ForwardCmd, ReverseCmd : BOOL;
END_VAR
    IF Stop OR (Forward AND Reverse) THEN
        ForwardCmd := FALSE;
        ReverseCmd := FALSE;
    ELSIF (Forward AND ReverseCmd) OR (Reverse AND ForwardCmd) THEN
        ForwardCmd := FALSE;
        ReverseCmd := FALSE;
    ELSE
        ForwardCmd := Forward;
        ReverseCmd := Reverse;
    END_IF;
END_FUNCTION_BLOCK

FUNCTION_BLOCK Dispenser
VAR_INPUT
    Dispense : BOOL;
END_VAR
VAR_OUTPUT
    Remaining : DINT := 6;
END_VAR
VAR
    Dose : DINT := 2;
END_VAR
    IF Dispense AND Remaining >= Dose THEN
        Remaining := Remaining - Dose;
    END_IF;
END_FUNCTION_BLOCK

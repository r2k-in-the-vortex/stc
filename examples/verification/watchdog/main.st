FUNCTION_BLOCK Watchdog
VAR_INPUT
    Received : BOOL;
    Sequence : DINT;
END_VAR
VAR_OUTPUT
    Alarm : BOOL := TRUE;
END_VAR
VAR
    Seen : BOOL;
    LastAccepted : DINT;
    Fresh : BOOL;
    MissedOnce : BOOL;
    MissedTwice : BOOL;
END_VAR
    IF Received AND (NOT Seen OR Sequence > LastAccepted) THEN
        LastAccepted := Sequence;
        Seen := TRUE;
        IF Fresh THEN Alarm := FALSE; END_IF;
        Fresh := TRUE;
        MissedOnce := FALSE;
        MissedTwice := FALSE;
    ELSE
        IF MissedTwice THEN Alarm := TRUE; END_IF;
        MissedTwice := MissedOnce;
        MissedOnce := TRUE;
        Fresh := FALSE;
    END_IF;
END_FUNCTION_BLOCK

FUNCTION_BLOCK CommunicationMonitor
VAR_INPUT
    ReceivedA : BOOL;
    SequenceA : DINT;
    ReceivedB : BOOL;
    SequenceB : DINT;
END_VAR
VAR_OUTPUT
    AlarmA : BOOL := TRUE;
    AlarmB : BOOL := TRUE;
END_VAR
VAR
    ChannelA : Watchdog;
    ChannelB : Watchdog;
END_VAR
    ChannelA(Received := ReceivedA, Sequence := SequenceA, Alarm => AlarmA);
    ChannelB(Received := ReceivedB, Sequence := SequenceB, Alarm => AlarmB);
END_FUNCTION_BLOCK

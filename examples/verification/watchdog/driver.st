VAR_GLOBAL
    DeviceReady : BOOL;
END_VAR

FUNCTION_BLOCK CommunicationHandler
VAR_OUTPUT Ready : BOOL; END_VAR
    Ready := DeviceReady;
END_FUNCTION_BLOCK

FUNCTION_BLOCK DriverMonitor
VAR
    Driver : CommunicationHandler;
    Verified : CommunicationMonitor;
END_VAR
    Driver();
    Verified(ReceivedA := Driver.Ready);
END_FUNCTION_BLOCK

FUNCTION_BLOCK Supervisory
VAR Monitor : DriverMonitor; END_VAR
    Monitor();
END_FUNCTION_BLOCK

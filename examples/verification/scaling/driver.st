(* Keep the unverified device boundary outside the scaler. *)
VAR_GLOBAL
    sample : DINT;
    scaled : DINT;
END_VAR

FUNCTION ReadDriver : DINT
    ReadDriver := sample;
END_FUNCTION

FUNCTION Monitor : DINT
    Monitor := ReadDriver();
END_FUNCTION

PROGRAM Main
    scaled := Scale(Monitor());
END_PROGRAM

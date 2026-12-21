(* Delaying the widening until after multiplication overflows at count 7. *)
FUNCTION NarrowProduct : DINT
VAR_INPUT counts : UINT; END_VAR
    NarrowProduct := UDINT_TO_DINT(UINT_TO_UDINT(counts * UINT#10000) / UDINT#4095);
END_FUNCTION

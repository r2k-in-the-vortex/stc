//! Standalone extraction boundary for the elementary integer rule (D-306).
//! Keep the classifier independent of the HIR arena and of particular values.

/// Result of an assignability query.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Conversion {
    /// No cast node needed (including a subrange used as its base).
    Exact,
    /// An implicit conversion is allowed.
    Implicit,
    /// Only an explicit conversion is allowed.
    Explicit,
    /// No conversion exists.
    No,
}

/// Every value of the source must fit, irrespective of this operand.
pub(crate) fn classify(
    src_width: u8,
    src_signed: bool,
    dst_width: u8,
    dst_signed: bool,
) -> Conversion {
    if dst_width == 0 || src_width == 0 {
        Conversion::No
    } else if dst_width == src_width && dst_signed == src_signed {
        Conversion::Exact
    } else if dst_width > src_width && (dst_signed || !src_signed) {
        Conversion::Implicit
    } else {
        Conversion::Explicit
    }
}

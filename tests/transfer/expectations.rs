//! Independent D-064/D-300 oracle. Source rows, destination columns.
//! No compiler imports. I = implicit including identity, E = explicit only,
//! - = no value conversion. Vertical spacing separates type families.
pub const TYPES: [&str; 29] = [
    "SINT",
    "INT",
    "DINT",
    "LINT",
    "USINT",
    "UINT",
    "UDINT",
    "ULINT",
    "BYTE",
    "WORD",
    "DWORD",
    "LWORD",
    "BOOL",
    "REAL",
    "LREAL",
    "TIME",
    "LTIME",
    "DATE",
    "LDATE",
    "TOD",
    "LTOD",
    "DT",
    "LDT",
    "CHAR",
    "WCHAR",
    "UCHAR",
    "STRING[8]",
    "WSTRING[8]",
    "USTRING[8]",
];

const ROWS: [&str; 29] = [
    "IIIIEEEE EEEE E II -- ------ --- ---",
    "EIIIEEEE EEEE E II -- ------ --- ---",
    "EEIIEEEE EEEE E II -- ------ --- ---",
    "EEEIEEEE EEEE E II -- ------ --- ---",
    "EIIIIIII EEEE E II -- ------ --- ---",
    "EEIIEIII EEEE E II -- ------ --- ---",
    "EEEIEEII EEEE E II -- ------ --- ---",
    "EEEEEEEI EEEE E II -- ------ --- ---",
    "EEEEEEEE IIII E -- -- ------ --- ---",
    "EEEEEEEE EIII E -- -- ------ --- ---",
    "EEEEEEEE EEII E -- -- ------ --- ---",
    "EEEEEEEE EEEI E -- -- ------ --- ---",
    "EEEEEEEE EEEE I -- -- ------ --- ---",
    "EEEEEEEE ---- - II -- ------ --- ---",
    "EEEEEEEE ---- - EI -- ------ --- ---",
    "-------- ---- - -- II ------ --- ---",
    "-------- ---- - -- EI ------ --- ---",
    "-------- ---- - -- -- IIEEEE --- ---",
    "-------- ---- - -- -- EIEEEE --- ---",
    "-------- ---- - -- -- EEIIEE --- ---",
    "-------- ---- - -- -- EEEIEE --- ---",
    "-------- ---- - -- -- EEEEII --- ---",
    "-------- ---- - -- -- EEEEEI --- ---",
    "-------- ---- - -- -- ------ IEE ---",
    "-------- ---- - -- -- ------ EIE ---",
    "-------- ---- - -- -- ------ EEI ---",
    "-------- ---- - -- -- ------ --- IEE",
    "-------- ---- - -- -- ------ --- EIE",
    "-------- ---- - -- -- ------ --- EEI",
];

pub fn pairs() -> impl Iterator<Item = (&'static str, &'static str, u8)> {
    TYPES.into_iter().zip(ROWS).flat_map(|(src, row)| {
        let cells = row.bytes().filter(|&b| b != b' ');
        assert_eq!(cells.clone().count(), TYPES.len());
        TYPES.into_iter().zip(cells).map(move |(dst, mode)| {
            assert!(matches!(mode, b'I' | b'E' | b'-'));
            (src, dst, mode)
        })
    })
}

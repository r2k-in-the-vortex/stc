//! Typed view of a profile device's PDO channel exposure
//! (IO-Routing-and-Backends §2.2, D-273).
//!
//! The profile parser keeps a device's `syncs` and `pdo-channels` as opaque
//! TOML so they reach runtime metadata unchanged. The compiler needs one more
//! shape: each declared channel's entry, bit and slice width, plus the
//! direction of the sync that owns the entry. [`pdo_channel_exposures`]
//! returns exactly that for a parsed profile device.
//!
//! The parser already rejects a malformed tree, an undeclared entry and a
//! slice that does not fit its entry, so this view is total: an association
//! that cannot be resolved is simply absent.

use crate::model::ConfigValue;

/// One `[[device.<name>.pdo-channels]]` exposure.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PdoChannelExposure {
    /// Channel name, as declared in `stc.toml`.
    pub name: String,
    /// Index of the referenced PDO entry.
    pub entry_index: u32,
    /// Subindex of the referenced PDO entry.
    pub entry_subindex: u8,
    /// Start bit inside the entry.
    pub bit: u32,
    /// Width of the referenced entry in bits.
    pub entry_bits: u32,
    /// Slice width declared by the profile, when it narrows the entry.
    pub width: Option<u32>,
    /// Direction of the sync that declares the entry's PDO.
    pub direction: Option<&'static str>,
}

/// Returns the PDO channel exposure declared by one profile device.
///
/// The result keeps the profile's declaration order. A device without a
/// `pdo-channels` table has no exposures.
#[must_use]
pub fn pdo_channel_exposures(config: &ConfigValue) -> Vec<PdoChannelExposure> {
    let ConfigValue::Table(device) = config else {
        return Vec::new();
    };
    let mut entries = std::collections::BTreeMap::new();
    visit_entries(device, |index, subindex, bits, direction| {
        entries.insert((index, subindex), (bits, direction));
    });
    let Some(ConfigValue::Array(channels)) = device.get("pdo-channels") else {
        return Vec::new();
    };
    let mut exposures = Vec::with_capacity(channels.len());
    for channel in channels {
        let ConfigValue::Table(channel) = channel else {
            continue;
        };
        let Some(name) = channel.get("name").and_then(config_str) else {
            continue;
        };
        let Some(ConfigValue::Table(entry)) = channel.get("entry") else {
            continue;
        };
        let (Some(index), Some(subindex)) = (
            entry.get("index").and_then(config_index),
            entry.get("subindex").and_then(config_index),
        ) else {
            continue;
        };
        let Ok(subindex) = u8::try_from(subindex) else {
            continue;
        };
        let Some(bit) = channel.get("bit").and_then(config_index) else {
            continue;
        };
        let width = channel.get("width").and_then(config_index);
        let declared = entries.get(&(index, subindex));
        exposures.push(PdoChannelExposure {
            name: name.to_owned(),
            entry_index: index,
            entry_subindex: subindex,
            bit,
            entry_bits: declared.map_or(0, |(bits, _)| *bits),
            width,
            direction: declared.and_then(|(_, direction)| *direction),
        });
    }
    exposures
}

/// All mapped entries, including padding and entries without exposed channels.
/// Each tuple is (object index, subindex, width in bits).
#[must_use]
pub fn pdo_entry_widths(config: &ConfigValue) -> Vec<(u32, u8, u32)> {
    let mut widths = Vec::new();
    if let ConfigValue::Table(device) = config {
        visit_entries(device, |index, subindex, bits, _| {
            widths.push((index, subindex, bits));
        });
    }
    widths
}

fn visit_entries(
    device: &std::collections::BTreeMap<String, ConfigValue>,
    mut visit: impl FnMut(u32, u8, u32, Option<&'static str>),
) {
    let Some(ConfigValue::Array(syncs)) = device.get("syncs") else {
        return;
    };
    for sync in syncs {
        let ConfigValue::Table(sync) = sync else {
            continue;
        };
        let direction = match sync.get("direction").and_then(config_str) {
            Some("input") => Some("input"),
            Some("output") => Some("output"),
            _ => None,
        };
        let Some(ConfigValue::Array(pdos)) = sync.get("pdos") else {
            continue;
        };
        for pdo in pdos {
            let ConfigValue::Table(pdo) = pdo else {
                continue;
            };
            let Some(ConfigValue::Array(items)) = pdo.get("entries") else {
                continue;
            };
            for entry in items {
                let ConfigValue::Table(entry) = entry else {
                    continue;
                };
                let (Some(index), Some(subindex), Some(bits)) = (
                    entry.get("index").and_then(config_index),
                    entry.get("subindex").and_then(config_index),
                    entry.get("bits").and_then(config_index),
                ) else {
                    continue;
                };
                let Ok(subindex) = u8::try_from(subindex) else {
                    continue;
                };
                visit(index, subindex, bits, direction);
            }
        }
    }
}

fn config_str(value: &ConfigValue) -> Option<&str> {
    match value {
        ConfigValue::String(text) => Some(text),
        _ => None,
    }
}

/// Parses an integer or hexadecimal identity string.
fn config_index(value: &ConfigValue) -> Option<u32> {
    match value {
        ConfigValue::Integer(number) => u32::try_from(*number).ok(),
        ConfigValue::String(text) => {
            let text = text.trim();
            let (digits, radix) = match text.strip_prefix("0x").or_else(|| text.strip_prefix("0X"))
            {
                Some(digits) => (digits, 16),
                None => (text, 10),
            };
            if digits.is_empty() {
                return None;
            }
            u32::from_str_radix(digits, radix).ok()
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table(pairs: impl IntoIterator<Item = (&'static str, ConfigValue)>) -> ConfigValue {
        ConfigValue::Table(
            pairs
                .into_iter()
                .map(|(key, value)| (key.to_owned(), value))
                .collect(),
        )
    }

    fn profile_device() -> ConfigValue {
        let entry = table([
            ("index", ConfigValue::String("0x3001".into())),
            ("subindex", ConfigValue::Integer(1)),
            ("bits", ConfigValue::Integer(8)),
        ]);
        let pdo = table([(
            "entries",
            ConfigValue::Array(vec![
                entry,
                table([
                    ("index", ConfigValue::Integer(0x3001)),
                    ("subindex", ConfigValue::Integer(2)),
                    ("bits", ConfigValue::Integer(16)),
                ]),
            ]),
        )]);
        let input_sync = table([
            ("index", ConfigValue::Integer(2)),
            ("direction", ConfigValue::String("input".into())),
            ("pdos", ConfigValue::Array(vec![pdo])),
        ]);
        let channel = |name: &str, subindex: i64, bit: i64, width: Option<i64>| {
            let mut pairs = vec![
                ("name", ConfigValue::String(name.into())),
                (
                    "entry",
                    table([
                        ("index", ConfigValue::String("0x3001".into())),
                        ("subindex", ConfigValue::Integer(subindex)),
                    ]),
                ),
                ("bit", ConfigValue::Integer(bit)),
            ];
            if let Some(width) = width {
                pairs.push(("width", ConfigValue::Integer(width)));
            }
            table(pairs)
        };
        table([
            ("syncs", ConfigValue::Array(vec![input_sync])),
            (
                "pdo-channels",
                ConfigValue::Array(vec![
                    channel("IN0", 1, 0, None),
                    channel("IN8", 2, 0, Some(8)),
                ]),
            ),
        ])
    }

    #[test]
    fn exposures_carry_entry_bit_width_and_direction() {
        let exposures = pdo_channel_exposures(&profile_device());
        assert_eq!(exposures.len(), 2);
        assert_eq!(exposures[0].name, "IN0");
        assert_eq!(exposures[0].entry_index, 0x3001);
        assert_eq!(exposures[0].entry_subindex, 1);
        assert_eq!(exposures[0].entry_bits, 8);
        assert_eq!(exposures[0].width, None);
        assert_eq!(exposures[0].direction, Some("input"));
        assert_eq!(exposures[1].entry_subindex, 2);
        assert_eq!(exposures[1].entry_bits, 16);
        assert_eq!(exposures[1].width, Some(8));
    }

    #[test]
    fn a_device_without_a_pdo_channel_table_has_no_exposures() {
        assert!(pdo_channel_exposures(&ConfigValue::Table(Default::default())).is_empty());
        assert!(pdo_channel_exposures(&ConfigValue::Integer(1)).is_empty());
    }
}

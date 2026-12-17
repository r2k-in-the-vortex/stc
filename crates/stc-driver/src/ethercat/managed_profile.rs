//! Refresh generated EtherCAT tables without reserializing the rest of the machine.
use stc_manifest::{Profile, parse_profile, pdo_channel_exposures};
use stc_runtime::ethercat::{config::EngineeringConfiguration, projection::ProfileProjection};
use stc_span::FileId;
use std::{
    collections::{BTreeMap, BTreeSet},
    ops::Range,
    path::Path,
};

const BEGIN: &str = "# stc:ethercat:v1 sha256=";
const END: &str = "# stc:end-ethercat";

fn digest(body: &str) -> String {
    stc_got::Digest32::from_bytes(stc_got::sha256::sha256(body.as_bytes())).to_hex()
}
fn block(body: &str) -> String {
    format!("{BEGIN}{}\n{body}{END}\n", digest(body))
}

fn parse(text: &str) -> Result<Profile, String> {
    parse_profile(text, FileId::new(0)).map_err(|e| e[0].message.clone())
}

/// Hash the entire generated table, including nested arrays and comments.
/// Only replace a range that represents exactly one complete parsed device.
fn owned(text: &str, profile: &Profile) -> BTreeMap<String, Range<usize>> {
    let mut ranges = BTreeMap::new();
    let mut start = None;
    let mut offset = 0;
    for line in text.split_inclusive('\n') {
        let current = offset;
        offset += line.len();
        let line = line.trim_end_matches(['\r', '\n']);
        if let Some(hash) = line.strip_prefix(BEGIN) {
            start = Some((current, offset, hash));
        } else if line == END
            && let Some((from, body_start, hash)) = start.take()
        {
            let body = &text[body_start..current];
            if digest(&body.replace("\r\n", "\n")) != hash {
                continue;
            }
            if let Ok(section) = parse(body)
                && section.routes.is_empty()
                && let [device] = section.devices.as_slice()
                && profile
                    .devices
                    .iter()
                    .any(|d| d.name == device.name && d.config == device.config)
            {
                ranges.insert(device.name.clone(), from..offset);
            }
        }
    }
    ranges
}

// Pre-marker profiles have no provenance. Permit only additive channel expansion
// when removing the new channels reproduces the whole original byte for byte.
fn legacy_expansion(text: &str, profile: &Profile, desired: &ProfileProjection) -> bool {
    if text.contains(BEGIN) || profile.devices.len() != desired.devices.len() {
        return false;
    }
    let mut previous = desired.clone();
    let mut added = false;
    for d in &mut previous.devices {
        let Some(old) = profile.devices.iter().find(|p| p.name == d.name) else {
            return false;
        };
        let names: BTreeSet<_> = pdo_channel_exposures(&old.config)
            .into_iter()
            .map(|c| c.name)
            .collect();
        if names.is_empty() {
            return false;
        }
        let n = d.channels.len();
        d.channels.retain(|c| names.contains(&c.name));
        added |= n > d.channels.len();
    }
    added && previous.to_text() == text.replace("\r\n", "\n")
}

fn blocks(projection: &ProfileProjection) -> Vec<(String, String)> {
    projection
        .devices
        .iter()
        .map(|device| {
            let body = ProfileProjection {
                master: projection.master,
                devices: vec![device.clone()],
            }
            .to_text();
            (device.name.clone(), block(&body))
        })
        .collect()
}

pub(super) fn render(projection: &ProfileProjection) -> String {
    blocks(projection)
        .into_iter()
        .map(|(_, body)| body)
        .collect()
}

pub(crate) fn merge(
    original: &str,
    configuration: &EngineeringConfiguration,
    projection: &ProfileProjection,
) -> Result<String, String> {
    if original.trim().is_empty() {
        return Ok(format!("{original}{}", render(projection)));
    }
    let profile = parse(original)?;
    let differences =
        super::projection_differences(configuration, &profile).map_err(|e| e.message())?;
    if differences.is_empty() {
        return Ok(original.into());
    }
    let mut owned = owned(original, &profile);
    let legacy = legacy_expansion(original, &profile, projection);
    let mut updated = if legacy {
        String::new()
    } else {
        original.to_owned()
    };
    let mut edits = Vec::new();
    let mut append = Vec::new();
    for (name, body) in blocks(projection) {
        if legacy || !profile.devices.iter().any(|d| d.name == name) {
            append.push(body);
        } else if let Some(diff) = differences.iter().find(|d| d.device == name) {
            let Some(range) = owned.remove(&name) else {
                return Err(format!(
                    "{}.{} conflicts with engineering and the device table was edited or has no verified generation record. Project to a new file with `stc ethercat config project --config <file> --out <new-file>` and review the differences.",
                    name, diff.field
                ));
            };
            edits.push((range, body));
        }
    }
    edits.sort_by_key(|(range, _)| range.start);
    for (range, body) in edits.into_iter().rev() {
        updated.replace_range(range, &body)
    }
    for body in append {
        if !updated.is_empty() && !updated.ends_with('\n') {
            updated.push('\n')
        }
        updated.push_str(&body);
    }
    let result = parse(&updated)?;
    if let Some(d) = super::projection_differences(configuration, &result)
        .map_err(|e| e.message())?
        .first()
    {
        return Err(format!(
            "{}.{} still conflicts with engineering after projection",
            d.device, d.field
        ));
    }
    Ok(updated)
}

pub(super) fn write(
    path: &Path,
    configuration: &EngineeringConfiguration,
    projection: &ProfileProjection,
) -> Result<(), String> {
    let original = match std::fs::read_to_string(path) {
        Ok(s) => s,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(e.to_string()),
    };
    // Explicitly projecting an identical legacy file can record its provenance
    // without changing any table. Never adopt hand-formatted or mixed files.
    let updated = if !original.is_empty() && original.replace("\r\n", "\n") == projection.to_text()
    {
        render(projection)
    } else {
        merge(&original, configuration, projection)?
    };
    if original != updated || !path.exists() {
        crate::io_commands::save(path, &updated)?;
    }
    Ok(())
}

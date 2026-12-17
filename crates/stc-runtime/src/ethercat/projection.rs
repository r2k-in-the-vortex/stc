//! Compiler-facing projection of the selected mode (D-263, D-275, D-276).
//!
//! The engineering configuration is the authoring source. The machine profile
//! carries the selected mode's effective PDO tree, channel exposure, startup
//! plan and DC choice for the compiler; it is a projection, never a second
//! authoring source. [`ProfileProjection`] builds that projection from the
//! persisted configuration, renders a deterministic document for review and
//! offers a normalized value tree that the cross-check compares against a
//! parsed machine profile.

use std::collections::BTreeMap;

use stc_got::json::Json;

use super::config::{
    DcChoice, DcTiming, DeviceModeSet, EngineeringConfiguration, StartupAction, StartupOperation,
    StartupState, StartupVerification,
};
use super::diagnostics::EngineeringDiagnostic;
use super::esi::model::PdoDirection;
use super::pdo::EntryKey;
use super::topology::DeviceIdentity;

/// One sync manager of the projected PDO tree.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProjectedSync {
    /// Sync-manager index.
    pub index: u8,
    /// PLC-facing direction (`output` for RxPDO, `input` for TxPDO).
    pub direction: PdoDirection,
    /// Selected PDOs assigned to this sync manager, in authoring order.
    pub pdos: Vec<ProjectedPdo>,
}

/// One selected PDO of the projected tree.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProjectedPdo {
    /// PDO index.
    pub index: u16,
    /// Effective entries after the declared-entry remap, in authoring order.
    pub entries: Vec<ProjectedEntry>,
}

/// One effective PDO entry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProjectedEntry {
    /// Object index.
    pub index: u16,
    /// Object subindex.
    pub subindex: u8,
    /// Entry width in bits.
    pub bits: u16,
}

/// One exposed channel of the projected device.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProjectedChannel {
    /// Engineer-authored channel name.
    pub name: String,
    /// Effective entry the channel reads or writes.
    pub entry: EntryKey,
    /// Start bit inside the entry.
    pub bit: u32,
    /// Channel width in bits.
    pub width: u32,
    /// PLC-facing direction.
    pub direction: PdoDirection,
}

/// One projected device.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProjectedDevice {
    /// Logical device name.
    pub name: String,
    /// Machine slot.
    pub position: u16,
    /// Exact identity.
    pub identity: DeviceIdentity,
    /// Optional serial instance check.
    pub serial: Option<u32>,
    /// Optional alias instance check.
    pub alias: Option<u16>,
    /// Explicit selected mode name.
    pub mode: String,
    /// Effective PDO tree.
    pub syncs: Vec<ProjectedSync>,
    /// Effective channel exposure.
    pub channels: Vec<ProjectedChannel>,
    /// Explicit DC choice; `None` is free-run.
    pub dc: Option<DcTiming>,
    /// Ordered startup plan.
    pub startup: Vec<StartupOperation>,
}

/// The compiler-facing projection of one managed master.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProfileProjection {
    /// Managed master index.
    pub master: u16,
    /// Projected devices in configuration order.
    pub devices: Vec<ProjectedDevice>,
}

impl ProfileProjection {
    /// Projects the selected mode of every configured device.
    ///
    /// # Errors
    ///
    /// Returns the mode-selection diagnostic when a device has no explicit,
    /// resolvable selection; nothing is projected from an implicit default.
    pub fn from_configuration(
        configuration: &EngineeringConfiguration,
    ) -> Result<Self, EngineeringDiagnostic> {
        let mut devices = Vec::with_capacity(configuration.devices.len());
        for device in &configuration.devices {
            devices.push(project_device(device)?);
        }
        Ok(Self {
            master: configuration.master,
            devices,
        })
    }

    /// Structured projection, keyed by device name.
    ///
    /// Shapes match the machine profile schema so a cross-check compares like
    /// with like: identities are integers, sync direction is the PLC-facing
    /// spelling and absent optional checks are `null`.
    #[must_use]
    pub fn to_json(&self) -> Json {
        let mut tables = BTreeMap::new();
        for device in &self.devices {
            tables.insert(device.name.clone(), device.to_json(self.master));
        }
        Json::object([
            ("master".into(), Json::unsigned(u64::from(self.master))),
            ("device".into(), Json::Object(tables)),
        ])
    }

    /// Deterministic profile document text.
    ///
    /// The emitted keys are the profile keys the compiler consumes. The
    /// document is not a second authoring source: editing it does not change
    /// the engineering configuration.
    #[must_use]
    pub fn to_text(&self) -> String {
        let mut text = String::new();
        for device in &self.devices {
            device.write_toml(self.master, &mut text);
        }
        text
    }
}

fn project_device(device: &DeviceModeSet) -> Result<ProjectedDevice, EngineeringDiagnostic> {
    let mode = device.selected_mode()?;
    super::config::validate_startup(&mode.startup, device.position, &device.name)?;
    if let Some(objects) = device.esi.as_ref().and_then(|e| e.objects.as_deref()) {
        for op in &mode.startup {
            op.check_object(objects, &device.name, device.position)?;
        }
    }
    let mut groups: BTreeMap<(u8, PdoDirection), Vec<ProjectedPdo>> = BTreeMap::new();
    for pdo in &mode.pdos.pdos {
        groups
            .entry((pdo.sm, pdo.direction))
            .or_default()
            .push(ProjectedPdo {
                index: pdo.index,
                entries: pdo
                    .entries
                    .iter()
                    .map(|entry| ProjectedEntry {
                        index: entry.index,
                        subindex: entry.subindex,
                        bits: entry.bit_len,
                    })
                    .collect(),
            });
    }
    let syncs = groups
        .into_iter()
        .map(|((index, direction), pdos)| ProjectedSync {
            index,
            direction,
            pdos,
        })
        .collect();
    Ok(ProjectedDevice {
        name: device.name.clone(),
        position: device.position,
        identity: device.identity,
        serial: device.serial,
        alias: device.alias,
        mode: mode.name.clone(),
        syncs,
        channels: mode
            .channels
            .iter()
            .map(|channel| ProjectedChannel {
                name: channel.name.clone(),
                entry: channel.entry,
                bit: channel.bit,
                width: channel.width,
                direction: channel.direction,
            })
            .collect(),
        dc: match &mode.dc {
            DcChoice::FreeRun => None,
            DcChoice::OpMode(timing) => Some(timing.clone()),
        },
        startup: mode.startup.clone(),
    })
}

impl ProjectedDevice {
    fn to_json(&self, master: u16) -> Json {
        Json::object([
            ("master".into(), Json::unsigned(u64::from(master))),
            ("position".into(), Json::unsigned(u64::from(self.position))),
            (
                "vendor".into(),
                Json::unsigned(u64::from(self.identity.vendor_id)),
            ),
            (
                "product".into(),
                Json::unsigned(u64::from(self.identity.product_code)),
            ),
            (
                "revision".into(),
                Json::unsigned(u64::from(self.identity.revision)),
            ),
            (
                "serial".into(),
                Json::optional(self.serial.map(|value| Json::unsigned(u64::from(value)))),
            ),
            (
                "alias".into(),
                Json::optional(self.alias.map(|value| Json::unsigned(u64::from(value)))),
            ),
            ("mode".into(), Json::string(self.mode.as_str())),
            (
                "syncs".into(),
                Json::Array(
                    self.syncs
                        .iter()
                        .map(|sync| {
                            Json::object([
                                ("index".into(), Json::unsigned(u64::from(sync.index))),
                                (
                                    "direction".into(),
                                    Json::string(sync.direction.channel_direction()),
                                ),
                                (
                                    "pdos".into(),
                                    Json::Array(
                                        sync.pdos
                                            .iter()
                                            .map(|pdo| {
                                                Json::object([
                                                    (
                                                        "index".into(),
                                                        Json::unsigned(u64::from(pdo.index)),
                                                    ),
                                                    (
                                                        "entries".into(),
                                                        Json::Array(
                                                            pdo.entries
                                                                .iter()
                                                                .map(|entry| {
                                                                    Json::object([
                                                                        (
                                                                            "index".into(),
                                                                            Json::unsigned(
                                                                                u64::from(
                                                                                    entry.index,
                                                                                ),
                                                                            ),
                                                                        ),
                                                                        (
                                                                            "subindex".into(),
                                                                            Json::unsigned(
                                                                                u64::from(
                                                                                    entry.subindex,
                                                                                ),
                                                                            ),
                                                                        ),
                                                                        (
                                                                            "bits".into(),
                                                                            Json::unsigned(
                                                                                u64::from(
                                                                                    entry.bits,
                                                                                ),
                                                                            ),
                                                                        ),
                                                                    ])
                                                                })
                                                                .collect(),
                                                        ),
                                                    ),
                                                ])
                                            })
                                            .collect(),
                                    ),
                                ),
                            ])
                        })
                        .collect(),
                ),
            ),
            (
                "pdo-channels".into(),
                Json::Array(
                    self.channels
                        .iter()
                        .map(|channel| {
                            Json::object([
                                ("name".into(), Json::string(channel.name.as_str())),
                                (
                                    "entry".into(),
                                    Json::object([
                                        (
                                            "index".into(),
                                            Json::unsigned(u64::from(channel.entry.index)),
                                        ),
                                        (
                                            "subindex".into(),
                                            Json::unsigned(u64::from(channel.entry.subindex)),
                                        ),
                                    ]),
                                ),
                                ("bit".into(), Json::unsigned(u64::from(channel.bit))),
                                ("width".into(), Json::unsigned(u64::from(channel.width))),
                            ])
                        })
                        .collect(),
                ),
            ),
            ("dc".into(), Json::optional(self.dc.as_ref().map(dc_json))),
            (
                "startup".into(),
                Json::Array(self.startup.iter().map(startup_json).collect()),
            ),
        ])
    }

    fn write_toml(&self, master: u16, text: &mut String) {
        let table = format!("device.{}", toml_key(&self.name));
        text.push_str(&format!("[{table}]\n"));
        text.push_str(&format!("master = {master}\n"));
        text.push_str(&format!("position = {}\n", self.position));
        text.push_str(&format!("vendor = \"0x{:08x}\"\n", self.identity.vendor_id));
        text.push_str(&format!(
            "product = \"0x{:08x}\"\n",
            self.identity.product_code
        ));
        text.push_str(&format!(
            "revision = \"0x{:08x}\"\n",
            self.identity.revision
        ));
        if let Some(alias) = self.alias {
            text.push_str(&format!("alias = {alias}\n"));
        }
        if let Some(serial) = self.serial {
            text.push_str(&format!("serial = {serial}\n"));
        }
        text.push_str(&format!("mode = {}\n", toml_string(&self.mode)));
        for sync in &self.syncs {
            text.push_str(&format!("\n[[{table}.syncs]]\n"));
            text.push_str(&format!("index = {}\n", sync.index));
            text.push_str(&format!(
                "direction = \"{}\"\n",
                sync.direction.channel_direction()
            ));
            text.push_str("watchdog = \"enable\"\n");
            for pdo in &sync.pdos {
                text.push_str(&format!("\n[[{table}.syncs.pdos]]\n"));
                text.push_str(&format!("index = \"0x{:04x}\"\n", pdo.index));
                for entry in &pdo.entries {
                    text.push_str(&format!("\n[[{table}.syncs.pdos.entries]]\n"));
                    text.push_str(&format!("index = \"0x{:04x}\"\n", entry.index));
                    text.push_str(&format!("subindex = {}\n", entry.subindex));
                    text.push_str(&format!("bits = {}\n", entry.bits));
                }
            }
        }
        for channel in &self.channels {
            text.push_str(&format!("\n[[{table}.pdo-channels]]\n"));
            text.push_str(&format!("name = {}\n", toml_string(&channel.name)));
            text.push_str(&format!(
                "entry = {{ index = \"0x{:04x}\", subindex = {} }}\n",
                channel.entry.index, channel.entry.subindex
            ));
            text.push_str(&format!("bit = {}\n", channel.bit));
            text.push_str(&format!("width = {}\n", channel.width));
        }
        if let Some(dc) = &self.dc {
            text.push_str(&format!("\n[{table}.dc]\n"));
            text.push_str(&format!("assign-activate = {}\n", dc.assign_activate));
            text.push_str(&format!("sync0-cycle = {}\n", dc.sync0_cycle));
            text.push_str(&format!("sync0-shift = {}\n", dc.sync0_shift));
            if let Some(cycle) = dc.sync1_cycle {
                text.push_str(&format!("sync1-cycle = {cycle}\n"));
            }
            if let Some(shift) = dc.sync1_shift {
                text.push_str(&format!("sync1-shift = {shift}\n"));
            }
        }
        for operation in &self.startup {
            text.push_str(&format!("\n[[{table}.startup]]\n"));
            text.push_str(&format!("id = {}\n", toml_string(&operation.id)));
            text.push_str(&format!("action = \"{}\"\n", action_str(operation.action)));
            text.push_str(&format!("index = \"0x{:04x}\"\n", operation.index));
            text.push_str(&format!("subindex = {}\n", operation.subindex));
            text.push_str(&format!("type = \"{}\"\n", operation.value.type_name()));
            text.push_str(&format!(
                "value = {}\n",
                toml_string(&operation.value.profile_text())
            ));
            text.push_str(&format!("width = {}\n", operation.width));
            text.push_str(&format!("state = \"{}\"\n", state_str(operation.state)));
            text.push_str(&format!(
                "verify = \"{}\"\n",
                verification_str(operation.verify)
            ));
            text.push_str(&format!("timeout-ms = {}\n", operation.timeout_ms));
        }
    }
}

fn dc_json(timing: &DcTiming) -> Json {
    Json::object([
        (
            "assign-activate".into(),
            Json::unsigned(u64::from(timing.assign_activate)),
        ),
        ("sync0-cycle".into(), Json::unsigned(timing.sync0_cycle)),
        (
            "sync0-shift".into(),
            Json::signed(i64::from(timing.sync0_shift)),
        ),
        (
            "sync1-cycle".into(),
            Json::optional(timing.sync1_cycle.map(Json::unsigned)),
        ),
        (
            "sync1-shift".into(),
            Json::optional(
                timing
                    .sync1_shift
                    .map(|value| Json::signed(i64::from(value))),
            ),
        ),
    ])
}

fn startup_json(operation: &StartupOperation) -> Json {
    Json::object([
        ("id".into(), Json::string(operation.id.as_str())),
        ("action".into(), Json::string(action_str(operation.action))),
        ("index".into(), Json::unsigned(u64::from(operation.index))),
        (
            "subindex".into(),
            Json::unsigned(u64::from(operation.subindex)),
        ),
        ("type".into(), Json::string(operation.value.type_name())),
        ("value".into(), Json::string(operation.value.profile_text())),
        ("width".into(), Json::unsigned(u64::from(operation.width))),
        ("state".into(), Json::string(state_str(operation.state))),
        (
            "verify".into(),
            Json::string(verification_str(operation.verify)),
        ),
        (
            "timeout-ms".into(),
            Json::unsigned(u64::from(operation.timeout_ms)),
        ),
    ])
}

fn action_str(action: StartupAction) -> &'static str {
    match action {
        StartupAction::Write => "write",
        StartupAction::Verify => "verify",
    }
}

fn state_str(state: StartupState) -> &'static str {
    match state {
        StartupState::PreOp => "preop",
        StartupState::SafeOp => "safeop",
    }
}

fn verification_str(verification: StartupVerification) -> &'static str {
    match verification {
        StartupVerification::None => "none",
        StartupVerification::BestEffort => "best-effort",
        StartupVerification::Required => "required",
    }
}

/// Renders a TOML dotted key component, quoting it when necessary.
fn toml_key(key: &str) -> String {
    if !key.is_empty()
        && key.chars().all(|character| {
            character.is_ascii_alphanumeric() || character == '_' || character == '-'
        })
    {
        key.to_owned()
    } else {
        toml_string(key)
    }
}

fn toml_string(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for character in text.chars() {
        match character {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            control if control.is_control() => {
                out.push_str(&format!("\\u{:04x}", u32::from(control)));
            }
            other => out.push(other),
        }
    }
    out.push('"');
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ethercat::config::SdoValue;

    #[test]
    fn toml_scalars_escape_the_document() {
        assert_eq!(toml_string("plain"), "\"plain\"");
        assert_eq!(toml_string("a\"b\\c"), "\"a\\\"b\\\\c\"");
        assert_eq!(toml_key("diewu"), "diewu");
        assert_eq!(toml_key("drive 1"), "\"drive 1\"");
        assert_eq!(SdoValue::float32(1.5).profile_text(), "1.5");
        assert_eq!(SdoValue::float64(-0.25).profile_text(), "-0.25");
        assert_eq!(SdoValue::Bytes(vec![0x01, 0x02]).profile_text(), "0x0102");
    }
}

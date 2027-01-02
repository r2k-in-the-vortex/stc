//! Policy-free desired-vs-observed configuration comparison (D-278).
//!
//! `config diff` compares the persisted desired configuration with a recorded
//! observation and reports `match`, `different`, `unverified` or `not
//! applicable` per field. It never rewrites identity, topology or the desired
//! values: capture is a separate explicit action ([`capture_startup_values`]).
//!
//! An observation is a JSON document (`stc-ethercat-observed/1`) so a bus can
//! be inspected offline, exactly like the topology observation. Live PDO
//! read-back is optional in it: a missing record is `unverified`, never a
//! match.

use std::collections::{BTreeMap, BTreeSet};

use stc_got::json::{self, Json};

use super::config::{
    EngineeringConfiguration, SdoValue, StartupAction, StartupState, StartupVerification,
};
use super::diagnostics::{EngineeringDiagnostic, codes};
use super::pdo::{LiveEntry, LivePdoAssignment, LivePdoMapping, LivePdoState, PdoSelection};
use super::topology::CheckResult;

/// Format version of the observed configuration document.
pub const OBSERVED_FORMAT: u32 = 1;

/// Protocol name of the observed configuration document.
pub const OBSERVED_PROTOCOL: &str = "stc-ethercat-observed/1";

/// The observed distributed-clock facts of one device.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ObservedDc {
    /// Applied `AssignActivate` word.
    pub assign_activate: u32,
    /// Effective Sync0 cycle in nanoseconds.
    pub sync0_cycle: u64,
    /// Sync0 shift in nanoseconds.
    pub sync0_shift: i32,
    /// Effective Sync1 cycle in nanoseconds, when active.
    pub sync1_cycle: Option<u64>,
    /// Sync1 shift in nanoseconds, when active.
    pub sync1_shift: Option<i32>,
}

/// The observed facts of one device.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct ObservedDevice {
    /// Machine slot the facts were read at.
    pub position: u16,
    /// Vendor id, when identity could be read.
    pub vendor_id: Option<u32>,
    /// Product code, when identity could be read.
    pub product_code: Option<u32>,
    /// Revision, when identity could be read.
    pub revision: Option<u32>,
    /// Observed serial, when readable.
    pub serial: Option<u32>,
    /// Observed alias, when readable.
    pub alias: Option<u16>,
    /// Live PDO assignment/mapping, when the device could be read back.
    pub pdos: Option<LivePdoState>,
    /// Observed DC facts, when DC is active and readable.
    pub dc: Option<ObservedDc>,
    /// Observed typed object values, keyed by object address.
    pub sdo: BTreeMap<(u16, u8), SdoValue>,
}

impl ObservedDevice {
    /// Creates an empty observation for one position.
    #[must_use]
    pub fn new(position: u16) -> Self {
        Self {
            position,
            ..Self::default()
        }
    }

    /// The observed value of one object.
    #[must_use]
    pub fn value(&self, index: u16, subindex: u8) -> Option<&SdoValue> {
        self.sdo.get(&(index, subindex))
    }
}

/// A recorded observation of one managed master.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ObservedConfiguration {
    /// Managed master index.
    pub master: u16,
    /// Observed devices in position order.
    pub devices: Vec<ObservedDevice>,
}

impl ObservedConfiguration {
    /// Creates an empty observation.
    #[must_use]
    pub fn new(master: u16) -> Self {
        Self {
            master,
            devices: Vec::new(),
        }
    }

    /// Adds or replaces the record for its position.
    pub fn insert(&mut self, device: ObservedDevice) {
        match self
            .devices
            .iter_mut()
            .find(|existing| existing.position == device.position)
        {
            Some(existing) => *existing = device,
            None => self.devices.push(device),
        }
    }

    /// The record of one position.
    #[must_use]
    pub fn device(&self, position: u16) -> Option<&ObservedDevice> {
        self.devices
            .iter()
            .find(|device| device.position == position)
    }

    /// Structured projection.
    #[must_use]
    pub fn to_json(&self) -> Json {
        Json::object([
            ("format".into(), Json::unsigned(u64::from(OBSERVED_FORMAT))),
            ("protocol".into(), Json::string(OBSERVED_PROTOCOL)),
            ("master".into(), Json::unsigned(u64::from(self.master))),
            (
                "devices".into(),
                Json::Array(
                    self.devices
                        .iter()
                        .map(|device| {
                            Json::object([
                                (
                                    "position".into(),
                                    Json::unsigned(u64::from(device.position)),
                                ),
                                (
                                    "vendor_id".into(),
                                    Json::optional(
                                        device
                                            .vendor_id
                                            .map(|value| Json::unsigned(u64::from(value))),
                                    ),
                                ),
                                (
                                    "product_code".into(),
                                    Json::optional(
                                        device
                                            .product_code
                                            .map(|value| Json::unsigned(u64::from(value))),
                                    ),
                                ),
                                (
                                    "revision".into(),
                                    Json::optional(
                                        device
                                            .revision
                                            .map(|value| Json::unsigned(u64::from(value))),
                                    ),
                                ),
                                (
                                    "serial".into(),
                                    Json::optional(
                                        device.serial.map(|value| Json::unsigned(u64::from(value))),
                                    ),
                                ),
                                (
                                    "alias".into(),
                                    Json::optional(
                                        device.alias.map(|value| Json::unsigned(u64::from(value))),
                                    ),
                                ),
                                (
                                    "pdos".into(),
                                    Json::optional(device.pdos.as_ref().map(LivePdoState::to_json)),
                                ),
                                (
                                    "dc".into(),
                                    Json::optional(device.dc.as_ref().map(|dc| {
                                        Json::object([
                                            (
                                                "assign_activate".into(),
                                                Json::unsigned(u64::from(dc.assign_activate)),
                                            ),
                                            ("sync0_cycle".into(), Json::unsigned(dc.sync0_cycle)),
                                            (
                                                "sync0_shift".into(),
                                                Json::signed(i64::from(dc.sync0_shift)),
                                            ),
                                            (
                                                "sync1_cycle".into(),
                                                Json::optional(dc.sync1_cycle.map(Json::unsigned)),
                                            ),
                                            (
                                                "sync1_shift".into(),
                                                Json::optional(
                                                    dc.sync1_shift.map(|value| {
                                                        Json::signed(i64::from(value))
                                                    }),
                                                ),
                                            ),
                                        ])
                                    })),
                                ),
                                (
                                    "sdo".into(),
                                    Json::Array(
                                        device
                                            .sdo
                                            .iter()
                                            .map(|((index, subindex), value)| {
                                                Json::object([
                                                    (
                                                        "index".into(),
                                                        Json::unsigned(u64::from(*index)),
                                                    ),
                                                    (
                                                        "subindex".into(),
                                                        Json::unsigned(u64::from(*subindex)),
                                                    ),
                                                    ("value".into(), value.to_json()),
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
    }

    /// Deterministic document text.
    #[must_use]
    pub fn to_text(&self) -> String {
        self.to_json().render()
    }

    /// Parses a recorded observation.
    ///
    /// # Errors
    ///
    /// Returns `STC-E-IO-ETH-025` for a malformed document, an unknown key or
    /// an unreadable typed value.
    pub fn parse(text: &str) -> Result<Self, EngineeringDiagnostic> {
        let value = json::parse(text).map_err(|error| {
            observed_error(
                0,
                "an observation JSON document",
                &format!("not valid JSON: {}", error.message),
            )
        })?;
        let object = value
            .as_object()
            .ok_or_else(|| observed_error(0, "a JSON object", "a non-object document root"))?;
        reject_unknown(object, &["format", "protocol", "master", "devices"], 0)?;
        let format = number(object, "format", 0)?;
        if format != i128::from(OBSERVED_FORMAT) {
            return Err(observed_error(
                0,
                &format!("format {OBSERVED_FORMAT}"),
                "an unsupported format",
            ));
        }
        let protocol = string(object, "protocol", 0)?;
        if protocol != OBSERVED_PROTOCOL {
            return Err(observed_error(
                0,
                OBSERVED_PROTOCOL,
                &format!("protocol `{protocol}`"),
            ));
        }
        let master = u16::try_from(number(object, "master", 0)?).map_err(|_| {
            observed_error(
                0,
                "a master index in 0..=65535",
                "a master index out of range",
            )
        })?;
        let entries = object
            .get("devices")
            .and_then(Json::as_array)
            .ok_or_else(|| observed_error(0, "a `devices` array", "no `devices` array"))?;
        let mut devices = Vec::with_capacity(entries.len());
        for entry in entries {
            devices.push(parse_device(entry)?);
        }
        Ok(Self { master, devices })
    }
}

fn parse_device(value: &Json) -> Result<ObservedDevice, EngineeringDiagnostic> {
    let object = value
        .as_object()
        .ok_or_else(|| observed_error(0, "a device object", "a non-object device"))?;
    let position = u16::try_from(number(object, "position", 0)?)
        .map_err(|_| observed_error(0, "a position in 0..=65535", "a position out of range"))?;
    reject_unknown(
        object,
        &[
            "position",
            "vendor_id",
            "product_code",
            "revision",
            "serial",
            "alias",
            "pdos",
            "dc",
            "sdo",
        ],
        position,
    )?;
    let mut device = ObservedDevice::new(position);
    device.vendor_id = optional_u32(object, "vendor_id", position)?;
    device.product_code = optional_u32(object, "product_code", position)?;
    device.revision = optional_u32(object, "revision", position)?;
    device.serial = optional_u32(object, "serial", position)?;
    device.alias = optional_u16(object, "alias", position)?;
    if let Some(pdos) = object.get("pdos").filter(|value| **value != Json::Null) {
        device.pdos = Some(parse_pdos(pdos, position)?);
    }
    if let Some(dc) = object.get("dc").filter(|value| **value != Json::Null) {
        device.dc = Some(parse_dc(dc, position)?);
    }
    if let Some(entries) = object.get("sdo").and_then(Json::as_array) {
        let mut seen = BTreeSet::new();
        for entry in entries {
            let entry_object = entry.as_object().ok_or_else(|| {
                observed_error(position, "an SDO object", "a non-object SDO entry")
            })?;
            reject_unknown(entry_object, &["index", "subindex", "value"], position)?;
            let index = u16::try_from(number(entry_object, "index", position)?).map_err(|_| {
                observed_error(
                    position,
                    "an object index in 0..=65535",
                    "an index out of range",
                )
            })?;
            let subindex =
                u8::try_from(number(entry_object, "subindex", position)?).map_err(|_| {
                    observed_error(position, "a subindex in 0..=255", "a subindex out of range")
                })?;
            let value = entry_object
                .get("value")
                .ok_or_else(|| observed_error(position, "a typed `value`", "no `value`"))?;
            let value = super::config::sdo_value_from_json(value).map_err(|reason| {
                observed_error(
                    position,
                    &format!("object 0x{index:04x}:{subindex} value"),
                    &reason,
                )
            })?;
            if !seen.insert((index, subindex)) {
                return Err(observed_error(
                    position,
                    "one observed value per object",
                    &format!("duplicate object 0x{index:04x}:{subindex}"),
                ));
            }
            device.sdo.insert((index, subindex), value);
        }
    }
    Ok(device)
}

fn parse_pdos(value: &Json, position: u16) -> Result<LivePdoState, EngineeringDiagnostic> {
    let object = value
        .as_object()
        .ok_or_else(|| observed_error(position, "a `pdos` object", "a non-object `pdos`"))?;
    reject_unknown(object, &["position", "assignment", "mapping"], position)?;
    if let Some(recorded) = optional_u32(object, "position", position)?
        && u16::try_from(recorded) != Ok(position)
    {
        return Err(observed_error(
            position,
            &format!("the `pdos` record of position {position}"),
            &format!("the record claims position {recorded}"),
        ));
    }
    let mut state = LivePdoState::new(position);
    if let Some(assignments) = object.get("assignment").and_then(Json::as_array) {
        for assignment in assignments {
            let assignment = assignment.as_object().ok_or_else(|| {
                observed_error(position, "an assignment object", "a non-object assignment")
            })?;
            reject_unknown(assignment, &["sm", "pdos"], position)?;
            let sm = u8::try_from(number(assignment, "sm", position)?).map_err(|_| {
                observed_error(
                    position,
                    "a sync manager in 0..=255",
                    "a sync manager out of range",
                )
            })?;
            let pdos = assignment
                .get("pdos")
                .and_then(Json::as_array)
                .ok_or_else(|| observed_error(position, "an assigned PDO list", "no `pdos`"))?;
            let mut indices = Vec::with_capacity(pdos.len());
            for pdo in pdos {
                indices.push(
                    u16::try_from(pdo.as_number().ok_or_else(|| {
                        observed_error(position, "numeric PDO indices", "a non-numeric PDO index")
                    })?)
                    .map_err(|_| {
                        observed_error(
                            position,
                            "PDO indices in 0..=65535",
                            "a PDO index out of range",
                        )
                    })?,
                );
            }
            state.set_assignment(LivePdoAssignment::new(sm, indices));
        }
    }
    if let Some(mappings) = object.get("mapping").and_then(Json::as_array) {
        for mapping in mappings {
            let mapping = mapping.as_object().ok_or_else(|| {
                observed_error(position, "a mapping object", "a non-object mapping")
            })?;
            reject_unknown(mapping, &["pdo", "entries"], position)?;
            let pdo = u16::try_from(number(mapping, "pdo", position)?).map_err(|_| {
                observed_error(
                    position,
                    "a PDO index in 0..=65535",
                    "a PDO index out of range",
                )
            })?;
            let entries = mapping
                .get("entries")
                .and_then(Json::as_array)
                .ok_or_else(|| observed_error(position, "a mapping entry list", "no `entries`"))?;
            let mut mapped = Vec::with_capacity(entries.len());
            for entry in entries {
                let entry = entry.as_object().ok_or_else(|| {
                    observed_error(position, "a mapping entry object", "a non-object entry")
                })?;
                reject_unknown(entry, &["index", "subindex", "bit_len"], position)?;
                let index = u16::try_from(number(entry, "index", position)?).map_err(|_| {
                    observed_error(
                        position,
                        "an entry index in 0..=65535",
                        "an index out of range",
                    )
                })?;
                let subindex =
                    u8::try_from(number(entry, "subindex", position)?).map_err(|_| {
                        observed_error(position, "a subindex in 0..=255", "a subindex out of range")
                    })?;
                let bit_len = u16::try_from(number(entry, "bit_len", position)?).map_err(|_| {
                    observed_error(
                        position,
                        "a bit length in 0..=65535",
                        "a bit length out of range",
                    )
                })?;
                mapped.push(LiveEntry::new(index, subindex, bit_len));
            }
            state.set_mapping(LivePdoMapping::new(pdo, mapped));
        }
    }
    Ok(state)
}

fn parse_dc(value: &Json, position: u16) -> Result<ObservedDc, EngineeringDiagnostic> {
    let object = value
        .as_object()
        .ok_or_else(|| observed_error(position, "a `dc` object", "a non-object `dc`"))?;
    reject_unknown(
        object,
        &[
            "assign_activate",
            "sync0_cycle",
            "sync0_shift",
            "sync1_cycle",
            "sync1_shift",
        ],
        position,
    )?;
    let assign_activate =
        u32::try_from(number(object, "assign_activate", position)?).map_err(|_| {
            observed_error(
                position,
                "an `assign_activate` in 0..=4294967295",
                "a value out of range",
            )
        })?;
    let sync0_cycle = u64::try_from(number(object, "sync0_cycle", position)?).map_err(|_| {
        observed_error(
            position,
            "a `sync0_cycle` in 0..=18446744073709551615",
            "a value out of range",
        )
    })?;
    let sync0_shift = i32::try_from(number(object, "sync0_shift", position)?)
        .map_err(|_| observed_error(position, "a `sync0_shift`", "a value out of range"))?;
    Ok(ObservedDc {
        assign_activate,
        sync0_cycle,
        sync0_shift,
        sync1_cycle: optional_u64(object, "sync1_cycle", position)?,
        sync1_shift: optional_i32(object, "sync1_shift", position)?,
    })
}

/// One field check of the desired-vs-observed configuration comparison.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConfigurationCheck {
    /// Field name, for example `identity` or `dc`.
    pub field: &'static str,
    /// Object the check addressed, when it addressed one.
    pub object: Option<(u16, u8)>,
    /// Check result.
    pub result: CheckResult,
    /// What the project configured.
    pub expected: Option<String>,
    /// What the observation recorded.
    pub observed: Option<String>,
}

impl ConfigurationCheck {
    /// Structured projection.
    #[must_use]
    pub fn to_json(&self) -> Json {
        Json::object([
            ("field".into(), Json::string(self.field)),
            (
                "index".into(),
                Json::optional(
                    self.object
                        .map(|(index, _)| Json::unsigned(u64::from(index))),
                ),
            ),
            (
                "subindex".into(),
                Json::optional(
                    self.object
                        .map(|(_, subindex)| Json::unsigned(u64::from(subindex))),
                ),
            ),
            ("result".into(), self.result.to_json()),
            (
                "expected".into(),
                Json::optional(
                    self.expected
                        .as_ref()
                        .map(|value| Json::string(value.as_str())),
                ),
            ),
            (
                "observed".into(),
                Json::optional(
                    self.observed
                        .as_ref()
                        .map(|value| Json::string(value.as_str())),
                ),
            ),
        ])
    }
}

/// The comparison outcome of one configured device.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeviceConfigurationDiff {
    /// Logical device name.
    pub name: String,
    /// Machine slot.
    pub position: u16,
    /// Field checks in a stable order.
    pub checks: Vec<ConfigurationCheck>,
    /// Overall result: the most significant field result.
    pub result: CheckResult,
}

impl DeviceConfigurationDiff {
    /// Structured projection.
    #[must_use]
    pub fn to_json(&self) -> Json {
        Json::object([
            ("name".into(), Json::string(self.name.as_str())),
            ("position".into(), Json::unsigned(u64::from(self.position))),
            ("result".into(), self.result.to_json()),
            (
                "checks".into(),
                Json::Array(
                    self.checks
                        .iter()
                        .map(ConfigurationCheck::to_json)
                        .collect(),
                ),
            ),
        ])
    }
}

/// The policy-free desired-vs-observed configuration comparison.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConfigurationDiff {
    /// Managed master index.
    pub master: u16,
    /// One entry per configured device.
    pub devices: Vec<DeviceConfigurationDiff>,
    /// Observed positions the project does not configure.
    pub extra: Vec<u16>,
}

impl ConfigurationDiff {
    /// Whether every configured device matches and nothing extra was observed.
    #[must_use]
    pub fn is_match(&self) -> bool {
        self.extra.is_empty() && self.devices.iter().all(|device| device.result.is_clean())
    }

    /// Structured projection.
    #[must_use]
    pub fn to_json(&self) -> Json {
        Json::object([
            ("master".into(), Json::unsigned(u64::from(self.master))),
            ("match".into(), Json::Bool(self.is_match())),
            (
                "devices".into(),
                Json::Array(
                    self.devices
                        .iter()
                        .map(DeviceConfigurationDiff::to_json)
                        .collect(),
                ),
            ),
            (
                "extra".into(),
                Json::Array(
                    self.extra
                        .iter()
                        .map(|position| Json::unsigned(u64::from(*position)))
                        .collect(),
                ),
            ),
        ])
    }
}

/// Compares the desired configuration with a recorded observation.
///
/// The comparison is policy-free: it reports facts and never treats a missing
/// read-back as a match, never substitutes serial/alias for identity and never
/// rewrites the project.
#[must_use]
pub fn compare_configuration(
    configuration: &EngineeringConfiguration,
    observed: &ObservedConfiguration,
) -> ConfigurationDiff {
    let mut devices = Vec::with_capacity(configuration.devices.len());
    for device in &configuration.devices {
        let checks = compare_device(device, observed.device(device.position));
        let result = if checks.is_empty() {
            CheckResult::NotApplicable
        } else {
            checks
                .iter()
                .map(|check| check.result)
                .fold(CheckResult::NotApplicable, CheckResult::worst)
        };
        devices.push(DeviceConfigurationDiff {
            name: device.name.clone(),
            position: device.position,
            checks,
            result,
        });
    }
    let configured: BTreeSet<u16> = configuration
        .devices
        .iter()
        .map(|device| device.position)
        .collect();
    let extra = observed
        .devices
        .iter()
        .map(|device| device.position)
        .filter(|position| !configured.contains(position))
        .collect();
    ConfigurationDiff {
        master: configuration.master,
        devices,
        extra,
    }
}

fn compare_device(
    device: &super::config::DeviceModeSet,
    observed: Option<&ObservedDevice>,
) -> Vec<ConfigurationCheck> {
    let mut checks = Vec::new();
    let Some(observed) = observed else {
        checks.push(ConfigurationCheck {
            field: "presence",
            object: None,
            result: CheckResult::Unverified,
            expected: Some("a configured device at this position".into()),
            observed: Some("no observation recorded for the position".into()),
        });
        return checks;
    };
    let identity = match (observed.vendor_id, observed.product_code, observed.revision) {
        (Some(vendor_id), Some(product_code), Some(revision)) => {
            let same = vendor_id == device.identity.vendor_id
                && product_code == device.identity.product_code
                && revision == device.identity.revision;
            Some(ConfigurationCheck {
                field: "identity",
                object: None,
                result: if same {
                    CheckResult::Match
                } else {
                    CheckResult::Different
                },
                expected: Some(device.identity.describe()),
                observed: Some(
                    super::topology::DeviceIdentity::new(vendor_id, product_code, revision)
                        .describe(),
                ),
            })
        }
        _ => Some(ConfigurationCheck {
            field: "identity",
            object: None,
            result: CheckResult::Unverified,
            expected: Some(device.identity.describe()),
            observed: None,
        }),
    };
    checks.extend(identity);
    checks.push(instance_check(
        "serial",
        device.serial.map(u64::from),
        observed.serial.map(u64::from),
    ));
    checks.push(instance_check(
        "alias",
        device.alias.map(u64::from),
        observed.alias.map(u64::from),
    ));

    match device.selected_mode() {
        Ok(mode) => {
            match observed.pdos.as_ref() {
                Some(live) => {
                    let verification = mode.pdos.verify(live);
                    for check in verification.checks {
                        checks.push(ConfigurationCheck {
                            field: check.field,
                            object: None,
                            result: check.result,
                            expected: Some(format!(
                                "{}: {}",
                                check.subject,
                                check.expected.unwrap_or_default()
                            )),
                            observed: check.observed,
                        });
                    }
                }
                None => checks.push(ConfigurationCheck {
                    field: "pdo",
                    object: None,
                    result: CheckResult::Unverified,
                    expected: Some(describe_selection(&mode.pdos)),
                    observed: None,
                }),
            }
            for operation in &mode.startup {
                checks.push(startup_check(operation, observed));
            }
            checks.push(dc_check(&mode.dc, observed.dc));
        }
        Err(_) => checks.push(ConfigurationCheck {
            field: "mode",
            object: None,
            result: CheckResult::Different,
            expected: Some("an explicit selected mode".into()),
            observed: Some(format!("selection `{}`", device.selected)),
        }),
    }
    checks
}

fn instance_check(
    field: &'static str,
    expected: Option<u64>,
    observed: Option<u64>,
) -> ConfigurationCheck {
    match (expected, observed) {
        (None, _) => ConfigurationCheck {
            field,
            object: None,
            result: CheckResult::NotApplicable,
            expected: None,
            observed: None,
        },
        (Some(expected), Some(observed)) => ConfigurationCheck {
            field,
            object: None,
            result: if expected == observed {
                CheckResult::Match
            } else {
                CheckResult::Different
            },
            expected: Some(expected.to_string()),
            observed: Some(observed.to_string()),
        },
        (Some(expected), None) => ConfigurationCheck {
            field,
            object: None,
            result: CheckResult::Unverified,
            expected: Some(expected.to_string()),
            observed: None,
        },
    }
}

fn startup_check(
    operation: &super::config::StartupOperation,
    observed: &ObservedDevice,
) -> ConfigurationCheck {
    let expected = format!(
        "{} {}",
        operation.value.type_name(),
        operation.value.profile_text()
    );
    match observed.value(operation.index, operation.subindex) {
        None => ConfigurationCheck {
            field: "startup",
            object: Some((operation.index, operation.subindex)),
            result: CheckResult::Unverified,
            expected: Some(expected),
            observed: None,
        },
        Some(observed_value) => ConfigurationCheck {
            field: "startup",
            object: Some((operation.index, operation.subindex)),
            result: if observed_value == &operation.value {
                CheckResult::Match
            } else {
                CheckResult::Different
            },
            expected: Some(expected),
            observed: Some(format!(
                "{} {}",
                observed_value.type_name(),
                observed_value.profile_text()
            )),
        },
    }
}

fn dc_check(choice: &super::config::DcChoice, observed: Option<ObservedDc>) -> ConfigurationCheck {
    match choice {
        super::config::DcChoice::FreeRun => match observed {
            None => ConfigurationCheck {
                field: "dc",
                object: None,
                result: CheckResult::NotApplicable,
                expected: Some("free-run".into()),
                observed: None,
            },
            Some(dc) => ConfigurationCheck {
                field: "dc",
                object: None,
                result: if dc.assign_activate == 0 {
                    CheckResult::Match
                } else {
                    CheckResult::Different
                },
                expected: Some("free-run".into()),
                observed: Some(format!("AssignActivate 0x{:08x}", dc.assign_activate)),
            },
        },
        super::config::DcChoice::OpMode(timing) => {
            let expected = format!(
                "{} AssignActivate 0x{:08x} Sync0 {} ns shift {} ns Sync1 {} shift {}",
                timing.name,
                timing.assign_activate,
                timing.sync0_cycle,
                timing.sync0_shift,
                timing
                    .sync1_cycle
                    .map_or_else(|| "-".to_owned(), |cycle| format!("{cycle} ns")),
                timing
                    .sync1_shift
                    .map_or_else(|| "-".to_owned(), |shift| format!("{shift} ns")),
            );
            match observed {
                None => ConfigurationCheck {
                    field: "dc",
                    object: None,
                    result: CheckResult::Unverified,
                    expected: Some(expected),
                    observed: None,
                },
                Some(dc) => {
                    let same = dc.assign_activate == timing.assign_activate
                        && dc.sync0_cycle == timing.sync0_cycle
                        && dc.sync0_shift == timing.sync0_shift
                        && dc.sync1_cycle == timing.sync1_cycle
                        && dc.sync1_shift == timing.sync1_shift;
                    ConfigurationCheck {
                        field: "dc",
                        object: None,
                        result: if same {
                            CheckResult::Match
                        } else {
                            CheckResult::Different
                        },
                        expected: Some(expected),
                        observed: Some(format!(
                            "AssignActivate 0x{:08x} Sync0 {} ns shift {} ns Sync1 {} shift {}",
                            dc.assign_activate,
                            dc.sync0_cycle,
                            dc.sync0_shift,
                            dc.sync1_cycle
                                .map_or_else(|| "-".to_owned(), |cycle| format!("{cycle} ns")),
                            dc.sync1_shift
                                .map_or_else(|| "-".to_owned(), |shift| format!("{shift} ns")),
                        )),
                    }
                }
            }
        }
    }
}

fn describe_selection(selection: &PdoSelection) -> String {
    if selection.pdos.is_empty() {
        return "no selected PDOs".into();
    }
    let pdos: Vec<String> = selection
        .pdos
        .iter()
        .map(|pdo| {
            let entries: Vec<String> = pdo
                .entries
                .iter()
                .map(|entry| format!("0x{:04x}:{}x{}", entry.index, entry.subindex, entry.bit_len))
                .collect();
            format!("0x{:04x} sm{} [{}]", pdo.index, pdo.sm, entries.join(", "))
        })
        .collect();
    pdos.join("; ")
}

/// One explicit capture target.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CaptureSelection {
    /// Machine slot the value was observed at.
    pub position: u16,
    /// Object index.
    pub index: u16,
    /// Object subindex.
    pub subindex: u8,
    /// Stable startup operation id.
    pub id: String,
}

/// Saves selected observed values as startup settings (D-274, D-278).
///
/// Capture is explicit and additive: the value comes from the recorded
/// observation, the operation is appended to the selected mode only, and the
/// configuration is not saved by this function. A missing observed value, an
/// unconfigured position or a PDO configuration object is rejected.
///
/// # Errors
///
/// Returns the capture, selection or startup-plan diagnostic that rejects the
/// capture.
pub fn capture_startup_values(
    configuration: &mut EngineeringConfiguration,
    observed: &ObservedConfiguration,
    selections: &[CaptureSelection],
    timeout_ms: u32,
) -> Result<Vec<(u16, String)>, EngineeringDiagnostic> {
    let mut saved = Vec::with_capacity(selections.len());
    for selection in selections {
        let device = configuration
            .devices
            .iter_mut()
            .find(|device| device.position == selection.position)
            .ok_or_else(|| {
                EngineeringDiagnostic::new(
                    codes::CONFIG_PERSISTENCE,
                    "config.capture",
                    "capture a value for a position the configuration declares",
                )
                .with_position(selection.position)
                .with_expected("a configured device at this position")
                .with_observed("no configured device")
            })?;
        let value = observed
            .device(selection.position)
            .and_then(|device| device.value(selection.index, selection.subindex))
            .cloned()
            .ok_or_else(|| {
                EngineeringDiagnostic::new(
                    codes::CONFIG_PERSISTENCE,
                    "config.capture",
                    "record the object value in the observation before capturing it",
                )
                .with_device(device.name.as_str())
                .with_position(selection.position)
                .with_object(selection.index, selection.subindex)
                .with_expected("an observed typed value")
                .with_observed("no observed value for the object")
            })?;
        let operation = super::config::StartupOperation {
            id: selection.id.clone(),
            action: StartupAction::Write,
            index: selection.index,
            subindex: selection.subindex,
            value,
            width: 32,
            state: StartupState::PreOp,
            verify: StartupVerification::BestEffort,
            timeout_ms,
        };
        device.save_startup(operation)?;
        saved.push((selection.position, selection.id.clone()));
    }
    Ok(saved)
}

fn observed_error(position: u16, expected: &str, observed: &str) -> EngineeringDiagnostic {
    EngineeringDiagnostic::new(
        codes::CONFIG_PERSISTENCE,
        "config.observe",
        "record the observation again with the documented `stc-ethercat-observed/1` shape",
    )
    .with_position(position)
    .with_expected(expected)
    .with_observed(observed)
}

fn reject_unknown(
    object: &BTreeMap<String, Json>,
    allowed: &[&str],
    position: u16,
) -> Result<(), EngineeringDiagnostic> {
    for key in object.keys() {
        if !allowed.contains(&key.as_str()) {
            return Err(observed_error(
                position,
                &format!("one of {allowed:?}"),
                &format!("unknown key `{key}`"),
            ));
        }
    }
    Ok(())
}

fn number(
    object: &BTreeMap<String, Json>,
    key: &str,
    position: u16,
) -> Result<i128, EngineeringDiagnostic> {
    object.get(key).and_then(Json::as_number).ok_or_else(|| {
        observed_error(
            position,
            &format!("a numeric `{key}`"),
            &format!("no numeric `{key}`"),
        )
    })
}

fn string(
    object: &BTreeMap<String, Json>,
    key: &str,
    position: u16,
) -> Result<String, EngineeringDiagnostic> {
    object
        .get(key)
        .and_then(Json::as_str)
        .map(str::to_owned)
        .ok_or_else(|| {
            observed_error(
                position,
                &format!("a string `{key}`"),
                &format!("no string `{key}`"),
            )
        })
}

fn optional_u32(
    object: &BTreeMap<String, Json>,
    key: &str,
    position: u16,
) -> Result<Option<u32>, EngineeringDiagnostic> {
    match object.get(key) {
        None | Some(Json::Null) => Ok(None),
        Some(_) => u32::try_from(number(object, key, position)?)
            .map(Some)
            .map_err(|_| {
                observed_error(
                    position,
                    &format!("`{key}` in 0..=4294967295"),
                    "out of range",
                )
            }),
    }
}

fn optional_u16(
    object: &BTreeMap<String, Json>,
    key: &str,
    position: u16,
) -> Result<Option<u16>, EngineeringDiagnostic> {
    match object.get(key) {
        None | Some(Json::Null) => Ok(None),
        Some(_) => u16::try_from(number(object, key, position)?)
            .map(Some)
            .map_err(|_| {
                observed_error(position, &format!("`{key}` in 0..=65535"), "out of range")
            }),
    }
}

fn optional_u64(
    object: &BTreeMap<String, Json>,
    key: &str,
    position: u16,
) -> Result<Option<u64>, EngineeringDiagnostic> {
    match object.get(key) {
        None | Some(Json::Null) => Ok(None),
        Some(_) => u64::try_from(number(object, key, position)?)
            .map(Some)
            .map_err(|_| {
                observed_error(
                    position,
                    &format!("`{key}` as a non-negative integer"),
                    "out of range",
                )
            }),
    }
}

fn optional_i32(
    object: &BTreeMap<String, Json>,
    key: &str,
    position: u16,
) -> Result<Option<i32>, EngineeringDiagnostic> {
    match object.get(key) {
        None | Some(Json::Null) => Ok(None),
        Some(_) => i32::try_from(number(object, key, position)?)
            .map(Some)
            .map_err(|_| {
                observed_error(position, &format!("`{key}` as an integer"), "out of range")
            }),
    }
}

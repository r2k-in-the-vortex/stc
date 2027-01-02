//! Offline editing of desired configurations. No file or master access is
//! required once the ESI library has been loaded.
use super::api::EngineeringService;
use super::config::{
    ChannelExposure, DcChoice, DeviceModeSet, EngineeringConfiguration, EsiReference, MailboxFacts,
    Mode,
};
use super::diagnostics::{EngineeringDiagnostic as Diagnostic, codes};
use super::esi::model::PdoDirection;
use super::pdo::{PdoCapabilities, PdoSelection};
use super::topology::{DeviceIdentity, Topology};

/// An exact ESI lookup, or an unambiguous product when revision is omitted.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Product {
    pub vendor: u32,
    pub product: u32,
    pub revision: Option<u32>,
    /// Empty means the default assignment of PDOs with explicit sync managers.
    pub pdos: Vec<u16>,
}

/// Channel generation for the selected mode.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Exposure {
    Entries,
    Bits(Option<u32>),
    None,
}

/// One offline edit. Slots are always zero-based bus positions.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Edit {
    Add(String, Product),
    AddInvisible(String, u32, String, Option<u32>),
    Replace(u16, Product),
    Rename(u16, String),
    Pin(u16, Option<u32>, Option<u16>),
    Remove(u16),
    Move(u16, u16),
    CloneMode(u16, String),
    Select(u16, String),
    Pdos(u16, Vec<u16>),
    Expose(u16, Exposure),
    Channel(u16, ChannelExposure),
    Hide(u16, String),
}

fn invalid(reason: impl Into<String>) -> Diagnostic {
    Diagnostic::new(
        codes::MODE_INVALID,
        "config.edit",
        "review positions and modes with `stc ethercat config show`",
    )
    .with_observed(reason)
}

fn assignment(
    cap: &PdoCapabilities,
    indices: &[u16],
    position: u16,
) -> Result<PdoSelection, Diagnostic> {
    if indices.is_empty() {
        let all = cap.default_selection();
        all.validate(cap, position)?;
        return Ok(all);
    }
    let all = cap.all_pdos();
    let mut selection = PdoSelection { pdos: Vec::new() };
    for index in indices {
        let mut candidates = all.pdos.iter().filter(|p| p.index == *index);
        let p = candidates
            .next()
            .ok_or_else(|| invalid(format!("undeclared PDO 0x{index:04x}")))?;
        if candidates.next().is_some() {
            return Err(invalid(format!("ambiguous PDO 0x{index:04x}")));
        }
        selection.pdos.push(p.clone());
    }
    selection.validate(cap, position)?;
    Ok(selection)
}

fn expose(
    mode: &mut Mode,
    cap: Option<&PdoCapabilities>,
    style: &Exposure,
) -> Result<(), Diagnostic> {
    let entries = Mode::propose_channels(&mode.pdos, cap)
        .into_iter()
        .filter(|c| c.entry.index != 0);
    mode.channels = match style {
        Exposure::None => Vec::new(),
        Exposure::Entries => entries.collect(),
        Exposure::Bits(limit) => {
            let mut channels = Vec::new();
            let mut input = 0;
            let mut output = 0;
            for entry in entries {
                let (prefix, count) = match entry.direction {
                    PdoDirection::Tx => ("IN", &mut input),
                    PdoDirection::Rx => ("OUT", &mut output),
                };
                for bit in 0..entry.width {
                    if limit.is_some_and(|n| *count >= n) {
                        break;
                    }
                    if channels.len() >= 65536 {
                        return Err(invalid(
                            "too many bits to expose, supply a per-direction limit",
                        ));
                    }
                    channels.push(ChannelExposure {
                        name: format!("{prefix}{count}"),
                        bit: entry.bit + bit,
                        width: 1,
                        ..entry.clone()
                    });
                    *count += 1;
                }
            }
            channels
        }
    };
    Ok(())
}

impl EngineeringService {
    fn capabilities_for(
        &self,
        product: &Product,
    ) -> Result<(PdoCapabilities, EsiReference), Diagnostic> {
        let library = self
            .library()
            .ok_or_else(|| invalid("an ESI library is required, pass --esi-dir <dir>"))?;
        let resolved = library.resolve(product.vendor, product.product, product.revision)?;
        let source = resolved.entry.source;
        let source = source
            .strip_prefix(std::env::current_dir().unwrap_or_default())
            .unwrap_or(&source);
        Ok((
            PdoCapabilities::from_device(&resolved.device),
            EsiReference {
                objects: Some(resolved.device.dictionary.clone()),
                source: source.to_string_lossy().replace('\\', "/"),
                digest: resolved.entry.digest,
            },
        ))
    }

    fn create_slave(
        &self,
        position: u16,
        name: String,
        product: &Product,
    ) -> Result<DeviceModeSet, Diagnostic> {
        let (cap, reference) = self.capabilities_for(product)?;
        let pdos = assignment(&cap, &product.pdos, position)?;
        let mut mode = Mode {
            name: "default".into(),
            description: None,
            provenance: None,
            pdos,
            channels: Vec::new(),
            startup: Vec::new(),
            dc: DcChoice::FreeRun,
        };
        expose(&mut mode, Some(&cap), &Exposure::Entries)?;
        if product.pdos.is_empty()
            && cap.mappings.iter().any(|m| m.default)
            && cap
                .default_mapping()
                .and_then(|m| cap.named_selection(m))
                .is_none()
        {
            mode.description=Some("Using declared Sm assignments because the vendor default is ambiguous or references unavailable PDOs".into());
        }
        let mut modes = vec![mode];
        if product.pdos.is_empty() {
            for m in &cap.mappings {
                if m.name.trim().is_empty() || modes.iter().any(|mode| mode.name == m.name) {
                    continue;
                }
                let Some(selection) = cap.named_selection(m) else {
                    continue;
                };
                if selection.validate(&cap, position).is_err() {
                    continue;
                }
                if m.default && cap.default_mapping().is_some() {
                    modes[0].description = Some(m.name.clone());
                    continue;
                }
                let mut alternative = modes[0].clone();
                alternative.name = m.name.clone();
                alternative.description = None;
                alternative.pdos = selection;
                expose(&mut alternative, Some(&cap), &Exposure::Entries)?;
                modes.push(alternative);
            }
        }
        let device = DeviceModeSet {
            name,
            position,
            identity: DeviceIdentity::new(cap.vendor_id, cap.product_code, cap.revision),
            serial: None,
            alias: None,
            esi: Some(reference),
            mailbox: MailboxFacts::from_mailbox(&cap.mailbox),
            selected: modes[0].name.clone(),
            modes,
        };
        device.validate(Some(&cap), &[], 1_000_000)?;
        Ok(device)
    }

    /// Create a complete draft from an explicitly captured or authored topology.
    ///
    /// # Errors
    /// Rejects invalid slots, unresolved identities and incompatible PDO selections.
    pub fn from_topology(
        &self,
        topology: &Topology,
    ) -> Result<EngineeringConfiguration, Diagnostic> {
        topology.validate()?;
        let mut draft = EngineeringConfiguration::new(topology.master);
        for slot in &topology.devices {
            let id = &slot.identity;
            let mut d = self.create_slave(
                slot.position,
                slot.name.clone(),
                &Product {
                    vendor: id.vendor_id,
                    product: id.product_code,
                    revision: Some(id.revision),
                    pdos: vec![],
                },
            )?;
            d.serial = slot.serial;
            d.alias = slot.alias;
            draft.devices.push(d);
        }
        draft.devices.sort_by_key(|d| d.position);
        Ok(draft)
    }

    /// Apply one edit to a copy, preserving all unrelated devices and modes.
    ///
    /// # Errors
    /// Rejects invalid edits without mutating the input configuration.
    pub fn edit_configuration(
        &self,
        original: &EngineeringConfiguration,
        edit: &Edit,
    ) -> Result<EngineeringConfiguration, Diagnostic> {
        let mut draft = original.clone();
        if !draft.devices.is_empty() {
            draft.topology().validate()?;
        }
        draft.check_slots()?;
        let mut slots: Vec<_> = (0..original.slot_count())
            .map(|i| original.bus_position(i as u16))
            .collect();
        let invisible = &mut draft.invisible;
        let devices = &mut draft.devices;
        devices.sort_by_key(|d| d.position);
        let slot = |p: u16| {
            original
                .bus_position(p)
                .map(usize::from)
                .ok_or_else(|| invalid(format!("slot {p} has no communicating device")))
        };
        let physical = |p: u16| {
            if usize::from(p) < original.slot_count() {
                Ok(usize::from(p))
            } else {
                Err(invalid(format!("no device at position {p}")))
            }
        };
        if original.slot_count() >= 65536 && matches!(edit, Edit::Add(..) | Edit::AddInvisible(..))
        {
            return Err(invalid("no free slots"));
        }
        match edit {
            Edit::AddInvisible(name, vendor, ty, revision) => {
                let library = self.library().ok_or_else(|| invalid("pass --esi-dir"))?;
                let mut entries = library.entries().into_iter().filter(|e| {
                    e.invisible
                        && e.vendor_id == *vendor
                        && e.type_name == *ty
                        && revision.is_none_or(|r| r == e.revision)
                });
                let entry = entries.next().ok_or_else(|| {
                    invalid(format!("no invisible ESI type {ty} for vendor {vendor}"))
                })?;
                if entries.any(|e| e.digest != entry.digest) {
                    return Err(invalid("ambiguous invisible ESI type, specify --revision"));
                }
                invisible.push(super::config::InvisibleModule {
                    slot: original.slot_count() as u16,
                    name: name.clone(),
                    vendor: *vendor,
                    type_name: ty.clone(),
                    esi: EsiReference {
                        objects: None,
                        source: entry.source.to_string_lossy().replace('\\', "/"),
                        digest: entry.digest,
                    },
                });
            }
            Edit::Add(name, product) => {
                let pos = u16::try_from(devices.len()).map_err(|_| invalid("no free positions"))?;
                devices.push(self.create_slave(pos, name.clone(), product)?);
            }
            Edit::Replace(pos, product) => {
                let i = slot(*pos)?;
                devices[i] = self.create_slave(i as u16, devices[i].name.clone(), product)?;
            }
            Edit::Rename(pos, name) => {
                if let Some(m) = invisible.iter_mut().find(|m| m.slot == *pos) {
                    m.name.clone_from(name)
                } else {
                    devices[slot(*pos)?].name.clone_from(name)
                }
            }
            Edit::Pin(pos, serial, alias) => {
                let d = &mut devices[slot(*pos)?];
                d.serial = *serial;
                d.alias = *alias;
            }
            Edit::Remove(pos) => {
                if let Some(i) = slots[physical(*pos)?] {
                    devices.remove(usize::from(i));
                } else {
                    invisible.retain(|m| m.slot != *pos);
                }
                for m in invisible.iter_mut().filter(|m| m.slot > *pos) {
                    m.slot -= 1;
                }
            }
            Edit::Move(from, to) => {
                let (a, b) = (physical(*from)?, physical(*to)?);
                let moving = slots.remove(a);
                slots.insert(b, moving);
                if let Some(old) = moving {
                    let d = devices.remove(usize::from(old));
                    devices.insert(slots[..b].iter().flatten().count(), d);
                }
                for m in invisible.iter_mut() {
                    if m.slot == *from {
                        m.slot = *to
                    } else if *from < m.slot && m.slot <= *to {
                        m.slot -= 1
                    } else if *to <= m.slot && m.slot < *from {
                        m.slot += 1
                    }
                }
                invisible.sort_by_key(|m| m.slot);
            }
            Edit::CloneMode(pos, name) => {
                let d = &mut devices[slot(*pos)?];
                let mut mode = d.selected_mode()?.clone();
                mode.name.clone_from(name);
                d.modes.push(mode);
                d.selected.clone_from(name);
            }
            Edit::Select(pos, name) => devices[slot(*pos)?].selected.clone_from(name),
            Edit::Pdos(pos, indices) => {
                let d = &mut devices[slot(*pos)?];
                let cap = self.pdo_capabilities(
                    d.identity.vendor_id,
                    d.identity.product_code,
                    Some(d.identity.revision),
                )?;
                let mode = d.selected_mode_mut()?;
                mode.pdos = assignment(&cap, indices, *pos)?;
                expose(mode, Some(&cap), &Exposure::Entries)?;
            }
            Edit::Expose(pos, style) => {
                let d = &mut devices[slot(*pos)?];
                let cap = if self.library().is_some() {
                    Some(self.pdo_capabilities(
                        d.identity.vendor_id,
                        d.identity.product_code,
                        Some(d.identity.revision),
                    )?)
                } else {
                    None
                };
                expose(d.selected_mode_mut()?, cap.as_ref(), style)?;
            }
            Edit::Channel(pos, channel) => {
                let mode = devices[slot(*pos)?].selected_mode_mut()?;
                mode.channels.retain(|c| c.name != channel.name);
                mode.channels.push(channel.clone());
            }
            Edit::Hide(pos, name) => {
                let mode = devices[slot(*pos)?].selected_mode_mut()?;
                let i = mode
                    .channels
                    .iter()
                    .position(|c| c.name == *name)
                    .ok_or_else(|| invalid(format!("unknown channel {name}")))?;
                mode.channels.remove(i);
            }
        }
        for (i, d) in devices.iter_mut().enumerate() {
            d.position = u16::try_from(i).map_err(|_| invalid("too many devices"))?;
        }
        // Empty configurations are editable drafts, never valid runtime topologies.
        if (!devices.is_empty() || !invisible.is_empty())
            && let Some(error) = self
                .validate_configuration(&draft, &Default::default(), 1_000_000)
                .diagnostics
                .into_iter()
                .next()
        {
            return Err(error);
        }
        Ok(draft)
    }
}

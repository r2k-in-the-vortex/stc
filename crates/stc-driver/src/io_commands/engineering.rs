//! EtherCAT discovery is an overlay for the editor. Builds still consume only
//! explicit project declarations (D-212) and the checked profile (D-263).
use super::{Channel, Inventory, save};
use stc_manifest::{Manifest, load_project_engineering, load_project_profile};
use stc_runtime::ethercat::{config::EngineeringConfiguration, projection::ProfileProjection};
use std::{
    fs,
    path::{Path, PathBuf},
};
use toml_edit::{ArrayOfTables, DocumentMut, Item, Table, TableLike, value};

const DEFAULT_ENGINEERING: &str = "ethercat/engineering.json";
pub(super) const DEFAULT_PROFILE: &str = "profiles/machine.toml";

pub(super) struct Engineering {
    configuration: EngineeringConfiguration,
    projection: ProfileProjection,
    selected: String,
}

impl Engineering {
    pub(super) fn discover(root: &Path, manifest: &mut Manifest) -> Result<Option<Self>, String> {
        if manifest.io.engineering.is_none() {
            if !root
                .join(DEFAULT_ENGINEERING)
                .try_exists()
                .map_err(|e| e.to_string())?
            {
                return Ok(None);
            }
            manifest.io.engineering = Some(DEFAULT_ENGINEERING.into());
        }
        let loaded = load_project_engineering(root, manifest)
            .map_err(|e| e.message)?
            .unwrap();
        let configuration = EngineeringConfiguration::parse(&loaded.text)
            .map_err(|d| format!("{}: {}", loaded.selected, d.message()))?;
        let projection =
            ProfileProjection::from_configuration(&configuration).map_err(|d| d.message())?;
        Ok(Some(Self {
            configuration,
            projection,
            selected: loaded.selected,
        }))
    }

    pub(super) fn overlay(
        &self,
        manifest: &Manifest,
        channels: &mut Inventory,
    ) -> Result<(), String> {
        for device in &self.projection.devices {
            if let Some(d) = manifest.io.devices.iter().find(|d| d.name == device.name)
                && d.kind != "ethercat"
            {
                return Err(format!(
                    "engineering device {} conflicts with manifest kind {}",
                    d.name, d.kind
                ));
            }
            for c in &device.channels {
                let id = format!("{}.{}", device.name, c.name);
                let direction = c.direction.channel_direction();
                let entry = channels.entry(id.clone()).or_insert_with(|| Channel {
                    device: device.name.clone(),
                    name: c.name.clone(),
                    kind: "ethercat".into(),
                    direction,
                    width: c.width,
                    connection: None,

                    declared: false,
                });
                if entry.device != device.name
                    || entry.name != c.name
                    || entry.direction != direction
                    || entry.width != c.width
                {
                    return Err(format!(
                        "{id}: engineering {direction} {} bits conflicts with stc.toml ({} {} bits)",
                        c.width, entry.direction, entry.width
                    ));
                }
                entry.connection = Some(format!("Master {}", self.projection.master));
            }
        }
        Ok(())
    }

    pub(super) fn owns(&self, channel: &Channel) -> bool {
        self.projection
            .devices
            .iter()
            .any(|d| d.name == channel.device && d.channels.iter().any(|c| c.name == channel.name))
    }

    // Append in projection order. Never reorder declarations: bindings can use numeric indices.
    pub(super) fn declare(&self, doc: &mut DocumentMut) -> Result<(), String> {
        if !doc.contains_key("io") {
            doc.insert("io", Item::Table(Table::new()));
        }
        let io = doc
            .get_mut("io")
            .and_then(Item::as_table_like_mut)
            .ok_or("expected [io]")?;
        if !io.contains_key("engineering") {
            io.insert("engineering", value(&self.selected));
        }
        if !io.contains_key("config") {
            io.insert("config", value(DEFAULT_PROFILE));
        }
        let devices = tables(io, "devices")?;
        for d in &self.projection.devices {
            let index = devices
                .iter()
                .position(|t| t.get("name").and_then(Item::as_str) == Some(&d.name));
            let device = if let Some(index) = index {
                devices.get_mut(index).unwrap()
            } else {
                let mut entry = Table::new();
                entry.insert("name", value(&d.name));
                entry.insert("kind", value("ethercat"));
                devices.push(entry);
                devices.get_mut(devices.len() - 1).unwrap()
            };
            if d.channels.is_empty() {
                continue;
            }
            let channels = tables(device, "channels")?;
            let mut names = channels
                .iter()
                .filter_map(|t| t.get("name")?.as_str().map(str::to_owned))
                .collect::<std::collections::BTreeSet<_>>();
            for c in &d.channels {
                if !names.remove(&c.name) {
                    let mut entry = Table::new();
                    entry.insert("name", value(&c.name));
                    entry.insert("direction", value(c.direction.channel_direction()));
                    entry.insert("width", value(i64::from(c.width)));
                    channels.push(entry);
                }
            }
            if let Some(name) = names.first() {
                return Err(format!(
                    "{}.{} is absent from the selected mode; reconcile stc.toml before binding",
                    d.name, name
                ));
            }
        }
        Ok(())
    }

    pub(super) fn profile(
        &self,
        root: &Path,
        manifest: &Manifest,
    ) -> Result<Option<ProfileEdit>, String> {
        let cycle = manifest
            .run
            .cycle_time
            .map_or(1_000_000, stc_manifest::DurationNs::as_nanos);
        let declared = manifest
            .io
            .devices
            .iter()
            .map(|d| {
                (
                    d.name.clone(),
                    d.channels.iter().map(|c| c.name.clone()).collect(),
                )
            })
            .collect();
        let report = self.configuration.validate(|_| None, &declared, cycle);
        if !report.is_valid() {
            return Err(report.diagnostics[0].message());
        }
        let file = manifest.io.config.as_deref().ok_or("missing [io].config")?;
        let path = root.join(file);

        let (path, original) = if path.try_exists().map_err(|e| e.to_string())? {
            let loaded = load_project_profile(root, manifest)
                .map_err(|e| e.message)?
                .unwrap();

            (loaded.path, Some(loaded.text))
        } else {
            if file != DEFAULT_PROFILE {
                return Err(format!("missing machine profile {file}"));
            }
            (path, None)
        };
        let updated = crate::ethercat::managed_profile::merge(
            original.as_deref().unwrap_or_default(),
            &self.configuration,
            &self.projection,
        )
        .map_err(|e| format!("{file}: {e}"))?;
        let profile = parse_profile(&updated)?;
        if let Some(extra) = profile
            .devices
            .iter()
            .find(|p| !manifest.io.devices.iter().any(|d| d.name == p.name))
        {
            return Err(format!(
                "{file}: profile device {} is absent from stc.toml",
                extra.name
            ));
        }
        if original.as_deref() == Some(updated.as_str()) {
            return Ok(None);
        }
        Ok(Some(ProfileEdit {
            path,
            original,
            updated,
        }))
    }
}

fn parse_profile(text: &str) -> Result<stc_manifest::Profile, String> {
    stc_manifest::parse_profile(text, stc_span::FileId::new(0)).map_err(|e| e[0].message.clone())
}

fn tables<'a>(parent: &'a mut dyn TableLike, key: &str) -> Result<&'a mut ArrayOfTables, String> {
    if !parent.contains_key(key) {
        parent.insert(key, Item::ArrayOfTables(ArrayOfTables::new()));
    }
    let item = parent.get_mut(key).unwrap();
    if item.is_array() {
        *item = if item.as_array().unwrap().is_empty() {
            Item::ArrayOfTables(ArrayOfTables::new())
        } else {
            Item::ArrayOfTables(
                std::mem::take(item)
                    .into_array_of_tables()
                    .map_err(|_| format!("expected table array for {key}"))?,
            )
        };
    }
    item.as_array_of_tables_mut()
        .ok_or_else(|| format!("expected table array for {key}"))
}

pub(super) struct ProfileEdit {
    pub(super) path: PathBuf,
    pub(super) original: Option<String>,
    pub(super) updated: String,
}
impl ProfileEdit {
    pub(super) fn commit(self, manifest: &Path, text: &str) -> Result<(), String> {
        let parent = self.path.parent().unwrap();
        if self.original.is_none() {
            let root = manifest
                .parent()
                .filter(|p| !p.as_os_str().is_empty())
                .unwrap_or(Path::new("."));
            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
            if !parent
                .canonicalize()
                .map_err(|e| e.to_string())?
                .starts_with(root.canonicalize().map_err(|e| e.to_string())?)
            {
                return Err("machine profile resolves outside the project".into());
            }
        }
        if self.path.try_exists().map_err(|e| e.to_string())? != self.original.is_some()
            || self
                .original
                .as_ref()
                .is_some_and(|s| fs::read_to_string(&self.path).as_ref().ok() != Some(s))
        {
            return Err("profile changed during binding; retry".into());
        }
        save(&self.path, &self.updated)?;
        if fs::read_to_string(manifest).as_deref().ok() != Some(text)
            && let Err(e) = save(manifest, text)
        {
            let restored = match self.original {
                Some(old) => save(&self.path, &old),
                None => fs::remove_file(&self.path).map_err(|e| e.to_string()),
            };
            restored.map_err(|r| format!("{e}; profile rollback failed: {r}"))?;
            return Err(e);
        }
        Ok(())
    }
}

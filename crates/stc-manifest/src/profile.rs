//! Machine-profile parsing and structural validation
//! (IO-Routing-and-Backends §2.2, §3).
//!
//! A profile is a TOML document with one `[device.<name>]` table per data
//! device and a top-level `[[routes]]` array. This module validates the
//! profile's shape: device addressing and PDO/sync tree types, unique entry
//! addresses, `pdo-channels` references, and route endpoint spelling and
//! source/sink pairing. It does not resolve routes against the program or the
//! device tree; that needs the checked HIR and happens during code generation.
//!
//! Profile errors use the project I/O code `STC-E-PROJECT-009`; route
//! direction/pairing and fan-in use `STC-E-IO-BINDING-002` and
//! `STC-E-IO-BINDING-001` (IO-Routing-and-Backends §10).

use std::collections::{BTreeMap, BTreeSet};
use std::net::SocketAddr;
use std::ops::Range;

use stc_diag::{Diagnostic, Severity};
use stc_span::{FileId, Span};
use toml_edit::{Document, Item, TableLike, Value};

use crate::model::ConfigValue;
use crate::parse::parse_duration;

/// The maximum device-configuration nesting accepted from a profile.
const CONFIG_NESTING_LIMIT: usize = 64;

const PROFILE_KEYS: &[&str] = &["device", "routes"];
const DEVICE_KEYS: &[&str] = &[
    "master",
    "alias",
    "position",
    "vendor",
    "product",
    "revision",
    "serial",
    "recovery-cycles",
    "mode",
    "startup",
    "syncs",
    "pdo-channels",
    "dc",
    "bind",
    "unit",
    "max-connections",
    "idle-timeout",
    "word-order",
    "channels",
    "host",
    "port",
    "client-id",
    "keepalive",
    "clean-start",
    "session-expiry",
    "connect-timeout",
    "reconnect-backoff",
    "stale-timeout",
    "qos",
    "retain",
    "tls",
    "credentials",
    "last-will",
];
/// Device keys retired by D-278; every spelling is rejected wherever it appears.
const RETIRED_DEVICE_KEYS: &[&str] = &["startup-timeout", "startup_timeout"];
const SYNC_KEYS: &[&str] = &["index", "direction", "watchdog", "pdos"];
const PDO_KEYS: &[&str] = &["index", "entries"];
const ENTRY_KEYS: &[&str] = &["index", "subindex", "bits"];
const PDO_CHANNEL_KEYS: &[&str] = &["name", "entry", "bit", "width"];
const STARTUP_KEYS: &[&str] = &[
    "id",
    "action",
    "index",
    "subindex",
    "type",
    "value",
    "width",
    "state",
    "verify",
    "timeout-ms",
];
const STARTUP_TYPES: &[&str] = &[
    "bool", "unsigned", "signed", "f32", "f64", "string", "bytes",
];
const DC_KEYS: &[&str] = &[
    "assign-activate",
    "sync0-cycle",
    "sync0-shift",
    "sync1-cycle",
    "sync1-shift",
];
const ROUTE_KEYS: &[&str] = &["source", "sinks"];
const PHYSICAL_ENDPOINT_KEYS: &[&str] = &["kind", "device", "channel"];
const PLC_ENDPOINT_KEYS: &[&str] = &["kind", "variable"];
const CHANNEL_KEYS: &[&str] = &[
    "name",
    "table",
    "address",
    "byte",
    "word-order",
    "topic",
    "direction",
    "payload-encoding",
    "byte-order",
    "qos",
    "retain",
];
const TLS_KEYS: &[&str] = &[
    "ca-file",
    "server-name",
    "verify",
    "client-cert-file",
    "client-key-file",
];
const CREDENTIAL_KEYS: &[&str] = &["username-file", "password-file"];
const LAST_WILL_KEYS: &[&str] = &["topic", "payload-encoding", "payload", "qos", "retain"];
const MQTT_ENCODINGS: &[&str] = &["bool", "uint", "int", "float", "string", "raw"];
const MQTT_DIRECTIONS: &[&str] = &["input", "output"];
const MODBUS_TABLES: &[&str] = &[
    "coil",
    "discrete-input",
    "holding-register",
    "input-register",
];
const MODBUS_WORD_ORDERS: &[&str] = &["high-first", "low-first", "abcd", "cdab", "dcba", "badc"];

/// A parsed machine profile.
#[derive(Clone, Debug, PartialEq)]
pub struct Profile {
    /// `[device.<name>]` tables in declaration order.
    pub devices: Vec<ProfileDevice>,
    /// Top-level `[[routes]]` entries in declaration order.
    pub routes: Vec<ProfileRoute>,
}

/// One profile device table.
#[derive(Clone, Debug, PartialEq)]
pub struct ProfileDevice {
    /// Device name; must match a `[[io.devices]]` declaration.
    pub name: String,
    /// Validated device configuration as a TOML value tree.
    pub config: ConfigValue,
    /// Span of the `[device.<name>]` table.
    pub span: Span,
}

/// One `[[routes]]` entry.
#[derive(Clone, Debug, PartialEq)]
pub struct ProfileRoute {
    /// The single source endpoint.
    pub source: ProfileEndpoint,
    /// The non-empty sink list.
    pub sinks: Vec<ProfileEndpoint>,
    /// Span of the route table.
    pub span: Span,
}

/// One route endpoint.
#[derive(Clone, Debug, PartialEq)]
pub enum ProfileEndpoint {
    /// A declared physical input channel.
    PhysicalInput {
        /// Device name.
        device: String,
        /// Channel name.
        channel: String,
        /// Span of the endpoint object.
        span: Span,
    },
    /// A declared physical output channel.
    PhysicalOutput {
        /// Device name.
        device: String,
        /// Channel name.
        channel: String,
        /// Span of the endpoint object.
        span: Span,
    },
    /// A direct `%I` variable.
    PlcInput {
        /// Variable path as written.
        variable: String,
        /// Span of the `variable` string contents.
        variable_span: Span,
        /// Span of the endpoint object.
        span: Span,
    },
    /// A direct `%Q` variable.
    PlcOutput {
        /// Variable path as written.
        variable: String,
        /// Span of the `variable` string contents.
        variable_span: Span,
        /// Span of the endpoint object.
        span: Span,
    },
}

impl ProfileEndpoint {
    /// Returns the fixed `kind` spelling.
    #[must_use]
    pub const fn kind(&self) -> &'static str {
        match self {
            Self::PhysicalInput { .. } => "physical-input",
            Self::PhysicalOutput { .. } => "physical-output",
            Self::PlcInput { .. } => "plc-input",
            Self::PlcOutput { .. } => "plc-output",
        }
    }

    /// Returns the endpoint span.
    #[must_use]
    pub const fn span(&self) -> Span {
        match self {
            Self::PhysicalInput { span, .. }
            | Self::PhysicalOutput { span, .. }
            | Self::PlcInput { span, .. }
            | Self::PlcOutput { span, .. } => *span,
        }
    }

    /// Returns the physical device name, when this is a physical endpoint.
    #[must_use]
    pub fn device_name(&self) -> Option<&str> {
        match self {
            Self::PhysicalInput { device, .. } | Self::PhysicalOutput { device, .. } => {
                Some(device)
            }
            Self::PlcInput { .. } | Self::PlcOutput { .. } => None,
        }
    }

    /// Returns the physical channel name, when this is a physical endpoint.
    #[must_use]
    pub fn channel_name(&self) -> Option<&str> {
        match self {
            Self::PhysicalInput { channel, .. } | Self::PhysicalOutput { channel, .. } => {
                Some(channel)
            }
            Self::PlcInput { .. } | Self::PlcOutput { .. } => None,
        }
    }

    /// Returns the PLC variable path, when this is a PLC endpoint.
    #[must_use]
    pub fn variable_name(&self) -> Option<&str> {
        match self {
            Self::PlcInput { variable, .. } | Self::PlcOutput { variable, .. } => Some(variable),
            Self::PhysicalInput { .. } | Self::PhysicalOutput { .. } => None,
        }
    }
}

/// Parses and structurally validates one machine profile.
///
/// # Errors
///
/// Returns every diagnostic when at least one has error severity.
pub fn parse_profile(text: &str, file: FileId) -> Result<Profile, Vec<Diagnostic>> {
    let (stripped, base) = strip_bom(text);
    let mut parser = ProfileParser::new(stripped, file, base, text.len());
    let document = match Document::parse(stripped) {
        Ok(document) => document,
        Err(error) => {
            let span = parser.span(error.span());
            parser.error(
                "STC-E-PROJECT-001",
                format!("invalid I/O profile TOML: {}", error.message()),
                span,
            );
            return Err(parser.diagnostics);
        }
    };
    let profile = parser.parse_root(document.as_table());
    if parser.has_errors() {
        Err(parser.diagnostics)
    } else {
        Ok(profile)
    }
}

fn strip_bom(text: &str) -> (&str, usize) {
    match text.strip_prefix('\u{feff}') {
        Some(rest) => (rest, 3),
        None => (text, 0),
    }
}

struct ProfileParser<'a> {
    text: &'a str,
    file: FileId,
    base: usize,
    full_len: usize,
    diagnostics: Vec<Diagnostic>,
}

impl<'a> ProfileParser<'a> {
    fn new(text: &'a str, file: FileId, base: usize, full_len: usize) -> Self {
        Self {
            text,
            file,
            base,
            full_len,
            diagnostics: Vec::new(),
        }
    }

    fn has_errors(&self) -> bool {
        self.diagnostics
            .iter()
            .any(|diagnostic| diagnostic.severity == Severity::Error)
    }

    fn error(&mut self, code: &'static str, message: impl Into<String>, span: Span) {
        self.diagnostics
            .push(Diagnostic::error(code, message, span));
    }

    fn span(&self, range: Option<Range<usize>>) -> Span {
        let range = range.unwrap_or(0..0);
        let start = self.base.saturating_add(range.start).min(self.full_len);
        let end = self
            .base
            .saturating_add(range.end)
            .max(start)
            .min(self.full_len);
        Span::new(
            self.file,
            u32::try_from(start).unwrap_or(u32::MAX),
            u32::try_from(end).unwrap_or(u32::MAX),
        )
    }

    fn item_span(&self, item: &Item) -> Span {
        self.span(item.span())
    }

    fn table_span(&self, table: &toml_edit::Table) -> Span {
        self.span(table.span())
    }

    fn value_span(&self, value: &Value) -> Span {
        self.span(value.span())
    }

    /// Returns the span of a string item's contents, excluding delimiters.
    fn string_span(&self, item: &Item) -> Option<Span> {
        let range = item.span()?;
        let content = crate::parse::string_content_span(self.text, range)?;
        Some(self.span(Some(content)))
    }

    fn parse_root(&mut self, table: &dyn TableLike) -> Profile {
        let mut profile = Profile {
            devices: Vec::new(),
            routes: Vec::new(),
        };
        self.check_unknown(table, "the I/O profile", PROFILE_KEYS);
        if let Some(device) = table.get("device") {
            profile.devices = self.parse_devices(device);
        }
        if let Some(routes) = table.get("routes") {
            profile.routes = self.parse_routes(routes);
        }
        profile
    }

    /// Rejects unknown and retired device keys.
    ///
    /// A retired key is named explicitly instead of being reported as merely
    /// unknown, so a v2.0.0 profile gets an actionable migration message
    /// (D-278).
    fn check_device_keys(&mut self, table: &dyn TableLike, owner: &str) {
        for (key, _) in table.iter() {
            let span = table
                .get_key_value(key)
                .map_or_else(|| self.span(None), |(_, item)| self.item_span(item));
            if RETIRED_DEVICE_KEYS.contains(&key) {
                self.error(
                    "STC-E-PROJECT-009",
                    format!(
                        "{owner} `{key}` is retired (D-278); PLC cycles start after master \
                         activation, so remove the key"
                    ),
                    span,
                );
            } else if !DEVICE_KEYS.contains(&key) {
                self.error(
                    "STC-E-PROJECT-009",
                    format!(
                        "unknown key `{key}` in {owner}; expected one of {}",
                        render_keys(DEVICE_KEYS)
                    ),
                    span,
                );
            }
        }
    }

    fn check_unknown(&mut self, table: &dyn TableLike, owner: &str, keys: &[&str]) {
        for (key, _) in table.iter() {
            if !keys.contains(&key) {
                let span = table
                    .get_key_value(key)
                    .map_or_else(|| self.span(None), |(_, item)| self.item_span(item));
                self.error(
                    "STC-E-PROJECT-009",
                    format!(
                        "unknown key `{key}` in {owner}; expected one of {}",
                        render_keys(keys)
                    ),
                    span,
                );
            }
        }
    }

    fn parse_devices(&mut self, item: &Item) -> Vec<ProfileDevice> {
        let Some(table) = item.as_table_like() else {
            self.error(
                "STC-E-PROJECT-009",
                "`device` must be a table of `[device.<name>]` tables",
                self.item_span(item),
            );
            return Vec::new();
        };
        let mut devices = Vec::new();
        for (name, entry) in table.iter() {
            let Some(config) = entry.as_table_like() else {
                self.error(
                    "STC-E-PROJECT-009",
                    format!("profile device `{name}` must be a table"),
                    self.item_span(entry),
                );
                continue;
            };
            let span = self.item_span(entry);
            self.check_device_keys(config, &format!("profile device `{name}`"));
            self.validate_device(name, config);
            let value = self.config_table(config);
            devices.push(ProfileDevice {
                name: name.to_owned(),
                config: value,
                span,
            });
        }
        devices
    }

    fn validate_device(&mut self, device: &str, table: &dyn TableLike) {
        for key in ["master", "alias", "position"] {
            if let Some(item) = table.get(key)
                && let Some(value) = item.as_integer()
                && value < 0
            {
                self.error(
                    "STC-E-PROJECT-009",
                    format!("profile device `{device}` `{key}` must be a non-negative integer"),
                    self.item_span(item),
                );
            }
        }
        for key in ["vendor", "product", "revision"] {
            if let Some(item) = table.get(key) {
                self.identity_value(item, device, key);
            }
        }
        if let Some(item) = table.get("serial")
            && item
                .as_integer()
                .is_none_or(|value| !(0..=i64::from(u32::MAX)).contains(&value))
        {
            self.error(
                "STC-E-PROJECT-009",
                format!("profile device `{device}` `serial` must be an integer in 0..=4294967295"),
                self.item_span(item),
            );
        }
        if let Some(item) = table.get("mode")
            && item.as_str().is_none_or(str::is_empty)
        {
            self.error(
                "STC-E-PROJECT-009",
                format!("profile device `{device}` `mode` must be a non-empty mode name"),
                self.item_span(item),
            );
        }
        if let Some(item) = table.get("startup") {
            self.parse_startup(device, item);
        }
        if let Some(item) = table.get("recovery-cycles")
            && let Some(value) = item.as_integer()
            && value < 0
        {
            self.error(
                "STC-E-PROJECT-009",
                format!(
                    "profile device `{device}` `recovery-cycles` must be a non-negative integer"
                ),
                self.item_span(item),
            );
        }
        if let Some(item) = table.get("syncs") {
            self.parse_syncs(device, item);
        }
        if let Some(item) = table.get("pdo-channels") {
            self.parse_pdo_channels(device, table, item);
        }
        if let Some(item) = table.get("dc") {
            self.parse_dc(device, item);
        }
        self.validate_modbus_device(device, table);
        self.validate_mqtt_device(device, table);
    }

    /// Structurally validates the Modbus device keys. The device kind is only
    /// known at runtime, so a key's shape is checked whenever it is present;
    /// cross-kind consistency and permutation validity are runtime errors.
    fn validate_modbus_device(&mut self, device: &str, table: &dyn TableLike) {
        if let Some(item) = table.get("bind") {
            self.modbus_bind(device, item);
        }
        if let Some(item) = table.get("unit") {
            let valid = item
                .as_integer()
                .is_some_and(|value| (1..=247).contains(&value));
            if !valid {
                self.error(
                    "STC-E-PROJECT-009",
                    format!("profile device `{device}` `unit` must be an integer in 1..=247"),
                    self.item_span(item),
                );
            }
        }
        if let Some(item) = table.get("max-connections") {
            let valid = item
                .as_integer()
                .is_some_and(|value| (1..=128).contains(&value));
            if !valid {
                self.error(
                    "STC-E-PROJECT-009",
                    format!(
                        "profile device `{device}` `max-connections` must be an integer in 1..=128"
                    ),
                    self.item_span(item),
                );
            }
        }
        if let Some(item) = table.get("idle-timeout") {
            let valid = item
                .as_str()
                .and_then(parse_duration)
                .is_some_and(|duration| duration.as_nanos() > 0);
            if !valid {
                self.error(
                    "STC-E-PROJECT-009",
                    format!(
                        "profile device `{device}` `idle-timeout` must be a positive duration such \
                         as `60s`"
                    ),
                    self.item_span(item),
                );
            }
        }
        if let Some(item) = table.get("word-order") {
            match item.as_str() {
                Some("high-first" | "low-first") => {}
                _ => self.error(
                    "STC-E-PROJECT-009",
                    format!(
                        "profile device `{device}` `word-order` must be `high-first` or \
                         `low-first`"
                    ),
                    self.item_span(item),
                ),
            }
        }
        if let Some(item) = table.get("channels") {
            self.device_channels(device, item);
        }
    }

    fn modbus_bind(&mut self, device: &str, item: &Item) {
        let Some(entries) = item.as_array() else {
            self.error(
                "STC-E-PROJECT-009",
                format!(
                    "profile device `{device}` `bind` must be an array of literal address:port \
                     strings"
                ),
                self.item_span(item),
            );
            return;
        };
        if entries.is_empty() {
            self.error(
                "STC-E-PROJECT-009",
                format!("profile device `{device}` `bind` must contain at least one address"),
                self.item_span(item),
            );
        }
        for value in entries.iter() {
            let valid = value
                .as_str()
                .is_some_and(|text| text.trim().parse::<SocketAddr>().is_ok());
            if !valid {
                self.error(
                    "STC-E-PROJECT-009",
                    format!(
                        "profile device `{device}` `bind` entries must be literal address:port \
                         strings such as `127.0.0.1:502`"
                    ),
                    self.value_span(value),
                );
            }
        }
    }

    /// Structurally validates the MQTT device keys. As with Modbus, the kind
    /// is declared in `stc.toml`, so a key's shape is checked whenever it is
    /// present; kind applicability is a runtime error.
    fn validate_mqtt_device(&mut self, device: &str, table: &dyn TableLike) {
        if let Some(item) = table.get("host") {
            let valid = item
                .as_str()
                .is_some_and(|text| !text.is_empty() && !text.contains(char::is_whitespace));
            if !valid {
                self.error(
                    "STC-E-PROJECT-009",
                    format!(
                        "profile device `{device}` `host` must be a non-empty host name or \
                         literal address"
                    ),
                    self.item_span(item),
                );
            }
        }
        if let Some(item) = table.get("port") {
            let valid = item
                .as_integer()
                .is_some_and(|port| (1..=65535).contains(&port));
            if !valid {
                self.error(
                    "STC-E-PROJECT-009",
                    format!("profile device `{device}` `port` must be an integer in 1..=65535"),
                    self.item_span(item),
                );
            }
        }
        if let Some(item) = table.get("client-id") {
            let valid = item.as_str().is_some_and(|text| !text.is_empty());
            if !valid {
                self.error(
                    "STC-E-PROJECT-009",
                    format!("profile device `{device}` `client-id` must be a non-empty string"),
                    self.item_span(item),
                );
            }
        }
        for key in ["keepalive", "connect-timeout", "stale-timeout"] {
            if let Some(item) = table.get(key) {
                self.mqtt_duration(&format!("profile device `{device}`"), key, item, false);
            }
        }
        if let Some(item) = table.get("session-expiry") {
            self.mqtt_duration(
                &format!("profile device `{device}`"),
                "session-expiry",
                item,
                true,
            );
        }
        if let Some(item) = table.get("reconnect-backoff") {
            self.mqtt_backoff(device, item);
        }
        if let Some(item) = table.get("qos") {
            self.mqtt_qos(&format!("profile device `{device}`"), "qos", item);
        }
        for key in ["retain", "clean-start"] {
            if let Some(item) = table.get(key)
                && item.as_bool().is_none()
            {
                self.error(
                    "STC-E-PROJECT-009",
                    format!("profile device `{device}` `{key}` must be true or false"),
                    self.item_span(item),
                );
            }
        }
        if let Some(item) = table.get("tls") {
            self.mqtt_nested_table(device, "tls", item, TLS_KEYS);
            if let Some(nested) = item.as_table_like() {
                for key in ["ca-file", "client-cert-file", "client-key-file"] {
                    if let Some(value) = nested.get(key) {
                        self.mqtt_string(&format!("profile device `{device}` `tls`"), key, value);
                    }
                }
                if let Some(value) = nested.get("server-name") {
                    self.mqtt_string(
                        &format!("profile device `{device}` `tls`"),
                        "server-name",
                        value,
                    );
                }
                if let Some(value) = nested.get("verify")
                    && value.as_bool().is_none()
                {
                    self.error(
                        "STC-E-PROJECT-009",
                        format!("profile device `{device}` `tls.verify` must be true or false"),
                        self.item_span(value),
                    );
                }
            }
        }
        if let Some(item) = table.get("credentials") {
            self.mqtt_nested_table(device, "credentials", item, CREDENTIAL_KEYS);
            if let Some(nested) = item.as_table_like() {
                for key in CREDENTIAL_KEYS {
                    if let Some(value) = nested.get(key) {
                        self.mqtt_string(
                            &format!("profile device `{device}` `credentials`"),
                            key,
                            value,
                        );
                    }
                }
            }
        }
        if let Some(item) = table.get("last-will") {
            self.mqtt_last_will(device, item);
        }
    }

    fn mqtt_duration(&mut self, owner: &str, key: &str, item: &Item, allow_zero: bool) {
        let valid = item
            .as_str()
            .and_then(parse_duration)
            .is_some_and(|duration| {
                (allow_zero || duration.as_nanos() > 0) && duration.0 % 1_000_000_000 == 0
            });
        if !valid {
            self.error(
                "STC-E-PROJECT-009",
                format!(
                    "{owner} `{key}` must be a whole-second duration such as `{}`",
                    if allow_zero { "0s" } else { "5s" }
                ),
                self.item_span(item),
            );
        }
    }

    fn mqtt_backoff(&mut self, device: &str, item: &Item) {
        let Some(entries) = item.as_array() else {
            self.error(
                "STC-E-PROJECT-009",
                format!(
                    "profile device `{device}` `reconnect-backoff` must be an array of duration \
                     strings"
                ),
                self.item_span(item),
            );
            return;
        };
        if entries.is_empty() || entries.len() > 20 {
            self.error(
                "STC-E-PROJECT-009",
                format!("profile device `{device}` `reconnect-backoff` must have 1..=20 entries"),
                self.item_span(item),
            );
        }
        for value in entries.iter() {
            let valid = value
                .as_str()
                .and_then(parse_duration)
                .is_some_and(|duration| duration.as_nanos() > 0);
            if !valid {
                self.error(
                    "STC-E-PROJECT-009",
                    format!(
                        "profile device `{device}` `reconnect-backoff` entries must be positive \
                         durations such as `250ms`"
                    ),
                    self.value_span(value),
                );
            }
        }
    }

    fn mqtt_qos(&mut self, owner: &str, key: &str, item: &Item) {
        let valid = item.as_integer().is_some_and(|qos| (0..=2).contains(&qos));
        if !valid {
            self.error(
                "STC-E-PROJECT-009",
                format!("{owner} `{key}` must be 0, 1, or 2"),
                self.item_span(item),
            );
        }
    }

    fn mqtt_string(&mut self, owner: &str, key: &str, item: &Item) {
        let valid = item.as_str().is_some_and(|text| !text.is_empty());
        if !valid {
            self.error(
                "STC-E-PROJECT-009",
                format!("{owner} `{key}` must be a non-empty string"),
                self.item_span(item),
            );
        }
    }

    fn mqtt_nested_table(&mut self, device: &str, key: &str, item: &Item, keys: &[&str]) {
        let Some(nested) = item.as_table_like() else {
            self.error(
                "STC-E-PROJECT-009",
                format!("profile device `{device}` `{key}` must be an inline table"),
                self.item_span(item),
            );
            return;
        };
        self.check_unknown(nested, &format!("profile device `{device}` `{key}`"), keys);
    }

    fn mqtt_last_will(&mut self, device: &str, item: &Item) {
        let owner = format!("profile device `{device}` `last-will`");
        self.mqtt_nested_table(device, "last-will", item, LAST_WILL_KEYS);
        let Some(nested) = item.as_table_like() else {
            return;
        };
        match nested.get("topic").and_then(Item::as_str) {
            Some(topic) if !topic.is_empty() && !topic.contains(['+', '#']) => {}
            Some(_) => self.error(
                "STC-E-PROJECT-009",
                format!("{owner} `topic` must be a topic name without wildcards"),
                nested
                    .get("topic")
                    .map_or_else(|| self.span(None), |item| self.item_span(item)),
            ),
            None => self.error(
                "STC-E-PROJECT-009",
                format!("{owner} is missing a non-empty `topic`"),
                nested
                    .get("topic")
                    .map_or_else(|| self.span(None), |item| self.item_span(item)),
            ),
        }
        if let Some(value) = nested.get("payload") {
            self.mqtt_string(&owner, "payload", value);
        } else {
            self.error(
                "STC-E-PROJECT-009",
                format!("{owner} is missing a `payload` string"),
                self.item_span(item),
            );
        }
        if let Some(value) = nested.get("payload-encoding")
            && !matches!(value.as_str(), Some("utf8"))
        {
            self.error(
                "STC-E-PROJECT-009",
                format!("{owner} `payload-encoding` must be `utf8`"),
                self.item_span(value),
            );
        }
        if let Some(value) = nested.get("qos") {
            self.mqtt_qos(&owner, "qos", value);
        }
        if let Some(value) = nested.get("retain")
            && value.as_bool().is_none()
        {
            self.error(
                "STC-E-PROJECT-009",
                format!("{owner} `retain` must be true or false"),
                self.item_span(value),
            );
        }
    }

    fn device_channels(&mut self, device: &str, item: &Item) {
        let Some(channels) = item.as_array_of_tables() else {
            self.error(
                "STC-E-PROJECT-009",
                format!(
                    "profile device `{device}` `channels` must be an array of \
                     `[[device.<name>.channels]]` tables"
                ),
                self.item_span(item),
            );
            return;
        };
        for (index, channel) in channels.iter().enumerate() {
            let owner = format!("profile device `{device}` channel {}", index + 1);
            self.check_unknown(channel, &owner, CHANNEL_KEYS);
            match channel.get("name").and_then(Item::as_str) {
                Some(name) if !name.is_empty() => {}
                _ => self.error(
                    "STC-E-PROJECT-009",
                    format!("{owner} is missing a non-empty `name`"),
                    channel
                        .get("name")
                        .map_or_else(|| self.span(None), |item| self.item_span(item)),
                ),
            }
            let modbus = ["table", "address", "byte", "word-order"]
                .iter()
                .any(|key| channel.get(key).is_some());
            let mqtt = [
                "topic",
                "payload-encoding",
                "direction",
                "byte-order",
                "qos",
                "retain",
            ]
            .iter()
            .any(|key| channel.get(key).is_some());
            if !modbus && !mqtt {
                self.error(
                    "STC-E-PROJECT-009",
                    format!(
                        "{owner} needs `table`/`address` (Modbus) or \
                         `topic`/`payload-encoding` (MQTT)"
                    ),
                    self.table_span(channel),
                );
            }
            if modbus {
                let valid_table = channel
                    .get("table")
                    .and_then(Item::as_str)
                    .is_some_and(|table| MODBUS_TABLES.contains(&table));
                if !valid_table {
                    self.error(
                        "STC-E-PROJECT-009",
                        format!(
                            "{owner} `table` must be one of {}",
                            render_keys(MODBUS_TABLES)
                        ),
                        channel
                            .get("table")
                            .map_or_else(|| self.span(None), |item| self.item_span(item)),
                    );
                }
                let valid_address = channel
                    .get("address")
                    .and_then(Item::as_integer)
                    .is_some_and(|address| (0..=65535).contains(&address));
                if !valid_address {
                    self.error(
                        "STC-E-PROJECT-009",
                        format!("{owner} `address` must be an integer in 0..=65535"),
                        channel
                            .get("address")
                            .map_or_else(|| self.span(None), |item| self.item_span(item)),
                    );
                }
                if let Some(item) = channel.get("byte")
                    && !matches!(item.as_str(), Some("low" | "high"))
                {
                    self.error(
                        "STC-E-PROJECT-009",
                        format!("{owner} `byte` must be `low` or `high`"),
                        self.item_span(item),
                    );
                }
                if let Some(item) = channel.get("word-order") {
                    self.modbus_channel_word_order(&owner, item);
                }
            }
            if mqtt {
                self.mqtt_channel(&owner, channel);
            }
        }
    }

    fn mqtt_channel(&mut self, owner: &str, channel: &dyn TableLike) {
        match channel.get("topic").and_then(Item::as_str) {
            Some(topic) if !topic.is_empty() => {}
            _ => self.error(
                "STC-E-PROJECT-009",
                format!("{owner} is missing a non-empty `topic`"),
                channel
                    .get("topic")
                    .map_or_else(|| self.span(None), |item| self.item_span(item)),
            ),
        }
        let valid_encoding = channel
            .get("payload-encoding")
            .and_then(Item::as_str)
            .is_some_and(|encoding| MQTT_ENCODINGS.contains(&encoding));
        if !valid_encoding {
            self.error(
                "STC-E-PROJECT-009",
                format!(
                    "{owner} `payload-encoding` must be one of {}",
                    render_keys(MQTT_ENCODINGS)
                ),
                channel
                    .get("payload-encoding")
                    .map_or_else(|| self.span(None), |item| self.item_span(item)),
            );
        }
        if let Some(item) = channel.get("direction")
            && !item
                .as_str()
                .is_some_and(|direction| MQTT_DIRECTIONS.contains(&direction))
        {
            self.error(
                "STC-E-PROJECT-009",
                format!(
                    "{owner} `direction` must be one of {}",
                    render_keys(MQTT_DIRECTIONS)
                ),
                self.item_span(item),
            );
        }
        if let Some(item) = channel.get("byte-order")
            && !matches!(
                item.as_str(),
                Some("big" | "big-endian" | "little" | "little-endian")
            )
        {
            self.error(
                "STC-E-PROJECT-009",
                format!("{owner} `byte-order` must be `big` or `little`"),
                self.item_span(item),
            );
        }
        if let Some(item) = channel.get("qos") {
            self.mqtt_qos(owner, "qos", item);
        }
        if let Some(item) = channel.get("retain")
            && item.as_bool().is_none()
        {
            self.error(
                "STC-E-PROJECT-009",
                format!("{owner} `retain` must be true or false"),
                self.item_span(item),
            );
        }
    }

    fn modbus_channel_word_order(&mut self, owner: &str, item: &Item) {
        if let Some(text) = item.as_str() {
            if !MODBUS_WORD_ORDERS.contains(&text) {
                self.error(
                    "STC-E-PROJECT-009",
                    format!(
                        "{owner} `word-order` must be one of {} or an array of byte positions",
                        render_keys(MODBUS_WORD_ORDERS)
                    ),
                    self.item_span(item),
                );
            }
            return;
        }
        if let Some(values) = item.as_array() {
            for value in values.iter() {
                if !matches!(value.as_integer(), Some(position) if position >= 0) {
                    self.error(
                        "STC-E-PROJECT-009",
                        format!("{owner} `word-order` list must contain non-negative integers"),
                        self.value_span(value),
                    );
                }
            }
            return;
        }
        self.error(
            "STC-E-PROJECT-009",
            format!(
                "{owner} `word-order` must be one of {} or an array of byte positions",
                render_keys(MODBUS_WORD_ORDERS)
            ),
            self.item_span(item),
        );
    }

    fn identity_value(&mut self, item: &Item, device: &str, key: &str) {
        if let Some(value) = item.as_integer() {
            if value < 0 {
                self.error(
                    "STC-E-PROJECT-009",
                    format!("profile device `{device}` `{key}` must be non-negative"),
                    self.item_span(item),
                );
            }
            return;
        }
        if let Some(text) = item.as_str() {
            if parse_identity(text).is_none() {
                self.error(
                    "STC-E-PROJECT-009",
                    format!(
                        "profile device `{device}` `{key}` must be an integer or a hexadecimal string"
                    ),
                    self.item_span(item),
                );
            }
            return;
        }
        self.error(
            "STC-E-PROJECT-009",
            format!("profile device `{device}` `{key}` must be an integer or a hexadecimal string"),
            self.item_span(item),
        );
    }

    fn parse_syncs(&mut self, device: &str, item: &Item) {
        let Some(syncs) = item.as_array_of_tables() else {
            self.error(
                "STC-E-PROJECT-009",
                format!("profile device `{device}` `syncs` must be an array of tables"),
                self.item_span(item),
            );
            return;
        };
        let mut entries: BTreeMap<(u32, u8), Span> = BTreeMap::new();
        for sync in syncs {
            self.check_unknown(sync, "sync", SYNC_KEYS);
            self.required_index(sync, "index", device, "sync");
            match sync.get("direction").and_then(Item::as_str) {
                Some("input" | "output") => {}
                _ => self.error(
                    "STC-E-PROJECT-009",
                    format!(
                        "profile device `{device}` sync `direction` must be `input` or `output`"
                    ),
                    sync.get("direction")
                        .map_or_else(|| self.span(None), |item| self.item_span(item)),
                ),
            }
            match sync.get("watchdog").and_then(Item::as_str) {
                Some("enable" | "disable") => {}
                _ => self.error(
                    "STC-E-PROJECT-009",
                    format!(
                        "profile device `{device}` sync `watchdog` must be `enable` or `disable`"
                    ),
                    sync.get("watchdog")
                        .map_or_else(|| self.span(None), |item| self.item_span(item)),
                ),
            }
            if let Some(pdos) = sync.get("pdos") {
                self.parse_pdos(device, pdos, &mut entries);
            }
        }
    }

    fn parse_pdos(&mut self, device: &str, item: &Item, entries: &mut BTreeMap<(u32, u8), Span>) {
        let Some(pdos) = item.as_array_of_tables() else {
            self.error(
                "STC-E-PROJECT-009",
                format!("profile device `{device}` `pdos` must be an array of tables"),
                self.item_span(item),
            );
            return;
        };
        for pdo in pdos {
            self.check_unknown(pdo, "pdo", PDO_KEYS);
            self.required_index(pdo, "index", device, "pdo");
            if let Some(item) = pdo.get("entries") {
                let Some(pdo_entries) = item.as_array_of_tables() else {
                    self.error(
                        "STC-E-PROJECT-009",
                        format!("profile device `{device}` `entries` must be an array of tables"),
                        self.item_span(item),
                    );
                    continue;
                };
                for entry in pdo_entries {
                    self.check_unknown(entry, "PDO entry", ENTRY_KEYS);
                    let Some(index) = self.required_index(entry, "index", device, "PDO entry")
                    else {
                        continue;
                    };
                    let Some(subindex) = entry.get("subindex").and_then(Item::as_integer) else {
                        self.error(
                            "STC-E-PROJECT-009",
                            format!(
                                "profile device `{device}` PDO entry `subindex` must be an integer"
                            ),
                            entry
                                .get("subindex")
                                .map_or_else(|| self.span(None), |item| self.item_span(item)),
                        );
                        continue;
                    };
                    if !(0..=255).contains(&subindex) {
                        self.error(
                            "STC-E-PROJECT-009",
                            format!(
                                "profile device `{device}` PDO entry `subindex` must be 0..=255"
                            ),
                            entry
                                .get("subindex")
                                .map_or_else(|| self.span(None), |item| self.item_span(item)),
                        );
                        continue;
                    }
                    let subindex = u8::try_from(subindex).unwrap_or(u8::MAX);
                    match entry.get("bits").and_then(Item::as_integer) {
                        // Preserve engineering widths. The selected backend checks
                        // representability when the profile is embedded in a build.
                        Some(bits) if (1..=65535).contains(&bits) => {}
                        _ => self.error(
                            "STC-E-PROJECT-009",
                            format!(
                                "profile device `{device}` PDO entry `bits` must be an integer in 1..=65535"
                            ),
                            entry
                                .get("bits")
                                .map_or_else(|| self.span(None), |item| self.item_span(item)),
                        ),
                    }
                    let address = (index, subindex);
                    let span = self.table_span(entry);
                    if let Some(previous) = entries.insert(address, span) {
                        self.diagnostics.push(
                            Diagnostic::error(
                                "STC-E-PROJECT-009",
                                format!(
                                    "profile device `{device}` declares PDO entry \
                                     `0x{index:04x}:{subindex}` more than once"
                                ),
                                span,
                            )
                            .with_label(previous, "first declared here"),
                        );
                    }
                }
            }
        }
    }

    fn required_index(
        &mut self,
        table: &dyn TableLike,
        key: &str,
        device: &str,
        owner: &str,
    ) -> Option<u32> {
        let Some(item) = table.get(key) else {
            self.error(
                "STC-E-PROJECT-009",
                format!("profile device `{device}` {owner} is missing `{key}`"),
                self.span(None),
            );
            return None;
        };
        if let Some(value) = index_value(item) {
            return Some(value);
        }
        self.error(
            "STC-E-PROJECT-009",
            format!(
                "profile device `{device}` {owner} `{key}` must be an integer or a hexadecimal string"
            ),
            self.item_span(item),
        );
        None
    }

    fn parse_pdo_channels(&mut self, device: &str, table: &dyn TableLike, item: &Item) {
        let Some(channels) = item.as_array_of_tables() else {
            self.error(
                "STC-E-PROJECT-009",
                format!("profile device `{device}` `pdo-channels` must be an array of tables"),
                self.item_span(item),
            );
            return;
        };
        let entries = declared_entries(table);
        let mut names = BTreeSet::new();
        for channel in channels {
            self.check_unknown(channel, "pdo-channel", PDO_CHANNEL_KEYS);
            let Some(name) = channel.get("name").and_then(Item::as_str) else {
                self.error(
                    "STC-E-PROJECT-009",
                    format!("profile device `{device}` `pdo-channels` entry is missing `name`"),
                    self.span(None),
                );
                continue;
            };
            if !names.insert(name.to_owned()) {
                self.error(
                    "STC-E-PROJECT-009",
                    format!("profile device `{device}` maps channel `{name}` more than once"),
                    self.item_span(channel.get("name").unwrap_or(item)),
                );
            }
            let Some(entry) = channel.get("entry").and_then(Item::as_table_like) else {
                self.error(
                    "STC-E-PROJECT-009",
                    format!(
                        "profile device `{device}` channel `{name}` `entry` must be an inline table or table"
                    ),
                    channel
                        .get("entry")
                        .map_or_else(|| self.span(None), |item| self.item_span(item)),
                );
                continue;
            };
            let Some(index) = entry.get("index").and_then(index_value) else {
                self.error(
                    "STC-E-PROJECT-009",
                    format!(
                        "profile device `{device}` channel `{name}` entry `index` must be an integer or a hexadecimal string"
                    ),
                    self.item_span(entry.get("index").unwrap_or(item)),
                );
                continue;
            };
            let Some(subindex) = entry.get("subindex").and_then(Item::as_integer) else {
                self.error(
                    "STC-E-PROJECT-009",
                    format!(
                        "profile device `{device}` channel `{name}` entry `subindex` must be an integer"
                    ),
                    self.item_span(entry.get("subindex").unwrap_or(item)),
                );
                continue;
            };
            let Ok(subindex) = u8::try_from(subindex) else {
                self.error(
                    "STC-E-PROJECT-009",
                    format!(
                        "profile device `{device}` channel `{name}` entry `subindex` must be 0..=255"
                    ),
                    self.item_span(entry.get("subindex").unwrap_or(item)),
                );
                continue;
            };
            let Some(bits) = entries.get(&(index, subindex)) else {
                self.error(
                    "STC-E-PROJECT-009",
                    format!(
                        "profile device `{device}` channel `{name}` names entry `0x{index:04x}:{subindex}`, which is not declared"
                    ),
                    self.item_span(entry.get("index").unwrap_or(item)),
                );
                continue;
            };
            match channel.get("bit").and_then(Item::as_integer) {
                Some(bit) if bit >= 0 && bit < i64::from(*bits) => {}
                _ => {
                    self.error(
                        "STC-E-PROJECT-009",
                        format!(
                            "profile device `{device}` channel `{name}` `bit` must be inside the entry width of {bits} bits"
                        ),
                        channel
                            .get("bit")
                            .map_or_else(|| self.span(None), |item| self.item_span(item)),
                    );
                }
            }
            if let Some(item) = channel.get("width") {
                let valid = item.as_integer().is_some_and(|width| {
                    width >= 1
                        && width <= i64::from(*bits)
                        && channel
                            .get("bit")
                            .and_then(Item::as_integer)
                            .is_some_and(|bit| bit >= 0 && bit + width <= i64::from(*bits))
                });
                if !valid {
                    self.error(
                        "STC-E-PROJECT-009",
                        format!(
                            "profile device `{device}` channel `{name}` `width` must be an integer in 1..={bits} that fits beside its `bit`"
                        ),
                        self.item_span(item),
                    );
                }
            }
        }
    }

    /// Structurally validates the ordered startup plan of one device.
    ///
    /// The plan is generic: each operation names one object, its typed value,
    /// the state it is applied in, its verification policy and its timeout.
    /// PDO assignment/mapping objects are rejected because the PDO
    /// configuration is applied by the native PDO path, never by a startup
    /// operation (D-275).
    fn parse_startup(&mut self, device: &str, item: &Item) {
        let Some(operations) = item.as_array_of_tables() else {
            self.error(
                "STC-E-PROJECT-009",
                format!("profile device `{device}` `startup` must be an array of tables"),
                self.item_span(item),
            );
            return;
        };
        let mut ids: BTreeMap<String, Span> = BTreeMap::new();
        for operation in operations {
            self.check_unknown(operation, "startup operation", STARTUP_KEYS);
            let owner = format!("profile device `{device}` startup operation");
            match operation.get("id").and_then(Item::as_str) {
                Some(id) if !id.is_empty() => {
                    let span = self.table_span(operation);
                    if let Some(previous) = ids.insert(id.to_owned(), span) {
                        self.diagnostics.push(
                            Diagnostic::error(
                                "STC-E-PROJECT-009",
                                format!(
                                    "profile device `{device}` declares startup operation `{id}` \
                                     more than once"
                                ),
                                span,
                            )
                            .with_label(previous, "first declared here"),
                        );
                    }
                }
                _ => self.error(
                    "STC-E-PROJECT-009",
                    format!("{owner} is missing a non-empty `id`"),
                    operation
                        .get("id")
                        .map_or_else(|| self.span(None), |item| self.item_span(item)),
                ),
            }
            let action = operation.get("action").and_then(Item::as_str);
            if !matches!(action, Some("write" | "verify")) {
                self.error(
                    "STC-E-PROJECT-009",
                    format!("{owner} `action` must be `write` or `verify`"),
                    operation
                        .get("action")
                        .map_or_else(|| self.span(None), |item| self.item_span(item)),
                );
            }
            if let Some(index) =
                self.required_index(operation, "index", device, "startup operation")
                && u16::try_from(index).is_ok_and(is_pdo_configuration_object)
            {
                self.error(
                    "STC-E-PROJECT-009",
                    format!(
                        "{owner} must not address PDO assignment/mapping object \
                         `0x{index:04x}`; the native PDO path owns it"
                    ),
                    operation
                        .get("index")
                        .map_or_else(|| self.span(None), |item| self.item_span(item)),
                );
            }
            match operation.get("subindex").and_then(Item::as_integer) {
                Some(subindex) if (0..=255).contains(&subindex) => {}
                _ => self.error(
                    "STC-E-PROJECT-009",
                    format!("{owner} `subindex` must be an integer in 0..=255"),
                    operation
                        .get("subindex")
                        .map_or_else(|| self.span(None), |item| self.item_span(item)),
                ),
            }
            let declared_type = operation.get("type").and_then(Item::as_str);
            if !declared_type.is_some_and(|value| STARTUP_TYPES.contains(&value)) {
                self.error(
                    "STC-E-PROJECT-009",
                    format!(
                        "{owner} `type` must be one of {}",
                        render_keys(STARTUP_TYPES)
                    ),
                    operation
                        .get("type")
                        .map_or_else(|| self.span(None), |item| self.item_span(item)),
                );
            }
            if operation
                .get("value")
                .and_then(Item::as_str)
                .is_none_or(str::is_empty)
            {
                self.error(
                    "STC-E-PROJECT-009",
                    format!(
                        "{owner} `value` must be a string interpreted by its `type`, such as \
                         `\"8\"`"
                    ),
                    operation
                        .get("value")
                        .map_or_else(|| self.span(None), |item| self.item_span(item)),
                );
            }
            match operation.get("width").and_then(Item::as_integer) {
                Some(8 | 16 | 32) => {}
                _ => self.error(
                    "STC-E-PROJECT-009",
                    format!("{owner} `width` must be an integer of 8, 16 or 32 bits"),
                    operation
                        .get("width")
                        .map_or_else(|| self.span(None), |item| self.item_span(item)),
                ),
            }
            if !matches!(
                operation.get("state").and_then(Item::as_str),
                Some("preop" | "safeop")
            ) {
                self.error(
                    "STC-E-PROJECT-009",
                    format!("{owner} `state` must be `preop` or `safeop`"),
                    operation
                        .get("state")
                        .map_or_else(|| self.span(None), |item| self.item_span(item)),
                );
            }
            let verify = operation.get("verify").and_then(Item::as_str);
            if !matches!(verify, Some("none" | "best-effort" | "required")) {
                self.error(
                    "STC-E-PROJECT-009",
                    format!("{owner} `verify` must be `none`, `best-effort` or `required`"),
                    operation
                        .get("verify")
                        .map_or_else(|| self.span(None), |item| self.item_span(item)),
                );
            }
            if action == Some("verify") && verify == Some("none") {
                self.error(
                    "STC-E-PROJECT-009",
                    format!(
                        "{owner} `verify` must read back the object when `action = \"verify\"`"
                    ),
                    operation
                        .get("verify")
                        .map_or_else(|| self.span(None), |item| self.item_span(item)),
                );
            }
            match operation.get("timeout-ms").and_then(Item::as_integer) {
                Some(timeout) if (1..=600_000).contains(&timeout) => {}
                _ => self.error(
                    "STC-E-PROJECT-009",
                    format!("{owner} `timeout-ms` must be an integer in 1..=600000"),
                    operation
                        .get("timeout-ms")
                        .map_or_else(|| self.span(None), |item| self.item_span(item)),
                ),
            }
        }
    }

    fn parse_dc(&mut self, device: &str, item: &Item) {
        let Some(dc) = item.as_table_like() else {
            self.error(
                "STC-E-PROJECT-009",
                format!("profile device `{device}` `dc` must be a table"),
                self.item_span(item),
            );
            return;
        };
        self.check_unknown(dc, "dc", DC_KEYS);
        if let Some(value) = dc.get("assign-activate")
            && value
                .as_integer()
                .is_none_or(|value| !(0..=65_535).contains(&value))
        {
            self.error(
                "STC-E-PROJECT-009",
                format!(
                    "profile device `{device}` `dc.assign-activate` must be an integer in 0..=65535"
                ),
                self.item_span(value),
            );
        }
        for key in ["sync0-cycle", "sync0-shift", "sync1-cycle", "sync1-shift"] {
            if let Some(value) = dc.get(key)
                && value.as_integer().is_none_or(|value| value < 0)
            {
                self.error(
                    "STC-E-PROJECT-009",
                    format!("profile device `{device}` `dc.{key}` must be a non-negative integer"),
                    self.item_span(value),
                );
            }
        }
    }

    fn parse_routes(&mut self, item: &Item) -> Vec<ProfileRoute> {
        let Some(routes) = item.as_array_of_tables() else {
            self.error(
                "STC-E-PROJECT-009",
                "`routes` must be an array of `[[routes]]` tables",
                self.item_span(item),
            );
            return Vec::new();
        };
        let mut parsed = Vec::new();
        let mut sinks: BTreeMap<String, Span> = BTreeMap::new();
        for route in routes {
            let span = self.table_span(route);
            self.check_unknown(route, "route", ROUTE_KEYS);
            let Some(source_item) = route.get("source") else {
                self.error(
                    "STC-E-IO-BINDING-002",
                    "route is missing its `source` endpoint",
                    span,
                );
                continue;
            };
            let source = match self.parse_endpoint(source_item, true) {
                Some(endpoint) => endpoint,
                None => continue,
            };
            let Some(sinks_item) = route.get("sinks").and_then(Item::as_array) else {
                self.error(
                    "STC-E-IO-BINDING-002",
                    "route `sinks` must be a non-empty array of endpoint objects",
                    route.get("sinks").map_or(span, |item| self.item_span(item)),
                );
                continue;
            };
            if sinks_item.is_empty() {
                self.error(
                    "STC-E-IO-BINDING-002",
                    "route `sinks` must contain at least one endpoint",
                    self.item_span(route.get("sinks").unwrap_or(item)),
                );
                continue;
            }
            let mut route_sinks = Vec::new();
            for sink_item in sinks_item {
                let Some(sink) = self.parse_endpoint_value(sink_item, false) else {
                    continue;
                };
                let key = sink_key(&sink);
                if let Some(previous) = sinks.get(&key) {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "STC-E-IO-BINDING-001",
                            format!(
                                "route sink `{}` already has a source",
                                describe_endpoint(&sink)
                            ),
                            sink.span(),
                        )
                        .with_label(*previous, "first source here"),
                    );
                } else {
                    sinks.insert(key, sink.span());
                }
                route_sinks.push(sink);
            }
            parsed.push(ProfileRoute {
                source,
                sinks: route_sinks,
                span,
            });
        }
        parsed
    }

    fn parse_endpoint(&mut self, item: &Item, source: bool) -> Option<ProfileEndpoint> {
        if let Some(table) = item.as_table_like() {
            return self.parse_endpoint_table(table, item, source);
        }
        self.error(
            "STC-E-IO-BINDING-002",
            "route endpoint must be an inline table or table",
            self.item_span(item),
        );
        None
    }

    fn parse_endpoint_value(&mut self, value: &Value, source: bool) -> Option<ProfileEndpoint> {
        let table = match value {
            Value::InlineTable(table) => table as &dyn TableLike,
            _ => {
                self.error(
                    "STC-E-IO-BINDING-002",
                    "route endpoint must be an inline table such as \
                     `{ kind = \"plc-input\", variable = \"Main.In0\" }`",
                    self.value_span(value),
                );
                return None;
            }
        };
        // Inline-table endpoints share the item parsing path.
        let item = Item::Value(value.clone());
        self.parse_endpoint_table(table, &item, source)
    }

    fn parse_endpoint_table(
        &mut self,
        table: &dyn TableLike,
        item: &Item,
        source: bool,
    ) -> Option<ProfileEndpoint> {
        let span = self.item_span(item);
        let Some(kind) = table.get("kind").and_then(Item::as_str) else {
            self.error(
                "STC-E-IO-BINDING-002",
                "route endpoint is missing its `kind` string",
                span,
            );
            return None;
        };
        let physical = matches!(kind, "physical-input" | "physical-output");
        let plc = matches!(kind, "plc-input" | "plc-output");
        if !physical && !plc {
            self.error(
                "STC-E-IO-BINDING-002",
                format!(
                    "unknown route endpoint kind `{kind}`; expected `physical-input`, \
                     `plc-output`, `plc-input`, or `physical-output`"
                ),
                span,
            );
            return None;
        }
        self.check_unknown(
            table,
            "route endpoint",
            if physical {
                PHYSICAL_ENDPOINT_KEYS
            } else {
                PLC_ENDPOINT_KEYS
            },
        );
        if source && matches!(kind, "plc-input" | "physical-output") {
            self.error(
                "STC-E-IO-BINDING-002",
                format!("route source kind `{kind}` is not allowed; a source is `physical-input` or `plc-output`"),
                span,
            );
            return None;
        }
        if !source && matches!(kind, "physical-input" | "plc-output") {
            self.error(
                "STC-E-IO-BINDING-002",
                format!("route sink kind `{kind}` is not allowed; a sink is `plc-input` or `physical-output`"),
                span,
            );
            return None;
        }
        if physical {
            let Some(device) = table.get("device").and_then(Item::as_str) else {
                self.error(
                    "STC-E-IO-BINDING-002",
                    format!("route endpoint `{kind}` is missing its `device` string"),
                    span,
                );
                return None;
            };
            let Some(channel) = table.get("channel").and_then(Item::as_str) else {
                self.error(
                    "STC-E-IO-BINDING-002",
                    format!("route endpoint `{kind}` is missing its `channel` string"),
                    span,
                );
                return None;
            };
            return Some(if kind == "physical-input" {
                ProfileEndpoint::PhysicalInput {
                    device: device.to_owned(),
                    channel: channel.to_owned(),
                    span,
                }
            } else {
                ProfileEndpoint::PhysicalOutput {
                    device: device.to_owned(),
                    channel: channel.to_owned(),
                    span,
                }
            });
        }
        let Some(variable_item) = table.get("variable") else {
            self.error(
                "STC-E-IO-BINDING-002",
                format!("route endpoint `{kind}` is missing its `variable` string"),
                span,
            );
            return None;
        };
        let Some(variable) = variable_item.as_str() else {
            self.error(
                "STC-E-IO-BINDING-002",
                format!("route endpoint `{kind}` is missing its `variable` string"),
                span,
            );
            return None;
        };
        let variable_span = self.string_span(variable_item).unwrap_or(span);
        Some(if kind == "plc-input" {
            ProfileEndpoint::PlcInput {
                variable: variable.to_owned(),
                variable_span,
                span,
            }
        } else {
            ProfileEndpoint::PlcOutput {
                variable: variable.to_owned(),
                variable_span,
                span,
            }
        })
    }

    fn config_table(&mut self, table: &dyn TableLike) -> ConfigValue {
        let mut values = BTreeMap::new();
        for (key, item) in table.iter() {
            if let Some(value) = self.config_item(item, 0) {
                values.insert(key.to_owned(), value);
            }
        }
        ConfigValue::Table(values)
    }

    fn config_item(&mut self, item: &Item, depth: usize) -> Option<ConfigValue> {
        if depth > CONFIG_NESTING_LIMIT {
            self.error(
                "STC-E-PROJECT-009",
                "profile device configuration is nested too deeply",
                self.item_span(item),
            );
            return None;
        }
        match item {
            Item::None => None,
            Item::Value(value) => self.config_value(value, depth),
            Item::Table(table) => {
                let mut values = BTreeMap::new();
                for (key, item) in table.iter() {
                    if let Some(value) = self.config_item(item, depth + 1) {
                        values.insert(key.to_owned(), value);
                    }
                }
                Some(ConfigValue::Table(values))
            }
            Item::ArrayOfTables(array) => {
                let mut values = Vec::with_capacity(array.len());
                for table in array {
                    let mut fields = BTreeMap::new();
                    for (key, item) in table.iter() {
                        if let Some(value) = self.config_item(item, depth + 1) {
                            fields.insert(key.to_owned(), value);
                        }
                    }
                    values.push(ConfigValue::Table(fields));
                }
                Some(ConfigValue::Array(values))
            }
        }
    }

    fn config_value(&mut self, value: &Value, depth: usize) -> Option<ConfigValue> {
        if depth > CONFIG_NESTING_LIMIT {
            self.error(
                "STC-E-PROJECT-009",
                "profile device configuration is nested too deeply",
                self.value_span(value),
            );
            return None;
        }
        Some(match value {
            Value::String(value) => ConfigValue::String(value.value().clone()),
            Value::Integer(value) => ConfigValue::Integer(*value.value()),
            Value::Float(value) => ConfigValue::Float(*value.value()),
            Value::Boolean(value) => ConfigValue::Boolean(*value.value()),
            Value::Datetime(value) => ConfigValue::Datetime(value.value().to_string()),
            Value::Array(values) => ConfigValue::Array(
                values
                    .iter()
                    .filter_map(|value| self.config_value(value, depth + 1))
                    .collect(),
            ),
            Value::InlineTable(table) => {
                let mut values = BTreeMap::new();
                for (key, value) in table.iter() {
                    if let Some(value) = self.config_value(value, depth + 1) {
                        values.insert(key.to_owned(), value);
                    }
                }
                ConfigValue::Table(values)
            }
        })
    }
}

/// Returns the declared `(index, subindex) -> bits` map for one device.
fn declared_entries(table: &dyn TableLike) -> BTreeMap<(u32, u8), u32> {
    let mut entries = BTreeMap::new();
    let Some(syncs) = table.get("syncs").and_then(Item::as_array_of_tables) else {
        return entries;
    };
    for sync in syncs {
        let Some(pdos) = sync.get("pdos").and_then(Item::as_array_of_tables) else {
            continue;
        };
        for pdo in pdos {
            let Some(items) = pdo.get("entries").and_then(Item::as_array_of_tables) else {
                continue;
            };
            for entry in items {
                let (Some(index), Some(subindex), Some(bits)) = (
                    entry.get("index").and_then(index_value),
                    entry.get("subindex").and_then(Item::as_integer),
                    entry.get("bits").and_then(Item::as_integer),
                ) else {
                    continue;
                };
                let Ok(subindex) = u8::try_from(subindex) else {
                    continue;
                };
                let Ok(bits) = u32::try_from(bits) else {
                    continue;
                };
                entries.insert((index, subindex), bits);
            }
        }
    }
    entries
}

/// Parses a PDO index or entry index written as an integer or hex string.
fn index_value(item: &Item) -> Option<u32> {
    if let Some(value) = item.as_integer() {
        return u32::try_from(value).ok();
    }
    let text = item.as_str()?;
    parse_identity(text)
}

/// Parses an integer, `0x`-prefixed hex, or bare hex identity string.
/// Whether `index` is a PDO assignment or mapping object.
///
/// The native PDO path owns these objects; a startup operation may never
/// address them (D-275).
#[must_use]
pub fn is_pdo_configuration_object(index: u16) -> bool {
    (0x1600..=0x17ff).contains(&index)
        || (0x1a00..=0x1bff).contains(&index)
        || (0x1c10..=0x1c2f).contains(&index)
}

fn parse_identity(text: &str) -> Option<u32> {
    let text = text.trim();
    let (digits, radix) = match text.strip_prefix("0x").or_else(|| text.strip_prefix("0X")) {
        Some(digits) => (digits, 16),
        None => (text, 10),
    };
    if digits.is_empty() {
        return None;
    }
    u32::from_str_radix(digits, radix).ok()
}

/// A stable sink identity shared by routes and bindings.
fn sink_key(endpoint: &ProfileEndpoint) -> String {
    match endpoint {
        ProfileEndpoint::PhysicalOutput {
            device, channel, ..
        } => {
            format!("output:{device}.{channel}")
        }
        ProfileEndpoint::PlcInput { variable, .. } => {
            format!("plc-input:{}", variable.to_ascii_uppercase())
        }
        ProfileEndpoint::PhysicalInput {
            device, channel, ..
        } => {
            // Sources are not sinks; the key is only used for diagnostics.
            format!("input:{device}.{channel}")
        }
        ProfileEndpoint::PlcOutput { variable, .. } => {
            format!("plc-output:{}", variable.to_ascii_uppercase())
        }
    }
}

fn describe_endpoint(endpoint: &ProfileEndpoint) -> String {
    match endpoint {
        ProfileEndpoint::PhysicalInput {
            device, channel, ..
        } => {
            format!("physical-input {device}.{channel}")
        }
        ProfileEndpoint::PhysicalOutput {
            device, channel, ..
        } => {
            format!("physical-output {device}.{channel}")
        }
        ProfileEndpoint::PlcInput { variable, .. } => format!("plc-input {variable}"),
        ProfileEndpoint::PlcOutput { variable, .. } => format!("plc-output {variable}"),
    }
}

fn render_keys(keys: &[&str]) -> String {
    keys.iter()
        .map(|key| format!("`{key}`"))
        .collect::<Vec<_>>()
        .join(", ")
}

#[cfg(test)]
mod tests {
    use super::*;

    const DEVICE: &str = r#"
[device.diewu]
master = 0
alias = 0
position = 0
vendor = "0x00000b95"
product = "0x00010200"
revision = 1
serial = 305419896
mode = "production"
recovery-cycles = 3

[[device.diewu.syncs]]
index = 0
direction = "output"
watchdog = "enable"

[[device.diewu.syncs.pdos]]
index = "0x1a00"

[[device.diewu.syncs.pdos.entries]]
index = "0x3101"
subindex = 1
bits = 8

[[device.diewu.pdo-channels]]
name = "OUT0"
entry = { index = "0x3101", subindex = 1 }
bit = 0
width = 8

[[device.diewu.startup]]
id = "mode-select"
action = "write"
index = "0x6060"
subindex = 0
type = "unsigned"
value = "8"
width = 8
state = "preop"
verify = "required"
timeout-ms = 1000
"#;

    fn file() -> FileId {
        FileId::new(0)
    }

    #[test]
    fn parses_a_device_tree_and_routes() {
        let text = format!(
            "{DEVICE}\n\
             [[routes]]\n\
             source = {{ kind = \"physical-input\", device = \"diewu\", channel = \"IN0\" }}\n\
             sinks = [\n\
               {{ kind = \"plc-input\", variable = \"Main.In0\" }},\n\
               {{ kind = \"physical-output\", device = \"diewu\", channel = \"OUT1\" }},\n\
             ]\n"
        );
        let profile = parse_profile(&text, file()).expect("valid profile");
        assert_eq!(profile.devices.len(), 1);
        assert_eq!(profile.devices[0].name, "diewu");
        let ConfigValue::Table(table) = &profile.devices[0].config else {
            panic!("device config is not a table");
        };
        assert_eq!(table.get("master"), Some(&ConfigValue::Integer(0)));
        assert_eq!(
            table.get("serial"),
            Some(&ConfigValue::Integer(305_419_896)),
            "the optional serial instance check is persisted"
        );
        assert_eq!(
            table.get("mode"),
            Some(&ConfigValue::String("production".to_owned()))
        );
        let Some(ConfigValue::Array(startup)) = table.get("startup") else {
            panic!("startup plan is not an array");
        };
        assert_eq!(startup.len(), 1);
        let ConfigValue::Table(operation) = &startup[0] else {
            panic!("startup operation is not a table");
        };
        assert_eq!(
            operation.get("value"),
            Some(&ConfigValue::String("8".to_owned())),
            "a startup value is a string interpreted by its type"
        );
        assert_eq!(
            operation.get("timeout-ms"),
            Some(&ConfigValue::Integer(1000))
        );
        let Some(ConfigValue::Array(channels)) = table.get("pdo-channels") else {
            panic!("pdo-channels are not an array");
        };
        let ConfigValue::Table(channel) = &channels[0] else {
            panic!("channel is not a table");
        };
        assert_eq!(channel.get("width"), Some(&ConfigValue::Integer(8)));
        assert_eq!(profile.routes.len(), 1);
        assert!(matches!(
            profile.routes[0].source,
            ProfileEndpoint::PhysicalInput { .. }
        ));
        assert_eq!(profile.routes[0].sinks.len(), 2);
    }

    #[test]
    fn fans_out_but_rejects_fan_in() {
        let fan_out = format!(
            "{DEVICE}\n\
             [[routes]]\n\
             source = {{ kind = \"plc-output\", variable = \"Main.Out\" }}\n\
             sinks = [\n\
               {{ kind = \"physical-output\", device = \"diewu\", channel = \"OUT0\" }},\n\
               {{ kind = \"physical-output\", device = \"diewu\", channel = \"OUT1\" }},\n\
             ]\n"
        );
        parse_profile(&fan_out, file()).expect("fan-out is valid");

        let fan_in = format!(
            "{DEVICE}\n\
             [[routes]]\n\
             source = {{ kind = \"plc-output\", variable = \"Main.Out\" }}\n\
             sinks = [{{ kind = \"physical-output\", device = \"diewu\", channel = \"OUT0\" }}]\n\
             [[routes]]\n\
             source = {{ kind = \"plc-output\", variable = \"Main.Out2\" }}\n\
             sinks = [{{ kind = \"physical-output\", device = \"diewu\", channel = \"OUT0\" }}]\n"
        );
        let diagnostics = parse_profile(&fan_in, file()).expect_err("fan-in is rejected");
        assert!(
            diagnostics
                .iter()
                .any(|diagnostic| diagnostic.code == "STC-E-IO-BINDING-001"),
            "{diagnostics:?}"
        );
    }

    #[test]
    fn rejects_invalid_endpoint_pairs_and_shapes() {
        let cases = [
            // Physical input cannot be a sink.
            r#"
[[routes]]
source = { kind = "plc-output", variable = "Main.Out" }
sinks = [{ kind = "physical-input", device = "d", channel = "IN0" }]
"#,
            // PLC input cannot be a source.
            r#"
[[routes]]
source = { kind = "plc-input", variable = "Main.In" }
sinks = [{ kind = "plc-output", variable = "Main.Out" }]
"#,
            // A sink object with the wrong key set.
            r#"
[[routes]]
source = { kind = "plc-output", variable = "Main.Out" }
sinks = [{ kind = "physical-output", variable = "Main.Out" }]
"#,
            // Empty sink list.
            r#"
[[routes]]
source = { kind = "plc-output", variable = "Main.Out" }
sinks = []
"#,
        ];
        for text in cases {
            assert!(
                parse_profile(text, file()).is_err(),
                "accepted invalid route: {text}"
            );
        }
    }

    #[test]
    fn rejects_unknown_entries_and_bad_pdo_channels() {
        let undeclared = r#"
[device.diewu]
[[device.diewu.pdo-channels]]
name = "OUT0"
entry = { index = "0x3101", subindex = 1 }
bit = 0
"#;
        assert!(parse_profile(undeclared, file()).is_err());

        let outside = r#"
[device.diewu]
[[device.diewu.syncs]]
index = 0
direction = "output"
watchdog = "enable"
[[device.diewu.syncs.pdos]]
index = "0x1a00"
[[device.diewu.syncs.pdos.entries]]
index = "0x3101"
subindex = 1
bits = 8
[[device.diewu.pdo-channels]]
name = "OUT0"
entry = { index = "0x3101", subindex = 1 }
bit = 8
"#;
        assert!(parse_profile(outside, file()).is_err());
    }

    #[test]
    fn rejects_invalid_identity_checks_modes_and_startup_operations() {
        let cases = [
            (
                "serial = -1\n",
                "`serial` must be an integer in 0..=4294967295",
            ),
            (
                "serial = \"305419896\"\n",
                "`serial` must be an integer in 0..=4294967295",
            ),
            ("mode = \"\"\n", "`mode` must be a non-empty mode name"),
            ("mode = 1\n", "`mode` must be a non-empty mode name"),
            (
                "[[device.diewu.startup]]\nid = \"a\"\naction = \"read\"\nindex = \"0x6060\"\nsubindex = 0\ntype = \"unsigned\"\nvalue = \"8\"\nwidth = 8\nstate = \"preop\"\nverify = \"required\"\ntimeout-ms = 1000\n",
                "`action` must be `write` or `verify`",
            ),
            (
                "[[device.diewu.startup]]\nid = \"a\"\naction = \"write\"\nindex = \"0x1600\"\nsubindex = 0\ntype = \"unsigned\"\nvalue = \"8\"\nwidth = 8\nstate = \"preop\"\nverify = \"required\"\ntimeout-ms = 1000\n",
                "must not address PDO assignment/mapping object",
            ),
            (
                "[[device.diewu.startup]]\nid = \"a\"\naction = \"write\"\nindex = \"0x6060\"\nsubindex = 0\ntype = \"float\"\nvalue = \"8\"\nwidth = 8\nstate = \"preop\"\nverify = \"required\"\ntimeout-ms = 1000\n",
                "`type` must be one of",
            ),
            (
                "[[device.diewu.startup]]\nid = \"a\"\naction = \"write\"\nindex = \"0x6060\"\nsubindex = 0\ntype = \"unsigned\"\nvalue = 8\nwidth = 8\nstate = \"preop\"\nverify = \"required\"\ntimeout-ms = 1000\n",
                "`value` must be a string interpreted by its `type`",
            ),
            (
                "[[device.diewu.startup]]\nid = \"a\"\naction = \"write\"\nindex = \"0x6060\"\nsubindex = 0\ntype = \"unsigned\"\nvalue = \"8\"\nwidth = 8\nstate = \"op\"\nverify = \"required\"\ntimeout-ms = 1000\n",
                "`state` must be `preop` or `safeop`",
            ),
            (
                "[[device.diewu.startup]]\nid = \"a\"\naction = \"verify\"\nindex = \"0x6060\"\nsubindex = 0\ntype = \"unsigned\"\nvalue = \"8\"\nwidth = 8\nstate = \"preop\"\nverify = \"none\"\ntimeout-ms = 1000\n",
                "`verify` must read back the object when `action = \"verify\"`",
            ),
            (
                "[[device.diewu.startup]]\nid = \"a\"\naction = \"write\"\nindex = \"0x6060\"\nsubindex = 0\ntype = \"unsigned\"\nvalue = \"8\"\nwidth = 64\nstate = \"preop\"\nverify = \"required\"\ntimeout-ms = 1000\n",
                "`width` must be an integer of 8, 16 or 32 bits",
            ),
            (
                "[[device.diewu.startup]]\nid = \"a\"\naction = \"write\"\nindex = \"0x6060\"\nsubindex = 0\ntype = \"unsigned\"\nvalue = \"8\"\nwidth = 8\nstate = \"preop\"\nverify = \"required\"\ntimeout-ms = 0\n",
                "`timeout-ms`",
            ),
            (
                "[[device.diewu.startup]]\nid = \"a\"\naction = \"write\"\nindex = \"0x6060\"\nsubindex = 0\ntype = \"unsigned\"\nvalue = \"8\"\nwidth = 8\nstate = \"preop\"\nverify = \"required\"\ntimeout-ms = 1000\n\n[[device.diewu.startup]]\nid = \"a\"\naction = \"write\"\nindex = \"0x6061\"\nsubindex = 0\ntype = \"unsigned\"\nvalue = \"9\"\nwidth = 8\nstate = \"preop\"\nverify = \"required\"\ntimeout-ms = 1000\n",
                "more than once",
            ),
            (
                "[[device.diewu.startup]]\nid = \"a\"\naction = \"write\"\nindex = \"0x6060\"\nsubindex = 0\ntype = \"unsigned\"\nvalue = \"8\"\nwidth = 8\nstate = \"preop\"\nverify = \"required\"\ntimeout-ms = 1000\nextra = 1\n",
                "unknown key `extra`",
            ),
            (
                "[[device.diewu.pdo-channels]]\nname = \"OUT0\"\nentry = { index = \"0x3101\", subindex = 1 }\nbit = 4\nwidth = 8\n",
                "`width` must be an integer in 1..=8 that fits beside its `bit`",
            ),
        ];
        let base = DEVICE
            .replace("serial = 305419896\n", "")
            .replace("mode = \"production\"\n", "");
        for (addition, needle) in cases {
            let text = if addition.starts_with("[[") {
                format!("{base}\n{addition}")
            } else {
                base.replace("[device.diewu]\n", &format!("[device.diewu]\n{addition}"))
            };
            let diagnostics = parse_profile(&text, file())
                .expect_err(&format!("accepted invalid phase-five profile: {addition}"));
            assert!(
                diagnostics
                    .iter()
                    .any(|diagnostic| diagnostic.code == "STC-E-PROJECT-009"
                        && diagnostic.message.contains(needle)),
                "missing `{needle}` for {addition}: {diagnostics:?}"
            );
        }
    }

    #[test]
    fn rejects_duplicate_entries_and_device_keys() {
        let duplicate = r#"
[device.diewu]
[[device.diewu.syncs]]
index = 0
direction = "output"
watchdog = "enable"
[[device.diewu.syncs.pdos]]
index = "0x1a00"
[[device.diewu.syncs.pdos.entries]]
index = "0x3101"
subindex = 1
bits = 8
[[device.diewu.syncs.pdos.entries]]
index = "0x3101"
subindex = 1
bits = 16
"#;
        assert!(parse_profile(duplicate, file()).is_err());

        let unknown = "[device.diewu]\nmaster = 0\nnonsense = 1\n";
        assert!(parse_profile(unknown, file()).is_err());
    }

    #[test]
    fn normalizes_hex_identities_and_parses_inline_tables() {
        let text = r#"
[device.diewu]
vendor = "0x00000b95"
product = 66048
revision = "1"
dc = { assign-activate = 768, sync0-cycle = 1000000 }
"#;
        let profile = parse_profile(text, file()).expect("valid device");
        let ConfigValue::Table(table) = &profile.devices[0].config else {
            panic!("device config is not a table");
        };
        assert_eq!(
            table.get("vendor"),
            Some(&ConfigValue::String("0x00000b95".into()))
        );
        let Some(ConfigValue::Table(dc)) = table.get("dc") else {
            panic!("dc is not a table");
        };
        assert_eq!(dc.get("assign-activate"), Some(&ConfigValue::Integer(768)));
    }

    #[test]
    fn rejects_boolean_and_out_of_range_assign_activate() {
        for value in ["true", "false", "65536", "-1", "\"768\""] {
            let text = format!("[device.diewu]\ndc = {{ assign-activate = {value} }}\n");
            let diagnostics = parse_profile(&text, file()).expect_err("invalid assign-activate");
            assert!(
                diagnostics
                    .iter()
                    .any(|diagnostic| diagnostic.code == "STC-E-PROJECT-009"
                        && diagnostic.message.contains("0..=65535")),
                "assign-activate = {value}: {diagnostics:?}"
            );
        }

        for value in ["0", "65535"] {
            let text = format!("[device.diewu]\ndc = {{ assign-activate = {value} }}\n");
            parse_profile(&text, file()).expect("valid assign-activate");
        }
    }

    #[test]
    fn rejects_malformed_toml() {
        let diagnostics = parse_profile("[device.", file()).expect_err("invalid TOML");
        assert_eq!(diagnostics[0].code, "STC-E-PROJECT-001");
    }

    #[test]
    fn accepts_modbus_device_keys() {
        let text = r#"
[device.mb]
bind = ["127.0.0.1:502", "[::1]:1502"]
unit = 247
max-connections = 128
idle-timeout = "1h"
word-order = "low-first"

[[device.mb.channels]]
name = "coil"
table = "coil"
address = 0

[[device.mb.channels]]
name = "reg"
table = "holding-register"
address = 65535
byte = "high"

[[device.mb.channels]]
name = "wide"
table = "input-register"
address = 10
word-order = "cdab"

[[device.mb.channels]]
name = "explicit"
table = "holding-register"
address = 20
word-order = [3, 2, 1, 0]
"#;
        let profile = parse_profile(text, file()).expect("valid Modbus profile");
        assert_eq!(profile.devices.len(), 1);
        let ConfigValue::Table(table) = &profile.devices[0].config else {
            panic!("device config is not a table");
        };
        assert_eq!(table.get("unit"), Some(&ConfigValue::Integer(247)));
        assert_eq!(
            table.get("max-connections"),
            Some(&ConfigValue::Integer(128))
        );
        assert_eq!(
            table.get("bind"),
            Some(&ConfigValue::Array(vec![
                ConfigValue::String("127.0.0.1:502".into()),
                ConfigValue::String("[::1]:1502".into()),
            ]))
        );
        let Some(ConfigValue::Array(channels)) = table.get("channels") else {
            panic!("channels are not an array");
        };
        assert_eq!(channels.len(), 4);
        let ConfigValue::Table(wide) = &channels[2] else {
            panic!("channel is not a table");
        };
        assert_eq!(
            wide.get("word-order"),
            Some(&ConfigValue::String("cdab".into()))
        );
        let ConfigValue::Table(explicit) = &channels[3] else {
            panic!("channel is not a table");
        };
        assert_eq!(
            explicit.get("word-order"),
            Some(&ConfigValue::Array(vec![
                ConfigValue::Integer(3),
                ConfigValue::Integer(2),
                ConfigValue::Integer(1),
                ConfigValue::Integer(0),
            ]))
        );

        // Boundary values are accepted.
        for text in [
            "[device.mb]\nbind = [\"127.0.0.1:0\"]\nunit = 1\nmax-connections = 1\nidle-timeout = \"1ns\"\n",
            "[device.mb]\nbind = [\"127.0.0.1:1\"]\nunit = 247\nmax-connections = 128\nidle-timeout = \"5m\"\n",
        ] {
            parse_profile(text, file()).expect("valid boundary values");
        }
    }

    #[test]
    fn rejects_invalid_modbus_device_keys() {
        let cases = [
            (
                "[device.mb]\nbind = \"127.0.0.1:502\"\n",
                "`bind` must be an array",
            ),
            ("[device.mb]\nbind = []\n", "at least one address"),
            (
                "[device.mb]\nbind = [\"localhost:502\"]\n",
                "literal address:port",
            ),
            (
                "[device.mb]\nbind = [\"127.0.0.1\"]\n",
                "literal address:port",
            ),
            ("[device.mb]\nbind = [\"  \"]\n", "literal address:port"),
            (
                "[device.mb]\nbind = [\"127.0.0.1:502\"]\nunit = 0\n",
                "1..=247",
            ),
            (
                "[device.mb]\nbind = [\"127.0.0.1:502\"]\nunit = 248\n",
                "1..=247",
            ),
            (
                "[device.mb]\nbind = [\"127.0.0.1:502\"]\nunit = \"7\"\n",
                "1..=247",
            ),
            (
                "[device.mb]\nbind = [\"127.0.0.1:502\"]\nmax-connections = 0\n",
                "1..=128",
            ),
            (
                "[device.mb]\nbind = [\"127.0.0.1:502\"]\nmax-connections = 129\n",
                "1..=128",
            ),
            (
                "[device.mb]\nbind = [\"127.0.0.1:502\"]\nidle-timeout = \"0s\"\n",
                "positive duration",
            ),
            (
                "[device.mb]\nbind = [\"127.0.0.1:502\"]\nidle-timeout = \"5\"\n",
                "positive duration",
            ),
            (
                "[device.mb]\nbind = [\"127.0.0.1:502\"]\nword-order = \"middle-first\"\n",
                "`word-order`",
            ),
            (
                "[device.mb]\nbind = [\"127.0.0.1:502\"]\nchannels = 1\n",
                "`channels` must be an array",
            ),
            (
                "[device.mb]\nbind = [\"127.0.0.1:502\"]\n[[device.mb.channels]]\ntable = \"coil\"\naddress = 0\n",
                "non-empty `name`",
            ),
            (
                "[device.mb]\nbind = [\"127.0.0.1:502\"]\n[[device.mb.channels]]\nname = \"x\"\ntable = \"register\"\naddress = 0\n",
                "`table` must be one of",
            ),
            (
                "[device.mb]\nbind = [\"127.0.0.1:502\"]\n[[device.mb.channels]]\nname = \"x\"\ntable = \"coil\"\naddress = 65536\n",
                "0..=65535",
            ),
            (
                "[device.mb]\nbind = [\"127.0.0.1:502\"]\n[[device.mb.channels]]\nname = \"x\"\ntable = \"coil\"\naddress = \"0\"\n",
                "0..=65535",
            ),
            (
                "[device.mb]\nbind = [\"127.0.0.1:502\"]\n[[device.mb.channels]]\nname = \"x\"\ntable = \"holding-register\"\naddress = 0\nbyte = \"middle\"\n",
                "`byte` must be",
            ),
            (
                "[device.mb]\nbind = [\"127.0.0.1:502\"]\n[[device.mb.channels]]\nname = \"x\"\ntable = \"holding-register\"\naddress = 0\nword-order = \"middle\"\n",
                "`word-order` must be one of",
            ),
            (
                "[device.mb]\nbind = [\"127.0.0.1:502\"]\n[[device.mb.channels]]\nname = \"x\"\ntable = \"holding-register\"\naddress = 0\nword-order = [-1, 0, 1, 2]\n",
                "non-negative integers",
            ),
            (
                "[device.mb]\nbind = [\"127.0.0.1:502\"]\n[[device.mb.channels]]\nname = \"x\"\ntable = \"coil\"\naddress = 0\nnope = 1\n",
                "unknown key `nope`",
            ),
        ];
        for (text, needle) in cases {
            let diagnostics = parse_profile(text, file())
                .expect_err(&format!("accepted invalid Modbus profile: {text}"));
            assert!(
                diagnostics
                    .iter()
                    .any(|diagnostic| diagnostic.code == "STC-E-PROJECT-009"
                        && diagnostic.message.contains(needle)),
                "missing `{needle}` for {text}: {diagnostics:?}"
            );
        }
    }

    #[test]
    fn accepts_a_valid_mqtt_profile() {
        let text = r#"
[device.broker0]
host = "broker.example"
port = 8883
client-id = "line1-plc"
keepalive = "30s"
clean-start = true
session-expiry = "1h"
connect-timeout = "5s"
reconnect-backoff = ["250ms", "1s", "5s"]
stale-timeout = "5s"
qos = 1
retain = false
tls = { ca-file = "io/ca.pem", server-name = "broker.example", verify = true,
        client-cert-file = "io/client.pem", client-key-file = "io/client.key" }
credentials = { username-file = "io/user", password-file = "io/pass" }
last-will = { topic = "line1/plc/status", payload-encoding = "utf8", payload = "offline",
              qos = 1, retain = true }

[[device.broker0.channels]]
name = "CmdStart"
direction = "input"
topic = "line1/plc/cmd/+"
payload-encoding = "bool"
qos = 0

[[device.broker0.channels]]
name = "Speed"
direction = "output"
topic = "line1/plc/speed"
payload-encoding = "float"
byte-order = "little-endian"
retain = true
"#;
        let profile = parse_profile(text, file()).expect("valid MQTT profile");
        assert_eq!(profile.devices.len(), 1);
        let ConfigValue::Table(table) = &profile.devices[0].config else {
            panic!("device config is not a table");
        };
        assert_eq!(table.get("port"), Some(&ConfigValue::Integer(8883)));
        assert_eq!(
            table.get("session-expiry"),
            Some(&ConfigValue::String("1h".into()))
        );
        let Some(ConfigValue::Array(channels)) = table.get("channels") else {
            panic!("channels are not an array");
        };
        assert_eq!(channels.len(), 2);
        let ConfigValue::Table(speed) = &channels[1] else {
            panic!("channel is not a table");
        };
        assert_eq!(
            speed.get("payload-encoding"),
            Some(&ConfigValue::String("float".into()))
        );
    }

    #[test]
    fn rejects_invalid_mqtt_device_and_channel_keys() {
        let cases = [
            ("[device.broker0]\nport = 0\n", "1..=65535"),
            ("[device.broker0]\nhost = \"\"\n", "`host` must be"),
            (
                "[device.broker0]\nkeepalive = \"0s\"\n",
                "whole-second duration",
            ),
            (
                "[device.broker0]\nsession-expiry = \"1.5s\"\n",
                "whole-second duration",
            ),
            ("[device.broker0]\nreconnect-backoff = []\n", "1..=20"),
            (
                "[device.broker0]\nreconnect-backoff = [\"0s\"]\n",
                "positive durations",
            ),
            ("[device.broker0]\nqos = 3\n", "`qos` must be 0, 1, or 2"),
            ("[device.broker0]\nretain = \"yes\"\n", "true or false"),
            (
                "[device.broker0]\ntls = { ca-file = \"io/ca.pem\", nope = 1 }\n",
                "unknown key `nope`",
            ),
            (
                "[device.broker0]\ntls = \"io/ca.pem\"\n",
                "must be an inline table",
            ),
            (
                "[device.broker0]\nlast-will = { topic = \"a/+\", payload = \"x\" }\n",
                "without wildcards",
            ),
            (
                "[device.broker0]\nlast-will = { topic = \"a\", payload = \"x\", \
                 payload-encoding = \"raw\" }\n",
                "must be `utf8`",
            ),
            (
                "[device.broker0]\n[[device.broker0.channels]]\nname = \"x\"\n",
                "needs `table`/`address`",
            ),
            (
                "[device.broker0]\n[[device.broker0.channels]]\nname = \"x\"\ntopic = \"t\"\n",
                "`payload-encoding` must be one of",
            ),
            (
                "[device.broker0]\n[[device.broker0.channels]]\nname = \"x\"\ntopic = \"t\"\n\
                 payload-encoding = \"json\"\n",
                "`payload-encoding` must be one of",
            ),
            (
                "[device.broker0]\n[[device.broker0.channels]]\nname = \"x\"\ntopic = \"t\"\n\
                 payload-encoding = \"uint\"\ndirection = \"inout\"\n",
                "`direction` must be one of",
            ),
            (
                "[device.broker0]\n[[device.broker0.channels]]\nname = \"x\"\ntopic = \"t\"\n\
                 payload-encoding = \"uint\"\nbyte-order = \"middle\"\n",
                "`byte-order` must be",
            ),
            (
                "[device.broker0]\n[[device.broker0.channels]]\nname = \"x\"\ntopic = \"t\"\n\
                 payload-encoding = \"uint\"\nqos = 5\n",
                "`qos` must be 0, 1, or 2",
            ),
        ];
        for (text, needle) in cases {
            let diagnostics = parse_profile(text, file())
                .expect_err(&format!("accepted invalid MQTT profile: {text}"));
            assert!(
                diagnostics
                    .iter()
                    .any(|diagnostic| diagnostic.code == "STC-E-PROJECT-009"
                        && diagnostic.message.contains(needle)),
                "missing `{needle}` for {text}: {diagnostics:?}"
            );
        }
    }

    fn profile_err(text: &str) {
        assert!(
            parse_profile(text, file()).is_err(),
            "profile accepted:\n{text}"
        );
    }

    const MINIMAL_DEVICE: &str = r#"
[device.diewu]
position = 0
vendor = "0x00000b95"
product = "0x00010200"
"#;

    #[test]
    fn the_retired_startup_timeout_is_rejected() {
        for key in ["startup-timeout", "startup_timeout"] {
            let text = format!("{MINIMAL_DEVICE}{key} = \"5s\"\n");
            let diagnostics = parse_profile(&text, file()).expect_err("retired key");
            assert!(
                diagnostics
                    .iter()
                    .any(|diagnostic| diagnostic.code == "STC-E-PROJECT-009"
                        && diagnostic.message.contains("is retired (D-278)")),
                "{diagnostics:?}"
            );
        }
    }

    #[test]
    fn device_field_mutations_are_rejected() {
        for text in [
            r#"
[device.diewu]
position = 0
vendor = "zzzz"
product = 2
"#,
            r#"
[device.diewu]
position = 0
vendor = -1
product = 2
"#,
            r#"
[device.diewu]
position = 0
vendor = 1
product = 2
revision = [1]
"#,
            r#"
[device.diewu]
position = 0
vendor = 1
product = 2
startup-timeout = "5s"
"#,
            r#"
[device.diewu]
position = 0
vendor = 1
product = 2
recovery-cycles = -1
"#,
        ] {
            profile_err(text);
        }
        assert!(parse_profile(MINIMAL_DEVICE, file()).is_ok());
    }

    #[test]
    fn sync_and_pdo_mutations_are_rejected() {
        for text in [
            r#"
[device.diewu]
position = 0
vendor = 1
product = 2
syncs = 5
"#,
            r#"
[device.diewu]
position = 0
vendor = 1
product = 2
[[device.diewu.syncs]]
index = "zero"
direction = "input"
"#,
            r#"
[device.diewu]
position = 0
vendor = 1
product = 2
[[device.diewu.syncs]]
index = 0
direction = "sideways"
"#,
            r#"
[device.diewu]
position = 0
vendor = 1
product = 2
[[device.diewu.syncs]]
index = 0
direction = "input"
watchdog = "on"
"#,
            r#"
[device.diewu]
position = 0
vendor = 1
product = 2
[[device.diewu.syncs]]
index = 0
direction = "input"
pdos = 5
"#,
            r#"
[device.diewu]
position = 0
vendor = 1
product = 2
[[device.diewu.syncs]]
index = 0
direction = "input"
[[device.diewu.syncs.pdos]]
index = "zzzz"
"#,
            r#"
[device.diewu]
position = 0
vendor = 1
product = 2
[[device.diewu.syncs]]
index = 0
direction = "input"
[[device.diewu.syncs.pdos]]
index = "0x1a00"
entries = 5
"#,
            r#"
[device.diewu]
position = 0
vendor = 1
product = 2
[[device.diewu.syncs]]
index = 0
direction = "input"
[[device.diewu.syncs.pdos]]
index = "0x1a00"
[[device.diewu.syncs.pdos.entries]]
index = "zzzz"
subindex = 1
bits = 8
"#,
            r#"
[device.diewu]
position = 0
vendor = 1
product = 2
[[device.diewu.syncs]]
index = 0
direction = "input"
[[device.diewu.syncs.pdos]]
index = "0x1a00"
[[device.diewu.syncs.pdos.entries]]
index = "0x3001"
subindex = 300
bits = 8
"#,
            r#"
[device.diewu]
position = 0
vendor = 1
product = 2
[[device.diewu.syncs]]
index = 0
direction = "input"
[[device.diewu.syncs.pdos]]
index = "0x1a00"
[[device.diewu.syncs.pdos.entries]]
index = "0x3001"
subindex = 1
bits = 0
"#,
        ] {
            profile_err(text);
        }
    }

    #[test]
    fn pdo_channel_mutations_are_rejected() {
        let device = r#"
[device.diewu]
position = 0
vendor = 1
product = 2
[[device.diewu.syncs]]
index = 0
direction = "input"
[[device.diewu.syncs.pdos]]
index = "0x1a00"
[[device.diewu.syncs.pdos.entries]]
index = "0x3001"
subindex = 1
bits = 16
"#;
        for tail in [
            r#"
[[device.diewu.pdo-channels]]
name = "IN0"
entry = { index = "0x3001", subindex = 1 }
bit = "zero"
"#,
            r#"
[[device.diewu.pdo-channels]]
name = ""
entry = { index = "0x3001", subindex = 1 }
bit = 0
"#,
            r#"
[[device.diewu.pdo-channels]]
name = "IN0"
entry = 5
bit = 0
"#,
            r#"
[[device.diewu.pdo-channels]]
name = "IN0"
entry = { index = "0x3001", subindex = 300 }
bit = 0
"#,
            r#"
[[device.diewu.pdo-channels]]
name = "IN0"
entry = { index = "zzzz", subindex = 1 }
bit = 0
"#,
            r#"
[[device.diewu.pdo-channels]]
name = "IN0"
entry = { index = "0x3001", subindex = 1 }
bit = 0
[[device.diewu.pdo-channels]]
name = "IN0"
entry = { index = "0x3001", subindex = 1 }
bit = 0
"#,
        ] {
            profile_err(&format!("{device}{tail}"));
        }
    }

    #[test]
    fn dc_and_route_mutations_are_rejected() {
        for text in [
            r#"
[device.diewu]
position = 0
vendor = 1
product = 2
dc = 5
"#,
            r#"
[device.diewu]
position = 0
vendor = 1
product = 2
[[device.diewu.dc]]
assign-activate = 1
"#,
            r#"
[device.diewu]
position = 0
vendor = 1
product = 2
[device.diewu.dc]
assign-activate = true
"#,
            r#"
[device.diewu]
position = 0
vendor = 1
product = 2
[device.diewu.dc]
assign-activate = 70000
"#,
            r#"
[device.diewu]
position = 0
vendor = 1
product = 2
[device.diewu.dc]
assign-activate = 1
sync0-shift = "x"
"#,
            r#"
[[routes]]
source = { kind = "bogus", variable = "Main.In" }
sinks = [{ kind = "plc-output", variable = "Main.Out" }]
"#,
            r#"
[[routes]]
source = { kind = "plc-output" }
sinks = [{ kind = "plc-output", variable = "Main.Out" }]
"#,
            r#"
[[routes]]
source = { kind = "plc-output", variable = "Main.Out" }
sinks = 5
"#,
            r#"
[[routes]]
source = { kind = "plc-output", variable = "Main.Out", extra = 1 }
sinks = [{ kind = "plc-output", variable = "Main.Out" }]
"#,
        ] {
            profile_err(text);
        }
    }
}

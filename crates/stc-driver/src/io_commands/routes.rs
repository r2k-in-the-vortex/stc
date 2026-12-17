//! One graph for explicit shorthand bindings, source hints and machine-profile routes.
use super::engineering::{DEFAULT_PROFILE, ProfileEdit};
use super::{
    DirectVariable, Engineering, Inventory, Invocation, IoAction, natural_cmp, output, parse, save,
};
use serde_json::json;
use stc_manifest::{ChannelRef, Manifest, ProfileEndpoint, ProfileRoute};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};
use toml_edit::{ArrayOfTables, DocumentMut, InlineTable, Item, Table, value};

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Node {
    Plc(String),
    Channel(String),
}
impl Node {
    pub fn name(&self) -> &str {
        match self {
            Self::Plc(n) | Self::Channel(n) => n,
        }
    }
    pub fn channel(&self) -> Option<&str> {
        if let Self::Channel(n) = self {
            Some(n)
        } else {
            None
        }
    }
    fn kind(&self, source: bool) -> &'static str {
        match (self, source) {
            (Self::Plc(_), true) => "plc-output",
            (Self::Plc(_), false) => "plc-input",
            (Self::Channel(_), true) => "physical-input",
            (Self::Channel(_), false) => "physical-output",
        }
    }
}
#[derive(Clone, Copy)]
enum Origin {
    Binding(usize),
    Route(usize, usize),
    Pragma,
}
struct Edge {
    source: Node,
    sink: Node,
    origin: Origin,
}
impl Edge {
    fn sort_name(&self) -> &str {
        self.shorthand().map_or(self.source.name(), |(id, _)| id)
    }
    fn contains(&self, n: &Node) -> bool {
        self.source == *n || self.sink == *n
    }
    fn shorthand(&self) -> Option<(&str, &str)> {
        match (&self.source, &self.sink) {
            (Node::Plc(v), Node::Channel(c)) | (Node::Channel(c), Node::Plc(v)) => Some((c, v)),
            _ => None,
        }
    }
}

pub(super) struct Graph<'a> {
    channels: &'a Inventory,
    vars: BTreeMap<String, &'a DirectVariable>,
    edges: Vec<Edge>,
    adjacent: BTreeMap<Node, Vec<Node>>,
}
impl<'a> Graph<'a> {
    pub fn new(
        project: &Manifest,
        channels: &'a Inventory,
        vars: &'a [DirectVariable],
        routes: &[ProfileRoute],
    ) -> Result<Self, String> {
        let mut graph = Self {
            channels,
            vars: BTreeMap::new(),
            edges: vec![],
            adjacent: BTreeMap::new(),
        };
        for v in vars {
            for name in &v.names {
                graph.vars.insert(name.to_ascii_lowercase(), v);
            }
        }
        let mut overridden = BTreeSet::new();
        let indexed = |device: &str, i: u32| -> Result<Node, String> {
            let channel = project
                .io
                .devices
                .iter()
                .find(|d| d.name == device)
                .and_then(|d| d.channels.get(i as usize))
                .ok_or_else(|| format!("unknown channel {i} on {device}"))?;
            Ok(Node::Channel(format!("{device}.{}", channel.name)))
        };
        for (i, b) in project.io.bindings.iter().enumerate() {
            let plc = graph.plc(&b.variable);
            overridden.insert(plc.clone());
            let channel = match &b.channel {
                Some(ChannelRef::Index(n)) => indexed(&b.device, *n)?,
                Some(ChannelRef::Name(name)) => Node::Channel(format!("{}.{name}", b.device)),
                None => continue,
            };
            let input = graph.variable(&plc).map_or_else(
                || channels[channel.name()].direction == "input",
                |v| v.direction == "input",
            );
            graph.push(
                if input {
                    (channel, plc)
                } else {
                    (plc, channel)
                },
                Origin::Binding(i),
            );
        }
        for v in vars {
            let plc = Node::Plc(v.name.clone());
            if !overridden.contains(&plc)
                && let Some((device, n)) = &v.hint
                && let Ok(channel) = indexed(device, *n)
            {
                graph.push(
                    if v.direction == "input" {
                        (channel, plc)
                    } else {
                        (plc, channel)
                    },
                    Origin::Pragma,
                );
            }
        }
        for (i, route) in routes.iter().enumerate() {
            let source = graph.profile_node(&route.source);
            for (j, sink) in route.sinks.iter().enumerate() {
                graph.push(
                    (source.clone(), graph.profile_node(sink)),
                    Origin::Route(i, j),
                );
            }
        }
        for peers in graph.adjacent.values_mut() {
            peers.sort_by(|a, b| natural_cmp(a.name(), b.name()));
        }
        Ok(graph)
    }
    fn push(&mut self, (source, sink): (Node, Node), origin: Origin) {
        self.adjacent
            .entry(source.clone())
            .or_default()
            .push(sink.clone());
        self.adjacent
            .entry(sink.clone())
            .or_default()
            .push(source.clone());
        self.edges.push(Edge {
            source,
            sink,
            origin,
        });
    }
    pub fn peers(&self, n: &Node) -> &[Node] {
        self.adjacent.get(n).map_or(&[], Vec::as_slice)
    }
    fn variable(&self, n: &Node) -> Option<&DirectVariable> {
        if let Node::Plc(name) = n {
            self.vars.get(&name.to_ascii_lowercase()).copied()
        } else {
            None
        }
    }
    fn plc(&self, name: &str) -> Node {
        Node::Plc(
            self.vars
                .get(&name.to_ascii_lowercase())
                .map_or(name, |v| &v.name)
                .to_owned(),
        )
    }
    fn profile_node(&self, e: &ProfileEndpoint) -> Node {
        match e {
            ProfileEndpoint::PhysicalInput {
                device, channel, ..
            }
            | ProfileEndpoint::PhysicalOutput {
                device, channel, ..
            } => Node::Channel(format!("{device}.{channel}")),
            ProfileEndpoint::PlcInput { variable, .. }
            | ProfileEndpoint::PlcOutput { variable, .. } => self.plc(variable),
        }
    }
    fn resolve(&self, arg: &str, removing: bool) -> Result<Node, String> {
        let (name, physical) = if let Some(s) = arg.strip_prefix("plc:") {
            (s, Some(false))
        } else if let Some(s) = arg.strip_prefix("channel:") {
            (s, Some(true))
        } else {
            (arg, None)
        };
        let plc = self.plc(name);
        let channel = Node::Channel(name.into());
        let valid = |n: &Node| removing && self.adjacent.contains_key(n);
        match (
            physical != Some(true) && (self.variable(&plc).is_some() || valid(&plc)),
            physical != Some(false) && (self.channels.contains_key(name) || valid(&channel)),
        ) {
            (true, false) => Ok(plc),
            (false, true) => Ok(channel),
            (true, true) => Err(format!(
                "ambiguous endpoint {name}; use plc:{name} or channel:{name}"
            )),
            _ => Err(format!(
                "unknown I/O endpoint {arg}; see `stc io list --flat` and `stc io variables --flat`"
            )),
        }
    }
    fn endpoint(&self, n: &Node, source: bool) -> Result<u64, String> {
        let (direction, width) = match n {
            Node::Channel(id) => {
                let c = self
                    .channels
                    .get(id)
                    .ok_or_else(|| format!("unknown physical channel {id}"))?;
                (c.direction, u64::from(c.width))
            }
            Node::Plc(name) => {
                let v = self
                    .variable(n)
                    .ok_or_else(|| format!("unknown PLC variable {name}"))?;
                (v.direction, v.width)
            }
        };
        let want_input = source == matches!(n, Node::Channel(_));
        if direction != "inout" && (direction == "input") != want_input {
            return Err(format!(
                "{} cannot be a {}",
                n.name(),
                if source { "source" } else { "sink" }
            ));
        }
        Ok(width)
    }
    fn pair(&self, a: &Node, b: &Node) -> Result<(), String> {
        let source = self.endpoint(a, true)?;
        let sink = self.endpoint(b, false)?;
        if source != sink {
            return Err(format!(
                "width mismatch: {} is {source} bits, {} is {sink} bits",
                a.name(),
                b.name()
            ));
        }
        Ok(())
    }
    fn sink_key(&self, n: &Node) -> String {
        self.variable(n).map_or_else(
            || format!("channel:{}", n.name()),
            |v| format!("input:{}", v.offset),
        )
    }
    pub fn validate(&self) -> Result<(), String> {
        let mut sinks = BTreeSet::new();
        for e in &self.edges {
            self.pair(&e.source, &e.sink)?;
            if !sinks.insert(self.sink_key(&e.sink)) {
                return Err(format!("{} has multiple sources", e.sink.name()));
            }
        }
        Ok(())
    }
    fn bind(&self, args: &[String]) -> Result<Edge, String> {
        let mut a = self.resolve(&args[1], false)?;
        let mut b = self.resolve(&args[2], false)?;
        if self.endpoint(&a, true).is_err() || self.endpoint(&b, false).is_err() {
            std::mem::swap(&mut a, &mut b)
        }
        self.pair(&a, &b)?;
        if a == b {
            return Err("cannot connect an endpoint to itself".into());
        }
        let sink = self.sink_key(&b);
        if let Some(old) = self.edges.iter().find(|e| self.sink_key(&e.sink) == sink) {
            return Err(format!(
                "{} already driven by {}; unbind that connection first",
                b.name(),
                old.source.name()
            ));
        }
        // Use the existing shorthand for the first physical/PLC connection.
        // All additional fan-out edges live in the machine profile.
        let shorthand = a.channel().is_some() != b.channel().is_some() && self.peers(&a).is_empty();
        Ok(Edge {
            source: a,
            sink: b,
            origin: if shorthand {
                Origin::Binding(0)
            } else {
                Origin::Route(0, 0)
            },
        })
    }
    fn unbind(&self, args: &[String]) -> Result<&Edge, String> {
        let a = self.resolve(&args[1], true)?;
        let b = args.get(2).map(|s| self.resolve(s, true)).transpose()?;
        let mut matches = self
            .edges
            .iter()
            .filter(|e| e.contains(&a) && b.as_ref().is_none_or(|b| b != &a && e.contains(b)));
        let e = matches.next().ok_or("no matching connection")?;
        if matches.next().is_some() {
            return Err(
                "multiple connections; use `stc io unbind <source> <sink>` to remove one".into(),
            );
        }
        if matches!(e.origin, Origin::Pragma) {
            return Err("this connection comes from a source stc:io pragma; remove that pragma in the PLC source".into());
        }
        Ok(e)
    }
    pub fn print(
        &self,
        inv: &Invocation,
        root: &str,
        members: &BTreeMap<&str, &str>,
    ) -> Result<(), String> {
        let json_mode = inv.format.is_json();
        let o = &inv.io;
        let query = o.search.as_ref().map(|s| s.to_lowercase());
        let mut edges = self
            .edges
            .iter()
            .filter(|e| {
                let ends = [&e.source, &e.sink];
                if let Some(q) = &query
                    && !ends.iter().any(|n| {
                        n.name().to_lowercase().contains(q)
                            || self.variable(n).is_some_and(|v| {
                                v.address.to_lowercase().contains(q)
                                    || v.ty.to_lowercase().contains(q)
                            })
                    })
                {
                    return false;
                }
                let physical = ends.iter().any(|n| n.channel().is_some());
                ends.iter().any(|n| {
                    let id = n.channel();
                    if physical && id.is_none() {
                        return false;
                    }
                    let group = id.and_then(|id| members.get(id)).copied().unwrap_or("");
                    let channel = id.and_then(|id| self.channels.get(id));
                    let direction = channel
                        .map(|c| c.direction)
                        .or_else(|| self.variable(n).map(|v| v.direction));
                    super::under(group, root)
                        && (!o.ungrouped || group.is_empty())
                        && o.device
                            .as_ref()
                            .is_none_or(|s| channel.is_some_and(|c| c.device == *s))
                        && o.backend
                            .as_ref()
                            .is_none_or(|s| channel.is_some_and(|c| c.kind == *s))
                        && o.direction.as_deref().is_none_or(|s| direction == Some(s))
                })
            })
            .collect::<Vec<_>>();
        edges.sort_by(|a, b| {
            natural_cmp(a.sort_name(), b.sort_name())
                .then_with(|| natural_cmp(a.source.name(), b.source.name()))
                .then_with(|| natural_cmp(a.sink.name(), b.sink.name()))
        });
        if !json_mode && edges.is_empty() {
            if !self.edges.is_empty() {
                return output("No connections match these filters.");
            }
            return output(
                "No project I/O bindings yet.\nList PLC variables with `stc io variables` and channels with `stc io list`.\nConnect them with `stc io bind <device.channel> <variable>` or `stc io bind <source> <sink>`.",
            );
        }
        let mut rows = Vec::new();
        for e in edges {
            let source = e.source.name();
            let sink = e.sink.name();
            let origin = match e.origin {
                Origin::Binding(_) => "binding",
                Origin::Route(..) => "route",
                Origin::Pragma => "pragma",
            };
            if json_mode {
                let (channel, variable) = e.shorthand().unzip();
                rows.push(json!({"source":source,"sink":sink,"source_kind":e.source.kind(true),"sink_kind":e.sink.kind(false),"origin":origin,"channel":channel,"variable":variable}));
            } else {
                output(format_args!("{source:<32} -> {sink:<32} {origin}"))?
            }
        }
        if json_mode {
            output(json!(rows))?
        }
        Ok(())
    }
}

// Write one edge per new route. This keeps independently authored route
// arrays, including their comments and sibling sinks, out of the write path.
fn endpoint_table(node: &Node, source: bool, channels: &Inventory) -> InlineTable {
    let mut t = InlineTable::new();
    t.insert("kind", node.kind(source).into());
    match node {
        Node::Plc(name) => {
            t.insert("variable", name.as_str().into());
        }
        Node::Channel(id) => {
            let channel = &channels[id];
            t.insert("device", channel.device.as_str().into());
            t.insert("channel", channel.name.as_str().into());
        }
    }
    t
}

fn edit_route(
    text: &mut String,
    edge: &Edge,
    channels: &Inventory,
    adding: bool,
) -> Result<(), String> {
    if adding {
        if !text.is_empty() && !text.ends_with('\n') {
            text.push('\n')
        }
        text.push_str(&format!(
            "\n[[routes]]\nsource = {}\nsinks = [{}]\n",
            endpoint_table(&edge.source, true, channels),
            endpoint_table(&edge.sink, false, channels)
        ));
    } else if let Origin::Route(i, j) = edge.origin {
        let before = stc_manifest::parse_profile(text, stc_span::FileId::new(0))
            .map_err(|e| e[0].message.clone())?;
        let doc = toml_edit::Document::parse(text.as_str()).map_err(|e| e.to_string())?;
        let route = doc
            .get("routes")
            .and_then(Item::as_array_of_tables)
            .and_then(|a| a.get(i))
            .ok_or("missing route")?;
        let sinks = route
            .get("sinks")
            .and_then(Item::as_array)
            .ok_or("missing route sinks")?;
        if sinks.len() == 1 {
            // A TOML table span covers its header. Include both assignments
            // but leave leading/trailing comments and adjacent device blocks intact.
            let mut range = route.span().ok_or("missing route span")?;
            for (_, item) in route.iter() {
                range.end = range
                    .end
                    .max(item.span().ok_or("missing endpoint span")?.end);
                if let Some(table) = item.as_table() {
                    for (_, field) in table.iter() {
                        range.end = range.end.max(field.span().ok_or("missing field span")?.end);
                    }
                }
            }
            text.replace_range(range, "");
        } else {
            let range = sinks.span().ok_or("missing sinks span")?;
            let mut doc = doc.into_mut();
            let array = doc["routes"][i]["sinks"].as_array_mut().unwrap();
            array.remove(j);
            text.replace_range(range, &array.to_string());
        }
        let after = stc_manifest::parse_profile(text, stc_span::FileId::new(0))
            .map_err(|e| e[0].message.clone())?;
        let devices = |p: stc_manifest::Profile| {
            p.devices
                .into_iter()
                .map(|d| (d.name, d.config))
                .collect::<Vec<_>>()
        };
        if devices(before) != devices(after) {
            return Err("cannot isolate route without modifying device configuration".into());
        }
        return Ok(());
    }
    stc_manifest::parse_profile(text, stc_span::FileId::new(0))
        .map_err(|e| e[0].message.clone())?;
    Ok(())
}

fn edit_shorthand(
    io: &mut dyn toml_edit::TableLike,
    edge: &Edge,
    channels: &Inventory,
    adding: bool,
) -> Result<(), String> {
    let (id, variable) = edge
        .shorthand()
        .ok_or("expected one channel and one PLC variable")?;
    let channel = &channels[id];
    if !io.contains_key("bindings") {
        io.insert("bindings", Item::ArrayOfTables(ArrayOfTables::new()));
    }
    let bindings = io.get_mut("bindings").unwrap();
    if adding {
        let fields = [
            ("variable", variable),
            ("device", channel.device.as_str()),
            ("channel", channel.name.as_str()),
            (
                "direction",
                if edge.source.channel().is_some() {
                    "input"
                } else {
                    "output"
                },
            ),
        ];
        if let Some(tables) = bindings.as_array_of_tables_mut() {
            let mut entry = Table::new();
            for (k, v) in fields {
                entry.insert(k, value(v));
            }
            tables.push(entry);
        } else if let Some(array) = bindings.as_array_mut() {
            let mut entry = InlineTable::new();
            for (k, v) in fields {
                entry.insert(k, v.into());
            }
            array.push(entry);
        } else {
            return Err("invalid io.bindings".into());
        }
    } else if let Origin::Binding(index) = edge.origin {
        if let Some(tables) = bindings.as_array_of_tables_mut() {
            tables.remove(index);
        } else if let Some(array) = bindings.as_array_mut() {
            array.remove(index);
        } else {
            return Err("invalid io.bindings".into());
        }
    }
    Ok(())
}

fn profile_edit(root: &Path, manifest: &Manifest) -> Result<ProfileEdit, String> {
    let file = manifest
        .io
        .config
        .as_deref()
        .ok_or("missing profile path")?;
    let path = root.join(file);
    if !path.try_exists().map_err(|e| e.to_string())? {
        if file != DEFAULT_PROFILE {
            return Err(format!("missing machine profile {file}"));
        }
        return Ok(ProfileEdit {
            path,
            original: None,
            updated: String::new(),
        });
    }
    let loaded = stc_manifest::load_project_profile(root, manifest)
        .map_err(|e| e.message)?
        .unwrap();
    Ok(ProfileEdit {
        path: loaded.path,
        original: Some(loaded.text.clone()),
        updated: loaded.text,
    })
}

impl Graph<'_> {
    pub fn edit(
        &self,
        inv: &Invocation,
        text: &str,
        manifest: &Path,
        engineering: Option<&Engineering>,
        root: &Path,
    ) -> Result<(), String> {
        let adding = inv.io.action == Some(IoAction::Bind);
        let created;
        let edge = if adding {
            created = self.bind(&inv.paths)?;
            &created
        } else {
            self.unbind(&inv.paths)?
        };
        let mut doc = text.parse::<DocumentMut>().map_err(|e| e.to_string())?;
        let import = engineering.filter(|eng| {
            adding
                && [&edge.source, &edge.sink]
                    .into_iter()
                    .any(|n| n.channel().is_some_and(|id| eng.owns(&self.channels[id])))
        });
        if let Some(eng) = import {
            eng.declare(&mut doc)?
        }
        if !doc.contains_key("io") {
            doc.insert("io", Item::Table(Table::new()));
        }
        let io = doc
            .get_mut("io")
            .and_then(Item::as_table_like_mut)
            .ok_or("expected [io]")?;
        let route = matches!(edge.origin, Origin::Route(..));
        if route {
            if !io.contains_key("config") {
                if root.join(DEFAULT_PROFILE).exists() {
                    return Err(format!(
                        "select the existing {DEFAULT_PROFILE} with [io].config before adding routes"
                    ));
                }
                io.insert("config", value(DEFAULT_PROFILE));
            }
        } else {
            edit_shorthand(io, edge, self.channels, adding)?;
        }
        let updated = doc.to_string();
        let parsed = parse(&updated)?;
        let mut profile = if let Some(eng) = import {
            eng.profile(root, &parsed)?
        } else {
            None
        };
        if route {
            if profile.is_none() {
                profile = Some(profile_edit(root, &parsed)?)
            }
            let edit = profile.as_mut().unwrap();
            edit_route(&mut edit.updated, edge, self.channels, adding)?;
        }
        if let Some(edit) = profile {
            edit.commit(manifest, &updated)?;
            if !inv.format.is_json() {
                output(format_args!(
                    "updated machine profile {}",
                    parsed.io.config.as_deref().unwrap()
                ))?;
            }
        } else {
            save(manifest, &updated)?
        }
        if !inv.format.is_json() && updated != text {
            output(format_args!("updated {}", manifest.display()))?
        }
        Ok(())
    }
}

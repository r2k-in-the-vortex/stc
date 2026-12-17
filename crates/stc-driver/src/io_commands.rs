//! Project-only I/O inventory. No runtime or driver is opened here.
mod engineering;
mod routes;
use crate::cli::{Invocation, IoAction, IoOptions};
use engineering::Engineering;
use serde_json::json;
use stc_manifest::{ConfigValue, Manifest};
use stc_span::FileId;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::Write,
    path::Path,
};

use std::cmp::Ordering;

// Compare digit runs by magnitude without converting to a fixed-width integer.
// Keep ordinary text case sensitive, and use shorter padding to break numeric ties.
fn natural_cmp(left: &str, right: &str) -> Ordering {
    let (mut a, mut b) = (left.as_bytes(), right.as_bytes());
    let mut padding = Ordering::Equal;
    while let (Some(x), Some(y)) = (a.first(), b.first()) {
        if x.is_ascii_digit() && y.is_ascii_digit() {
            let end = |s: &[u8]| {
                s.iter()
                    .position(|c| !c.is_ascii_digit())
                    .unwrap_or(s.len())
            };
            let (an, ar) = a.split_at(end(a));
            let (bn, br) = b.split_at(end(b));
            padding = padding.then(an.len().cmp(&bn.len()));
            let av = &an[an.iter().take_while(|c| **c == b'0').count()..];
            let bv = &bn[bn.iter().take_while(|c| **c == b'0').count()..];
            let order = av.len().cmp(&bv.len()).then_with(|| av.cmp(bv));
            if order != Ordering::Equal {
                return order;
            }
            (a, b) = (ar, br);
        } else {
            if x != y {
                return x.cmp(y);
            }
            a = &a[1..];
            b = &b[1..];
        }
    }
    a.len().cmp(&b.len()).then(padding)
}

fn path_cmp(a: &[String], b: &[String]) -> Ordering {
    for (left, right) in a.iter().zip(b) {
        let order = natural_cmp(left, right);
        if order != Ordering::Equal {
            return order;
        }
    }
    a.len().cmp(&b.len())
}

type Groups = BTreeMap<String, BTreeSet<String>>;
type Inventory = BTreeMap<String, Channel>;
struct Channel {
    device: String,
    name: String,
    kind: String,
    connection: Option<String>,
    direction: &'static str,
    width: u32,

    declared: bool,
}

fn connection(config: Option<&ConfigValue>, profile: Option<&ConfigValue>) -> Option<String> {
    let get = |key: &str| {
        [profile, config]
            .into_iter()
            .flatten()
            .find_map(|c| match c {
                ConfigValue::Table(t) => t.get(key),
                _ => None,
            })
    };
    if let Some(ConfigValue::Integer(n)) = get("master") {
        return Some(format!("Master {n}"));
    }
    if let Some(ConfigValue::String(host)) = get("host") {
        return Some(match get("port") {
            Some(ConfigValue::Integer(port)) => format!("{host}:{port}"),
            _ => host.clone(),
        });
    }
    match get("bind") {
        Some(ConfigValue::String(s)) => Some(s.clone()),
        Some(ConfigValue::Array(a)) => {
            let names = a
                .iter()
                .filter_map(|x| {
                    if let ConfigValue::String(s) = x {
                        Some(s.as_str())
                    } else {
                        None
                    }
                })
                .collect::<Vec<_>>();
            (!names.is_empty()).then(|| names.join(", "))
        }
        _ => None,
    }
}

fn inventory(
    project: &Manifest,
    root: &Path,
    action: IoAction,
) -> Result<(Inventory, Vec<stc_manifest::ProfileRoute>), String> {
    let io = &project.io;
    let mut routes = Vec::new();
    let mut profiles = BTreeMap::new();
    // An engineering document can be browsed before the machine profile exists.
    if let Some(file) = &io.config
        && (action == IoAction::Validate
            || root.join(file).try_exists().map_err(|e| e.to_string())?)
    {
        let loaded = stc_manifest::load_project_profile(root, project)
            .map_err(|e| e.message)?
            .unwrap();
        let profile = stc_manifest::parse_profile(&loaded.text, FileId::new(0))
            .map_err(|e| e[0].message.clone())?;
        routes = profile.routes;
        for d in profile.devices {
            profiles.insert(d.name, d.config);
        }
    }
    let mut channels = Inventory::new();

    for d in &io.devices {
        let connection = connection(d.config.as_ref(), profiles.get(&d.name));
        for c in &d.channels {
            let id = format!("{}.{}", d.name, c.name);

            if channels
                .insert(
                    id.clone(),
                    Channel {
                        device: d.name.clone(),
                        name: c.name.clone(),
                        kind: d.kind.clone(),
                        connection: connection.clone(),
                        direction: c.direction.as_str(),
                        width: c.width,

                        declared: true,
                    },
                )
                .is_some()
            {
                return Err(format!("ambiguous channel identifier {id}"));
            }
        }
    }
    Ok((channels, routes))
}

fn check_path(path: &str) -> Result<(), String> {
    if path
        .split('/')
        .any(|s| matches!(s, "" | "." | "..") || s.trim() != s || s.chars().any(char::is_control))
    {
        return Err(format!("invalid logical path '{path}'"));
    }
    Ok(())
}
fn under(path: &str, root: &str) -> bool {
    root.is_empty() || path == root || path.strip_prefix(root).is_some_and(|s| s.starts_with('/'))
}
fn parents(groups: &mut Groups, path: &str) {
    for (end, _) in path.match_indices('/') {
        groups.entry(path[..end].into()).or_default();
    }
}
fn membership<'a>(
    groups: &'a Groups,
    channels: &Inventory,
) -> Result<BTreeMap<&'a str, &'a str>, String> {
    let mut members = BTreeMap::new();
    for (path, ids) in groups {
        check_path(path)?;
        if let Some((parent, _)) = path.rsplit_once('/')
            && !groups.contains_key(parent)
        {
            return Err(format!("missing parent group {parent}"));
        }
        for id in ids {
            if !channels.contains_key(id) {
                return Err(format!("unknown channel {id} in group {path}"));
            }
            if members.insert(id.as_str(), path.as_str()).is_some() {
                return Err(format!("multiple groups for {id}"));
            }
        }
    }
    Ok(members)
}

// Match the whole channel ID. Only '*' and '?' are special, never path separators.
fn glob(pattern: &str, text: &str) -> bool {
    if !pattern.contains(['*', '?']) {
        return pattern == text;
    }
    let mut pat = pattern.chars().peekable();
    let mut input = text.chars();
    let mut retry = None;
    while let Some(ch) = input.clone().next() {
        match pat.peek() {
            Some('*') => {
                pat.next();
                retry = Some((pat.clone(), input.clone()));
            }
            Some(c) if *c == '?' || *c == ch => {
                pat.next();
                input.next();
            }
            _ => {
                let Some((p, i)) = &mut retry else {
                    return false;
                };
                i.next();
                input = i.clone();
                pat = p.clone();
            }
        }
    }
    pat.all(|c| c == '*')
}
fn edit_groups(
    action: IoAction,
    args: &[String],
    groups: &mut Groups,
    channels: &Inventory,
) -> Result<(), String> {
    let path = &args[2];
    check_path(path)?;
    let exists = groups.contains_key(path);
    if action != IoAction::Create && !exists {
        return Err(format!("unknown group {path}"));
    }
    match action {
        IoAction::Create => {
            if exists {
                return Err(format!("group {path} already exists"));
            }
            parents(groups, path);
            groups.insert(path.clone(), BTreeSet::new());
        }
        IoAction::Delete => groups.retain(|p, _| !under(p, path)),
        IoAction::Move => {
            let dest = &args[3];
            check_path(dest)?;
            if under(dest, path) || groups.contains_key(dest) {
                return Err(format!("invalid or occupied destination {dest}"));
            }
            parents(groups, dest);
            let moved = groups
                .keys()
                .filter(|p| under(p, path))
                .cloned()
                .collect::<Vec<_>>();
            for old in moved {
                let ids = groups.remove(&old).unwrap();
                groups.insert(format!("{dest}{}", &old[path.len()..]), ids);
            }
        }
        IoAction::Add | IoAction::Remove => {
            let mut selected = BTreeSet::new();
            for pattern in &args[3..] {
                // A removed project channel must still be removable from the group file.
                let matches = if action == IoAction::Add {
                    channels
                        .keys()
                        .filter(|id| glob(pattern, id))
                        .collect::<Vec<_>>()
                } else {
                    groups[path]
                        .iter()
                        .filter(|id| glob(pattern, id))
                        .collect::<Vec<_>>()
                };
                if matches.is_empty() {
                    return Err(format!("no matching channels for {pattern}"));
                }
                selected.extend(matches.into_iter().cloned());
            }
            for ids in groups.values_mut() {
                ids.retain(|id| !selected.contains(id));
            }
            if action == IoAction::Add {
                groups.get_mut(path).unwrap().extend(selected);
            }
        }
        _ => unreachable!(),
    }
    Ok(())
}
#[derive(Default)]
struct Counts {
    seen: BTreeSet<String>,
    total: usize,
    bound: usize,
    inputs: usize,
    outputs: usize,
    inout: usize,
}
impl Counts {
    fn add(&mut self, row: &Row<'_>) {
        if !self.seen.insert(row.name().to_owned()) {
            return;
        }
        self.total += 1;
        self.bound += usize::from(row.bound());
        match row.direction() {
            "input" => self.inputs += 1,
            "output" => self.outputs += 1,
            _ => self.inout += 1,
        }
    }
    fn json(&self) -> serde_json::Value {
        json!({"total":self.total,"bound":self.bound,"unbound":self.total-self.bound,"input":self.inputs,"output":self.outputs,"inout":self.inout})
    }
}
use routes::{Graph, Node};
use stc_codegen::DirectVariable;

enum Entry<'a> {
    Channel(&'a str, &'a Channel),
    Variable(&'a DirectVariable),
}
struct Row<'a> {
    entry: Entry<'a>,
    group: Option<&'a str>,
    location: Option<(&'a str, &'a Channel)>,
    peers: &'a [Node],
}
impl<'a> Row<'a> {
    fn name(&self) -> &str {
        match self.entry {
            Entry::Channel(id, _) => id,
            Entry::Variable(v) => &v.name,
        }
    }
    fn direction(&self) -> &str {
        match self.entry {
            Entry::Channel(_, c) => c.direction,
            Entry::Variable(v) => v.direction,
        }
    }
    fn bound(&self) -> bool {
        !self.peers.is_empty()
    }
    fn channel(&self) -> Option<&'a Channel> {
        self.location.map(|(_, c)| c)
    }
    fn matches_filter(&self, o: &IoOptions) -> bool {
        let c = self.channel();
        (!o.ungrouped || self.group.is_none())
            && (!o.bound || self.bound())
            && (!o.unbound || !self.bound())
            && o.backend
                .as_ref()
                .is_none_or(|s| c.is_some_and(|c| *s == c.kind))
            && o.device
                .as_ref()
                .is_none_or(|s| c.is_some_and(|c| *s == c.device))
            && o.direction.as_ref().is_none_or(|s| s == self.direction())
            && o.search.as_ref().is_none_or(|s| {
                let query = s.to_lowercase();
                let found = |text: &str| text.to_lowercase().contains(&query);
                found(self.name())
                    || self.peers.iter().any(|p| found(p.name()))
                    || matches!(self.entry,Entry::Variable(v) if found(&v.address)||found(&v.ty))
            })
    }
    fn render(&self, indent: usize) -> (String, serde_json::Value) {
        let peers = self.peers.iter().map(Node::name).collect::<Vec<_>>();
        let display = if peers.is_empty() {
            "-".to_owned()
        } else {
            peers.join(", ")
        };
        match self.entry {
            Entry::Variable(v) => {
                let id = self.location.map(|(id, _)| id);
                let channel = self.channel();
                let line = format!(
                    "{:indent$}{:<32} {:<12} {:<12} {:<7} {}",
                    "", v.name, v.address, v.ty, v.direction, display
                );
                let data = json!({"variable":v.name,"address":v.address,"type":v.ty,"direction":v.direction,"width":v.width,
                    "bindings":peers,"channels":self.peers.iter().filter_map(Node::channel).collect::<Vec<_>>(),
                    "channel":id,"device":channel.map(|c|&c.device),"backend":channel.map(|c|&c.kind),"connection":channel.and_then(|c|c.connection.as_ref()),"group":self.group});
                (line, data)
            }
            Entry::Channel(id, c) => {
                let line = format!(
                    "{:indent$}{id:<32} {:<7} {:>5}  {}",
                    "",
                    c.direction,
                    c.width,
                    if peers.is_empty() && !c.declared {
                        "- (engineering)"
                    } else {
                        &display
                    }
                );
                let data = json!({"channel":id,"device":c.device,"backend":c.kind,"connection":c.connection,"direction":c.direction,"width":c.width,"bindings":peers,"declared":c.declared,"group":self.group});
                (line, data)
            }
        }
    }
}

fn entries<'a>(
    channels: &'a Inventory,
    members: &BTreeMap<&str, &'a str>,
    variables: Option<&'a [DirectVariable]>,
    graph: &'a Graph<'_>,
) -> Vec<Row<'a>> {
    let mut rows = Vec::new();
    if let Some(variables) = variables {
        for v in variables {
            let peers = graph.peers(&Node::Plc(v.name.clone()));
            let start = rows.len();
            for id in peers.iter().filter_map(Node::channel) {
                if let Some(c) = channels.get(id) {
                    rows.push(Row {
                        entry: Entry::Variable(v),
                        group: members.get(id).copied(),
                        location: Some((id, c)),
                        peers,
                    });
                }
            }
            if rows.len() == start {
                rows.push(Row {
                    entry: Entry::Variable(v),
                    group: None,
                    location: None,
                    peers,
                });
            }
        }
    } else {
        for (id, c) in channels {
            rows.push(Row {
                entry: Entry::Channel(id, c),
                group: members.get(id.as_str()).copied(),
                location: Some((id, c)),
                peers: graph.peers(&Node::Channel(id.clone())),
            });
        }
    }
    rows
}

fn output(line: impl std::fmt::Display) -> Result<(), String> {
    match writeln!(std::io::stdout().lock(), "{line}") {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::BrokenPipe => Ok(()),
        Err(e) => Err(e.to_string()),
    }
}

fn list(
    inv: &Invocation,
    groups: &Groups,
    channels: &Inventory,
    members: &BTreeMap<&str, &str>,
    variables: Option<&[DirectVariable]>,
    graph: &Graph<'_>,
) -> Result<(), String> {
    let o = &inv.io;
    let root = inv.paths.get(1).map_or("", String::as_str);
    if !root.is_empty() && !groups.contains_key(root) {
        return Err(format!("unknown group {root}"));
    }
    let depth = o.depth.unwrap_or(if o.tree {
        usize::MAX
    } else if o.physical {
        3
    } else {
        1
    });
    let relative = |path: &str| {
        path.split('/')
            .skip(if root.is_empty() {
                0
            } else {
                root.split('/').count()
            })
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .collect::<Vec<_>>()
    };
    // Ordered path keys keep headings and descendants together without recursive traversal.
    let mut headings: BTreeMap<Vec<String>, Counts> = BTreeMap::new();
    let mut rows = Vec::new();
    let mut counts = Counts::default();
    if !o.physical
        && !o.flat
        && !o.ungrouped
        && !o.bound
        && !o.unbound
        && o.backend.is_none()
        && o.device.is_none()
        && o.search.is_none()
        && o.direction.is_none()
    {
        for path in groups
            .keys()
            .filter(|p| under(p, root) && p.as_str() != root)
        {
            let parts = relative(path);
            if parts.len() <= depth {
                headings.entry(parts).or_default();
            }
        }
    }
    let mut shown = BTreeSet::new();
    for row in entries(channels, members, variables, graph) {
        let group = row.group.unwrap_or("");
        if !under(group, root) || !row.matches_filter(o) {
            continue;
        }
        counts.add(&row);
        let mut parts = if o.flat {
            vec![]
        } else if o.physical {
            if let Some(c) = row.channel() {
                let mut p = vec![c.kind.clone()];
                p.extend(c.connection.clone());
                p.push(c.device.clone());
                p
            } else {
                vec![if row.bound() {
                    "PLC".into()
                } else {
                    "Unbound".into()
                }]
            }
        } else {
            relative(group)
        };
        for n in 1..=parts.len().min(depth) {
            headings.entry(parts[..n].to_vec()).or_default().add(&row);
        }
        if !o.flat && (parts.len() >= depth || o.physical && !o.tree && o.depth.is_none()) {
            continue;
        }
        let rendered = row.render(parts.len() * 2);
        parts.push(row.name().to_owned());
        if shown.insert(parts.clone()) {
            rows.push(((parts, true), rendered));
        }
    }
    for (parts, summary) in headings {
        let label = parts.last().unwrap();
        let line = format!(
            "{:indent$}{label}/  {} in  {} out{}  {}/{} bound",
            "",
            summary.inputs,
            summary.outputs,
            if summary.inout == 0 {
                String::new()
            } else {
                format!("  {} inout", summary.inout)
            },
            summary.bound,
            summary.total,
            indent = (parts.len() - 1) * 2
        );
        let data = json!({"path":parts,"counts":summary.json()});
        rows.push(((parts, false), (line, data)));
    }
    rows.sort_by(|((a, leaf_a), _), ((b, leaf_b), _)| path_cmp(a, b).then(leaf_a.cmp(leaf_b)));
    if inv.format.is_json() {
        output(
            json!({"rows":rows.into_iter().map(|(_,(_,value))|value).collect::<Vec<_>>(),"counts":counts.json()}),
        )?;
    } else {
        let mut previous_depth = None;
        for ((parts, is_channel), (line, _)) in rows {
            if is_channel && previous_depth != Some(parts.len()) {
                let indent = (parts.len() - 1) * 2;
                if variables.is_some() {
                    output(format_args!(
                        "{:indent$}{:<32} {:<12} {:<12} {:<7} {}",
                        "", "VARIABLE", "ADDRESS", "TYPE", "DIR", "BINDING"
                    ))?;
                } else {
                    output(format_args!(
                        "{:indent$}{:<32} {:<7} {:>5}  {}",
                        "", "CHANNEL", "DIR", "BITS", "BINDING"
                    ))?;
                }
            }
            previous_depth = is_channel.then_some(parts.len());
            output(line)?;
        }
        output(format_args!(
            "{} {}, {} bound, {} unbound",
            counts.total,
            if variables.is_some() {
                "variables"
            } else {
                "channels"
            },
            counts.bound,
            counts.total - counts.bound
        ))?;
    }
    Ok(())
}

fn read(path: &Path) -> Result<String, String> {
    fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))
}
pub(crate) fn save(path: &Path, text: &str) -> Result<(), String> {
    use std::io;
    let tmp = path.with_extension(format!("stc-{}.tmp", std::process::id()));
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&tmp)
        .map_err(|e| e.to_string())?;
    let result = (|| -> io::Result<()> {
        if let Ok(meta) = fs::metadata(path) {
            file.set_permissions(meta.permissions())?
        }
        file.write_all(text.as_bytes())?;
        file.sync_all()?;
        drop(file);
        fs::rename(&tmp, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(tmp);
    }
    result.map_err(|e| format!("{}: {e}", path.display()))
}
fn parse(text: &str) -> Result<stc_manifest::Manifest, String> {
    stc_manifest::parse_manifest(text, FileId::new(0))
        .map(|p| p.manifest)
        .map_err(|e| {
            e.into_iter()
                .map(|d| d.message)
                .collect::<Vec<_>>()
                .join("\n")
        })
}

fn execute(inv: &Invocation, variables: Option<&[DirectVariable]>) -> Result<(), String> {
    let action = inv.io.action.expect("validated io command");
    let manifest = Path::new(inv.manifest.as_deref().unwrap_or("stc.toml"));
    let root = manifest
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let text = read(manifest)?;
    let mut project = parse(&text)?;
    let (mut channels, routes) = inventory(&project, root, action)?;
    let selected = project.io.engineering.is_some();
    let engineering = if matches!(action, IoAction::Unbind | IoAction::Bindings)
        || action == IoAction::Bind
            && inv.paths[1..]
                .iter()
                .any(|arg| channels.get(arg).is_some_and(|c| c.kind != "ethercat"))
            && inv.paths[1..].iter().any(|arg| !arg.contains('.'))
    {
        None
    } else {
        Engineering::discover(root, &mut project)?
    };
    if let Some(eng) = &engineering {
        eng.overlay(&project, &mut channels)?;
    }
    let graph = Graph::new(&project, &channels, variables.unwrap_or_default(), &routes)?;
    let path = root.join("io-groups.json");
    let mut groups: Groups = if path.try_exists().map_err(|e| e.to_string())? {
        serde_json::from_str(&read(&path)?).map_err(|e| format!("{}: {e}", path.display()))?
    } else {
        Groups::new()
    };
    match action {
        IoAction::List | IoAction::Variables => {
            return list(
                inv,
                &groups,
                &channels,
                &membership(&groups, &channels)?,
                variables.filter(|_| action == IoAction::Variables),
                &graph,
            );
        }
        IoAction::Validate => {
            membership(&groups, &channels)?;
            graph.validate()?;
            if selected && let Some(eng) = &engineering {
                if channels.values().any(|c| !c.declared) {
                    return Err("selected EtherCAT channels are missing from stc.toml; bind a discovered channel to import declarations".into());
                }
                if eng.profile(root, &project)?.is_some() {
                    return Err("machine profile is missing or stale. Run `stc ethercat config project` with the selected --config and --out paths, or bind a new EtherCAT channel to refresh it".into());
                }
            }
        }
        IoAction::Bindings => {
            let root = inv.paths.get(1).map_or("", String::as_str);
            if !root.is_empty() && !groups.contains_key(root) {
                return Err(format!("unknown group {root}"));
            }
            return graph.print(inv, root, &membership(&groups, &channels)?);
        }
        IoAction::Bind | IoAction::Unbind => {
            graph.edit(inv, &text, manifest, engineering.as_ref(), root)?
        }
        _ => {
            edit_groups(action, &inv.paths, &mut groups, &channels)?;
            membership(&groups, &channels)?;
            let output = serde_json::to_string_pretty(&groups).map_err(|e| e.to_string())?;
            save(&path, &format!("{output}\n"))?;
        }
    }
    if inv.format.is_json() {
        println!("{}", json!({"ok":true}))
    } else if action == IoAction::Validate {
        println!(
            "valid: {} channels, {} groups",
            channels.len(),
            groups.len()
        )
    } else if !matches!(action, IoAction::Bind | IoAction::Unbind) {
        println!("updated {}", path.display())
    }
    Ok(())
}
pub(crate) fn run(
    inv: &Invocation,
    reporter: &mut crate::report::Reporter,
    log: crate::report::Log,
) -> u8 {
    let variables = if matches!(
        inv.io.action,
        Some(
            IoAction::Variables
                | IoAction::List
                | IoAction::Validate
                | IoAction::Bind
                | IoAction::Bindings
                | IoAction::Unbind
        )
    ) {
        match crate::project::io_variables(inv, reporter, log) {
            Ok(v) => Some(v),
            Err(code) => return code,
        }
    } else {
        None
    };
    match execute(inv, variables.as_deref()) {
        Ok(()) => 0,
        Err(e) => {
            if inv.format.is_json() {
                eprintln!("{}", json!({"error":e}))
            } else {
                eprintln!("stc io: {e}")
            }
            1
        }
    }
}

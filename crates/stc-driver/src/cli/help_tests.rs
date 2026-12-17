//! Compare the actual parser's dispatch patterns, the help tree and Markdown.
//! No command names are inferred from error messages, help text or example files.
use super::{catalog::PAGES, parse};
use std::collections::BTreeSet;
use syn::{
    Expr, Lit, Pat,
    visit::{self, Visit},
};

#[derive(Default)]
struct Dispatch {
    function: String,
    paths: BTreeSet<String>,
    flags: BTreeSet<String>,
}

fn literal(pat: &Pat) -> Option<String> {
    if let Pat::Lit(syn::ExprLit {
        lit: Lit::Str(value),
        ..
    }) = pat
    {
        Some(value.value())
    } else {
        None
    }
}

impl Dispatch {
    fn pattern(&mut self, pat: &Pat, online: bool) {
        if let Pat::Guard(guard) = pat {
            self.pattern(&guard.pat, online);
        } else if let Pat::Or(or) = pat {
            for p in &or.cases {
                self.pattern(p, online);
            }
        } else if let Pat::Slice(slice) = pat
            && self.function == "finish_io"
        {
            let mut path = String::from("io");
            for name in slice.elems.iter().map_while(literal) {
                path.push(' ');
                path.push_str(&name);
                self.paths.insert(path.clone());
            }
        } else if let Some(name) = literal(pat) {
            if name.starts_with('-') {
                self.flags.insert(name);
            } else {
                let prefix = match self.function.as_str() {
                    "parse" if online => "online ",
                    "parse" => "",
                    "parse_serve" => "serve ",
                    "parse_remote" => "remote ",
                    other => panic!("unclassified command {name} in {other}"),
                };
                self.paths.insert(format!("{prefix}{name}"));
            }
        } else if let Pat::Tuple(tuple) = pat
            && self.function == "finish_ethercat"
        {
            let family = literal(&tuple.elems[0]).expect("literal EtherCAT family");
            let action = literal(&tuple.elems[1]).expect("literal EtherCAT action");
            self.paths.insert(format!("ethercat {family}"));
            self.paths.insert(format!("ethercat {family} {action}"));
        }
    }
}

impl<'ast> Visit<'ast> for Dispatch {
    fn visit_item_fn(&mut self, f: &'ast syn::ItemFn) {
        self.function = f.sig.ident.to_string();
        let accepts_args = f.sig.inputs.iter().any(|arg| {
            let syn::FnArg::Typed(param) = arg else {
                return false;
            };
            matches!(&*param.pat, Pat::Ident(id) if id.ident == "args")
        });
        if self.function == "parse"
            || self.function == "finish_ethercat"
            || self.function == "finish_io"
            || (self.function.starts_with("parse_") && accepts_args)
        {
            visit::visit_item_fn(self, f);
        }
    }
    fn visit_expr_match(&mut self, m: &'ast syn::ExprMatch) {
        if self.function == "finish_ethercat"
            && !matches!(&*m.expr, Expr::Tuple(t) if t.elems.len() == 3)
        {
            return visit::visit_expr_match(self, m);
        }
        let online = matches!(&*m.expr, Expr::MethodCall(call)
            if matches!(&*call.receiver, Expr::Path(p) if p.path.is_ident("subcommand")));
        for arm in &m.arms {
            self.pattern(&arm.pat, online);
        }
        visit::visit_expr_match(self, m);
    }
    fn visit_expr_binary(&mut self, b: &'ast syn::ExprBinary) {
        // The optional remote action defaults to status and uses an equality check.
        if self.function == "parse_remote"
            && matches!(&*b.left,Expr::Path(p) if p.path.is_ident("action"))
            && let Expr::Lit(syn::ExprLit {
                lit: Lit::Str(s), ..
            }) = &*b.right
        {
            self.paths.insert(format!("remote {}", s.value()));
        }
        visit::visit_expr_binary(self, b);
    }
}

#[test]
fn parser_help_and_github_have_identical_commands() {
    let mut parser = Dispatch::default();
    parser.visit_file(&syn::parse_file(include_str!("../cli.rs")).unwrap());
    let pages: BTreeSet<_> = PAGES.iter().skip(1).map(|p| p.path.to_owned()).collect();
    assert_eq!(pages.len() + 1, PAGES.len(), "duplicate help path");
    let headings: BTreeSet<_> = include_str!("../../../../CLI.md")
        .lines()
        .filter_map(|line| line.strip_prefix("## `stc ")?.strip_suffix('`'))
        .map(str::to_owned)
        .collect();
    assert_eq!(parser.paths, pages, "parser and help disagree");
    assert_eq!(pages, headings, "run cargo xtask cli-reference");
    let mut flags = BTreeSet::new();
    for options in PAGES
        .iter()
        .map(|page| page.options)
        .chain([super::catalog::GENERAL])
    {
        for option in options {
            for flag in option
                .syntax
                .split_whitespace()
                .filter(|f| f.starts_with('-'))
            {
                flags.insert(flag.trim_end_matches(',').to_owned());
            }
        }
    }
    assert_eq!(
        parser.flags, flags,
        "parser and documented option names disagree"
    );
}

#[test]
fn examples_parse_without_running_any_command() {
    for page in PAGES.iter().skip(1) {
        let example = page.example_line();
        let words: Vec<_> = example
            .split_whitespace()
            .skip(1)
            .map(str::to_owned)
            .collect();
        let parsed = parse(&words).unwrap_or_else(|error| panic!("{example}: {error}"));
        assert_eq!(parsed.is_none(), page.path == "help", "{example}");
        let parent = page.path.rsplit_once(' ').map_or("", |(prefix, _)| prefix);
        assert!(
            PAGES.iter().any(|p| p.path == parent),
            "orphan {}",
            page.path
        );
    }
}

/// Exercise every published option against its particular command. Supply
/// dependencies separately so unrelated exclusions cannot hide a typo.
#[test]
fn published_options_work_on_their_commands() {
    let mut errors = Vec::new();
    for page in PAGES {
        for option in page.options {
            let mut args = page.path.to_owned();
            let flag = option
                .syntax
                .split_whitespace()
                .next()
                .unwrap()
                .trim_end_matches(',');
            let base = match page.path {
                "verify" if flag != "--coverage" => "--coverage",
                "parse" | "hir-dump" if flag != "--verify" => "main.st",
                "rename" => "old new",
                "new" => "project",
                "debug" if flag.starts_with("--remote-") => "--remote user@host",
                "run" if flag.starts_with("--rt-") => "--rt",
                "run" if matches!(flag, "--store" | "--watch-timeout") => "--watch",
                "run" if option.section == "Debugging" && flag != "--debug-server" => {
                    "--debug-server"
                }
                "io variables" if flag == "--bound" => "",
                "ethercat config add" if flag == "--invisible" => {
                    "supply --vendor 2 --esi-dir esi --config c.json"
                }
                "ethercat config init" if flag == "--master" => "",
                "ethercat esi inspect" => "--vendor 1 --product 1 --esi-dir ./esi",
                _ if page.path.starts_with("ethercat ")
                    || page.path.starts_with("io ")
                    || matches!(page.path, "online diff" | "remote status" | "serve deploy") =>
                {
                    page.example
                }
                _ => "",
            };
            args.push(' ');
            args.push_str(base);
            if base.split_whitespace().any(|a| a == flag) {
                continue;
            }
            let sample = match flag {
                "--depth" => "2",
                "--direction" => "input",
                "--pdos" => "0x1600,0x1a00",
                "--color" => "auto",
                "--message-format" => "json",
                "--diagnostic-paths" => "package",
                "--debug-protocol" => "socket",
                "--break" => "main.st:1",
                "--remote-deploy" => "ask",
                "--cycle-time" | "--timeout" | "--session-timeout" | "--watch-timeout"
                | "--mock-clock" => "1s",
                "--emit" => "ir",
                "--io" => "memory",
                "--rename" => "a=b",
                "--type" => "unsigned",
                "--state" => "preop",
                "--deny" | "-D" | "-A" | "-W" => "warnings",
                "--bound-channel" => "io:input",
                "--cycles" | "--cycle-ns" | "--master" | "--revision" | "--timeout-ms"
                | "--rt-priority" | "--rt-cpu" => "1",
                "--verify" if page.path.starts_with("ethercat") => "required",
                "--remote" => "user@host",
                "--" => "--nocapture",
                _ if option.syntax.contains('<') => "example",
                _ => "",
            };
            let command = format!("{args} {flag} {sample}");
            let words: Vec<_> = command.split_whitespace().map(str::to_owned).collect();
            if let Err(message) = parse(&words) {
                if matches!(flag, "--rt-cpu" | "--rt-priority") && message.contains("Linux") {
                    continue;
                }
                errors.push(format!("{command}: {message}"));
            }
        }
    }
    assert!(errors.is_empty(), "{}", errors.join("\n"));
}

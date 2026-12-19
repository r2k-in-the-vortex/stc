//! Resolve help without loading a project or touching a device.
use super::{
    ColorChoice, RT_HELP,
    catalog::{GENERAL, PAGES, Page, REFERENCE},
};
use std::io::{self, IsTerminal, Write};

fn resolve<'a>(
    words: impl IntoIterator<Item = &'a str>,
    strict: bool,
) -> Result<&'static Page, String> {
    let mut page = &PAGES[0];
    for word in words {
        if let Some(child) = page.children().find(|p| p.name() == word) {
            page = child;
        } else if strict || page.children().next().is_some() {
            return Err(format!("unknown command `{} {word}`", page.invocation()));
        } else {
            break;
        }
    }
    Ok(page)
}

fn help_words(args: &[String]) -> Vec<&str> {
    let mut words = Vec::new();
    let mut args = args.iter().map(String::as_str);
    while let Some(arg) = args.next() {
        match arg {
            "--help" | "-h" => break,
            "--color" => {
                args.next();
            }
            flag if flag.starts_with('-') => {
                // EtherCAT permits its options before the family or action.
                if words.first() != Some(&"ethercat") {
                    break;
                }
                if PAGES
                    .iter()
                    .filter(|p| p.path.starts_with("ethercat "))
                    .flat_map(|p| p.options)
                    .any(|opt| {
                        opt.syntax
                            .split_once(' ')
                            .is_some_and(|(key, value)| key == flag && value.starts_with('<'))
                    })
                {
                    args.next();
                }
            }
            _ => words.push(arg),
        }
    }
    words
}

pub(super) fn show(args: &[String]) -> Result<(), String> {
    let alias = args.first().is_some_and(|a| a == "help")
        && !args
            .get(1)
            .is_some_and(|s| matches!(s.as_str(), "-h" | "--help"));
    let input = if alias { &args[1..] } else { args };
    let page = resolve(help_words(input), alias)?;
    let mut mode = ColorChoice::Auto;
    for (i, arg) in input.iter().enumerate() {
        let choice = if arg == "--color" {
            Some(
                input
                    .get(i + 1)
                    .ok_or("missing value for --color")?
                    .as_str(),
            )
        } else {
            arg.strip_prefix("--color=")
        };
        if let Some(choice) = choice {
            mode = ColorChoice::parse(choice)?;
        }
    }
    let color = match mode {
        ColorChoice::Always => true,
        ColorChoice::Never => false,
        ColorChoice::Auto => {
            io::stdout().is_terminal()
                && std::env::var_os("NO_COLOR").is_none()
                && std::env::var("TERM").as_deref() != Ok("dumb")
        }
    };
    let width = std::env::var("COLUMNS")
        .ok()
        .and_then(|s| s.parse::<usize>().ok())
        .or_else(|| {
            io::stdout()
                .is_terminal()
                .then(terminal_size::terminal_size)
                .flatten()
                .map(|(w, _)| usize::from(w.0))
        })
        .unwrap_or(80)
        .clamp(32, 100);
    let output = render(page, width, color);
    let _ = io::stdout().lock().write_all(output.as_bytes());
    Ok(())
}

// A single insertion, deletion or substitution is enough for a useful hint.
fn near(a: &str, b: &str) -> bool {
    if a.len().abs_diff(b.len()) > 1 || !a.is_ascii() {
        return false;
    }
    let (a, b) = if a.len() < b.len() { (b, a) } else { (a, b) };
    let i = a.bytes().zip(b.bytes()).take_while(|(x, y)| x == y).count();
    i < a.len() && a[i + 1..] == b[i + usize::from(a.len() == b.len())..]
}

pub(crate) fn hint(args: &[String]) -> String {
    let mut page = &PAGES[0];
    let mut words = help_words(args);
    if words.first() == Some(&"help") {
        words.remove(0);
    }
    let mut hint = String::new();
    for word in words {
        if let Some(child) = page.children().find(|c| c.name() == word) {
            page = child;
            continue;
        }
        if let Some(child) = page.children().find(|c| near(word, c.name())) {
            hint.push_str(&format!("Did you mean `{}`?\n", child.invocation()));
        }
        break;
    }
    if !page.path.is_empty() {
        hint.push_str(&format!("Usage: {}\n", page.usage().join("\n       ")));
    }
    format!("{hint}try `{} --help` for usage", page.invocation())
}

struct Printer {
    text: String,
    width: usize,
    color: bool,
}

impl Printer {
    fn styled(&mut self, s: &str, style: &str) {
        if self.color {
            self.text.push_str(&format!("\x1b[{style}m{s}\x1b[0m"));
        } else {
            self.text.push_str(s);
        }
    }
    fn heading(&mut self, title: &str) {
        self.text.push('\n');
        self.styled(title, "1;36");
        self.text.push('\n');
    }
    fn example(&mut self, line: &str) {
        let mut col = 0;
        for word in line.split_whitespace() {
            if col == 0 {
                self.text.push_str("  ");
                col = 2;
            } else if col + word.len() + 3 > self.width {
                self.text.push(' ');
                self.text.push(super::CONTINUATION);
                self.text.push_str("\n    ");
                col = 4;
            } else {
                self.text.push(' ');
                col += 1;
            }
            self.text.push_str(word);
            col += word.len();
        }
        self.text.push('\n');
    }
    fn wrap(&mut self, text: &str, indent: usize, mut col: usize) {
        for word in text.split_whitespace() {
            if col > indent && col + 1 + word.chars().count() > self.width {
                self.text.push('\n');
                col = 0;
            }
            if col == 0 {
                self.text.push_str(&" ".repeat(indent));
                col = indent;
            } else if col > indent {
                self.text.push(' ');
                col += 1;
            }
            self.text.push_str(word);
            col += word.chars().count();
        }
        self.text.push('\n');
    }
    fn row(&mut self, name: &str, summary: &str, column: usize) {
        self.text.push_str("  ");
        self.styled(name, "32");
        if self.width < column + 30 || name.len() + 4 > column {
            self.text.push('\n');
            self.wrap(summary, 4, 0);
        } else {
            self.text.push_str(&" ".repeat(column - 2 - name.len()));
            self.wrap(summary, column, column);
        }
    }
}

fn render(page: &Page, width: usize, color: bool) -> String {
    let mut out = Printer {
        text: String::new(),
        width,
        color,
    };
    let root = page.path.is_empty();
    let command = page.invocation();
    let title = if root {
        format!("stc {}", env!("CARGO_PKG_VERSION"))
    } else {
        command.clone()
    };
    out.styled(&title, "1");
    if root {
        out.wrap(page.summary, 0, title.chars().count());
    } else {
        out.text.push('\n');
        out.wrap(page.summary, 0, 0);
    }
    out.heading("Usage:");
    for usage in page.usage() {
        out.wrap(&usage, 2, 0);
    }
    let mut section = "";
    let children: Vec<_> = page.children().collect();
    let col = children
        .iter()
        .map(|child| child.name().len() + 4)
        .max()
        .unwrap_or(0);
    for child in &children {
        if child.section != section {
            section = child.section;
            out.heading(&section.to_uppercase());
        }
        out.row(child.name(), child.summary, col);
    }
    if !page.notes.is_empty() {
        out.heading(
            if page.path.starts_with("ethercat") && !children.is_empty() {
                "MODES"
            } else {
                "DETAILS"
            },
        );
        for sentence in page.notes.split_inclusive(". ") {
            out.wrap(sentence, 2, 0);
        }
    }
    let arguments = page.arguments_help();
    if !arguments.is_empty() {
        out.heading("ARGUMENTS");
    }
    for (name, summary) in arguments {
        out.row(name, summary, 16);
    }
    for option in page.options {
        if section != option.section {
            section = option.section;
            out.heading(&section.to_uppercase());
        }
        out.row(option.syntax, option.description, 30);
    }
    if page.path == "run" {
        out.heading("REAL-TIME SCHEDULING");
        out.wrap(RT_HELP, 2, 0);
    }
    if root {
        out.heading("OPTIONS");
        for option in GENERAL {
            out.row(option.syntax, option.description, 18);
        }
    } else {
        out.heading("EXAMPLE");
        out.example(&page.example_line());
    }
    if !children.is_empty() {
        out.text.push('\n');
        out.wrap(
            &format!("Run '{command} <command> --help' for details."),
            0,
            0,
        );
    }
    if !root {
        out.text.push('\n');
    }
    out.styled(REFERENCE, "2");
    out.text.push('\n');
    out.text
}

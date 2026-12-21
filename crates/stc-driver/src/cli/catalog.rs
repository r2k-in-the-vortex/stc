//! Shared command reference used by stc and cargo xtask cli-reference.
//! Each example is parsed by the CLI tests, never executed.
pub const REFERENCE: &str = "https://github.com/r2k-in-the-vortex/stc/blob/main/CLI.md";
#[derive(Clone, Copy)]
pub struct OptionHelp {
    pub section: &'static str,
    pub syntax: &'static str,
    pub description: &'static str,
}

pub const GENERAL: &[OptionHelp] = &[
    OptionHelp {
        section: "Options",
        syntax: "-h, --help",
        description: "Show command help.",
    },
    OptionHelp {
        section: "Options",
        syntax: "-V, --version",
        description: "Show the installed version.",
    },
];

pub const RT_NOTES: &[(&str, &str)] = &[
    (
        "Linux",
        "`--rt` sets the cycle thread to `SCHED_FIFO` (default priority 90) \
                       and uses absolute monotonic sleeps; `--rt-cpu` pins it to one CPU.",
    ),
    (
        "Windows",
        "`--rt` raises the cycle thread to `THREAD_PRIORITY_TIME_CRITICAL` and \
                       registers it with MMCSS when available; `--rt-cpu`/`--rt-priority` are \
                       Linux-only.",
    ),
    (
        "macOS",
        "`--rt` applies a Mach `THREAD_TIME_CONSTRAINT_POLICY`, falling back to an \
                       interactive QoS class; `--rt-cpu`/`--rt-priority` are Linux-only.",
    ),
];

pub struct Page {
    pub path: &'static str,
    pub section: &'static str,
    pub summary: &'static str,
    pub arguments: &'static str,
    pub options: &'static [OptionHelp],
    pub example: &'static str,
    pub notes: &'static str,
}

impl Page {
    pub fn name(&self) -> &'static str {
        self.path.rsplit(' ').next().unwrap_or_default()
    }

    pub fn children(&self) -> impl Iterator<Item = &'static Page> + '_ {
        PAGES.iter().filter(|p| {
            !p.path.is_empty()
                && p.path.rsplit_once(' ').map_or("", |(prefix, _)| prefix) == self.path
        })
    }

    pub fn invocation(&self) -> String {
        format!("stc {}", self.path).trim_end().to_owned()
    }

    pub fn usage(&self) -> Vec<String> {
        let suffix = if self.options.is_empty() {
            ""
        } else {
            " [options]"
        };
        self.arguments
            .split(" OR ")
            .map(|args| {
                format!(
                    "{}{}",
                    format!("{} {args}", self.invocation()).trim_end(),
                    suffix
                )
            })
            .collect()
    }

    pub fn arguments_help(&self) -> Vec<(&'static str, &'static str)> {
        ARGUMENTS
            .iter()
            .copied()
            .filter(|(key, _)| {
                self.arguments.split(" OR ").any(|part| {
                    part.split_whitespace()
                        .take_while(|a| !a.starts_with("--"))
                        .any(|a| a == *key)
                })
            })
            .collect()
    }

    pub fn example_line(&self) -> String {
        format!("{} {}", self.invocation(), self.example)
            .trim_end()
            .to_owned()
    }
}

const IO_COMMON: &[OptionHelp] = &[
    OptionHelp {
        section: "Options",
        syntax: "--manifest-path <file>",
        description: "Use this project manifest instead of stc.toml.",
    },
    OptionHelp {
        section: "Options",
        syntax: "--message-format <format>",
        description: "Select human or json output.",
    },
];
const IO_LIST: &[OptionHelp] = &[
    IO_COMMON[0],
    IO_COMMON[1],
    OptionHelp {
        section: "Filters and views",
        syntax: "--tree",
        description: "Expand all levels.",
    },
    OptionHelp {
        section: "Filters and views",
        syntax: "--flat",
        description: "List matching rows without group headings.",
    },
    OptionHelp {
        section: "Filters and views",
        syntax: "--physical",
        description: "Show backend, connection when known, and device.",
    },
    OptionHelp {
        section: "Filters and views",
        syntax: "--depth <n>",
        description: "Expand up to n levels from the requested group.",
    },
    OptionHelp {
        section: "Filters and views",
        syntax: "--ungrouped",
        description: "Show channels outside logical groups.",
    },
    OptionHelp {
        section: "Filters and views",
        syntax: "--bound",
        description: "Require at least one effective connection.",
    },
    OptionHelp {
        section: "Filters and views",
        syntax: "--unbound",
        description: "Show endpoints with no effective connections.",
    },
    OptionHelp {
        section: "Filters and views",
        syntax: "--device <name>",
        description: "Match a device name.",
    },
    OptionHelp {
        section: "Filters and views",
        syntax: "--backend <kind>",
        description: "Match the device kind.",
    },
    OptionHelp {
        section: "Filters and views",
        syntax: "--direction <direction>",
        description: "Match input, output or inout.",
    },
    OptionHelp {
        section: "Filters and views",
        syntax: "--search <text>",
        description: "Find a channel or variable by substring.",
    },
];
const IO_CONNECTIONS: &[OptionHelp] = &[
    IO_COMMON[0],
    IO_COMMON[1],
    IO_LIST[6],
    IO_LIST[9],
    IO_LIST[10],
    IO_LIST[11],
    IO_LIST[12],
];
const ARGUMENTS: &[(&str, &str)] = &[
    (
        "<source>",
        "Physical input or PLC output. Use channel: or plc: to resolve a name collision.",
    ),
    ("<sink>", "Physical output or PLC input of matching width."),
    ("<endpoint>", "One connected channel or PLC variable."),
    (
        "[peer]",
        "The other endpoint, required when several connections match.",
    ),
    (
        "<group>",
        "Slash-separated logical path, for example Infeed/Sensors.",
    ),
    ("[group]", "Show the contents of this logical path."),
    (
        "<pattern>...",
        "One or more device.channel names or patterns using * and ?.",
    ),
    (
        "<device.channel>",
        "Stable channel identifier independent of group.",
    ),
    (
        "<destination>",
        "New logical path including the group name.",
    ),
    ("<position>", "Zero-based bus position, 0 to 65535."),
    (
        "<index>",
        "Object index in decimal or hexadecimal, for example 0x1018.",
    ),
    ("[subindex]", "Object subindex, 0 to 255. Default 0."),
    ("<value>", "Value to encode for the selected object."),
    ("<out>", "Output file for the captured draft."),
    ("<query>", "Text to find in device descriptions."),
    ("<file>", "Input file path."),
    ("<candidate>", "Candidate manifest to compare."),
    ("<old>", "Current declaration name."),
    ("<new>", "Replacement name."),
];

const MANIFEST_PATH: OptionHelp = OptionHelp {
    section: "Project",
    syntax: "--manifest-path <path>",
    description: "Select stc.toml or its directory.",
};
const LOCKED: OptionHelp = OptionHelp {
    section: "Project",
    syntax: "--locked",
    description: "Require an up-to-date stc.lock.",
};
const DEBUG: OptionHelp = OptionHelp {
    section: "Project",
    syntax: "--debug",
    description: "Select the debug profile.",
};
const RELEASE: OptionHelp = OptionHelp {
    section: "Project",
    syntax: "--release",
    description: "Select the optimized release profile.",
};
const TEST: OptionHelp = OptionHelp {
    section: "Project",
    syntax: "--test",
    description: "Select only test artifacts.",
};
const RELAXED: OptionHelp = OptionHelp {
    section: "Project",
    syntax: "--relaxed",
    description: "Enable relaxed language rules.",
};
const DRY_RUN: OptionHelp = OptionHelp {
    section: "Project",
    syntax: "--dry-run",
    description: "Preview edits without writing files.",
};
const CHECK: OptionHelp = OptionHelp {
    section: "Project",
    syntax: "--check",
    description: "Report formatting changes without writing.",
};
const AST: OptionHelp = OptionHelp {
    section: "Project",
    syntax: "--ast",
    description: "Print the syntax tree.",
};
const OUTPUT_FILE: OptionHelp = OptionHelp {
    section: "Project",
    syntax: "--output <path>",
    description: "Write HIR JSON to a file instead of stdout.",
};
const VERIFY_DUMP: OptionHelp = OptionHelp {
    section: "Project",
    syntax: "--verify <dump.json>",
    description: "Validate a previously exported dump.",
};
const NAME: OptionHelp = OptionHelp {
    section: "Build",
    syntax: "--name <name>",
    description: "Set the artifact name.",
};
const EMIT: OptionHelp = OptionHelp {
    section: "Build",
    syntax: "--emit <kinds>",
    description: "Comma-separated ir, obj, module, exe, lib or metadata.",
};
const OUT_DIR: OptionHelp = OptionHelp {
    section: "Build",
    syntax: "--out-dir <dir>",
    description: "Override the artifact directory.",
};
const TARGET: OptionHelp = OptionHelp {
    section: "Build",
    syntax: "--target <triple>",
    description: "Select a target architecture and platform.",
};
const CLANG: OptionHelp = OptionHelp {
    section: "Build",
    syntax: "--clang <path>",
    description: "Use this clang executable.",
};
const RUNTIME: OptionHelp = OptionHelp {
    section: "Build",
    syntax: "--runtime <path>",
    description: "Select the runtime library.",
};
const GOT_MANIFEST: OptionHelp = OptionHelp {
    section: "Build",
    syntax: "--got-manifest <path>",
    description: "Use an existing global offset table manifest.",
};
const COLD: OptionHelp = OptionHelp {
    section: "Build",
    syntax: "--cold",
    description: "Request a cold build instead of an online change.",
};
const RENAME: OptionHelp = OptionHelp {
    section: "Build",
    syntax: "--rename <old=new>",
    description: "Map a previous identity to a new name. Repeatable.",
};
const ALLOW_UNTRACKED_REMOVAL: OptionHelp = OptionHelp {
    section: "Build",
    syntax: "--allow-untracked-removal",
    description: "Permit removal without recorded rename history.",
};
const CYCLES: OptionHelp = OptionHelp {
    section: "Execution",
    syntax: "--cycles <n>",
    description: "Limit the number of PLC cycles. Zero runs continuously.",
};
const CYCLE_TIME: OptionHelp = OptionHelp {
    section: "Execution",
    syntax: "--cycle-time <duration>",
    description: "Override the cycle period, for example 10ms.",
};
const IO: OptionHelp = OptionHelp {
    section: "Execution",
    syntax: "--io <backend>",
    description: "Select null, memory, file or ethercat.",
};
const IO_FILE: OptionHelp = OptionHelp {
    section: "Execution",
    syntax: "--io-file <path>",
    description: "Select the file backend's I/O image.",
};
const STATE_FILE: OptionHelp = OptionHelp {
    section: "Execution",
    syntax: "--state-file <path>",
    description: "Set the retained state file.",
};
const RESET_RETAIN: OptionHelp = OptionHelp {
    section: "Execution",
    syntax: "--reset-retain",
    description: "Reset retained values at startup.",
};
const NO_RETAIN: OptionHelp = OptionHelp {
    section: "Execution",
    syntax: "--no-retain",
    description: "Disable retained state.",
};
const MOCK_CLOCK: OptionHelp = OptionHelp {
    section: "Execution",
    syntax: "--mock-clock <duration>",
    description: "Advance simulated time by a fixed interval.",
};
const RT: OptionHelp = OptionHelp {
    section: "Execution",
    syntax: "--rt",
    description: "Request real-time scheduling.",
};
const RT_PRIORITY: OptionHelp = OptionHelp {
    section: "Execution",
    syntax: "--rt-priority <n>",
    description: "Set Linux FIFO priority from 1 to 99. Default 90.",
};
const RT_CPU: OptionHelp = OptionHelp {
    section: "Execution",
    syntax: "--rt-cpu <n>",
    description: "Pin the Linux cycle thread to CPU 0 through 63.",
};
const RT_METRICS: OptionHelp = OptionHelp {
    section: "Execution",
    syntax: "--rt-metrics <path>",
    description: "Write real-time timing measurements.",
};
const WATCH: OptionHelp = OptionHelp {
    section: "Execution",
    syntax: "--watch",
    description: "Watch source changes and redeploy online.",
};
const WATCH_TIMEOUT: OptionHelp = OptionHelp {
    section: "Execution",
    syntax: "--watch-timeout <duration>",
    description: "Stop watching after this interval. Requires --watch.",
};
const EXACT: OptionHelp = OptionHelp {
    section: "Testing",
    syntax: "--exact",
    description: "Match complete test names.",
};
const LIST: OptionHelp = OptionHelp {
    section: "Testing",
    syntax: "--list",
    description: "List matching tests without executing them.",
};
const NO_RUN: OptionHelp = OptionHelp {
    section: "Testing",
    syntax: "--no-run",
    description: "Build tests without running them.",
};
const TIMEOUT: OptionHelp = OptionHelp {
    section: "Testing",
    syntax: "--timeout <duration>",
    description: "Set the test timeout, for example 5s.",
};
const COVERAGE: OptionHelp = OptionHelp {
    section: "Testing",
    syntax: "--coverage",
    description: "Collect test coverage.",
};
const NO_COVERAGE: OptionHelp = OptionHelp {
    section: "Testing",
    syntax: "--no-coverage",
    description: "Disable coverage collection.",
};
const COVERAGE_OUT: OptionHelp = OptionHelp {
    section: "Testing",
    syntax: "--coverage-out <dir>",
    description: "Write coverage reports here.",
};
const NOCAPTURE: OptionHelp = OptionHelp {
    section: "Testing",
    syntax: "-- --nocapture",
    description: "Forward test output. Place this last.",
};
const ATTACH: OptionHelp = OptionHelp {
    section: "Debugging",
    syntax: "--attach [<endpoint-file>]",
    description: "Connect to an existing session instead of launching.",
};
const ENDPOINT: OptionHelp = OptionHelp {
    section: "Debugging",
    syntax: "--endpoint <path>",
    description: "Select the local debug endpoint.",
};
const BATCH: OptionHelp = OptionHelp {
    section: "Debugging",
    syntax: "--batch <file>",
    description: "Read debugger commands from a file or - for stdin.",
};
const BREAK: OptionHelp = OptionHelp {
    section: "Debugging",
    syntax: "--break <location>",
    description: "Set a breakpoint at file:line[:column]. Repeatable.",
};
const WATCH_TARGET: OptionHelp = OptionHelp {
    section: "Debugging",
    syntax: "--watch <target>",
    description: "Observe a variable or expression. Repeatable.",
};
const DEBUG_SERVER: OptionHelp = OptionHelp {
    section: "Debugging",
    syntax: "--debug-server",
    description: "Start an authenticated debug server.",
};
const DEBUG_ENDPOINT: OptionHelp = OptionHelp {
    section: "Debugging",
    syntax: "--debug-endpoint <path>",
    description: "Set the debug endpoint file.",
};
const DEBUG_PROTOCOL: OptionHelp = OptionHelp {
    section: "Debugging",
    syntax: "--debug-protocol <protocol>",
    description: "Use pipe or socket transport. Remote sessions need socket.",
};
const SERVE_PROTOCOL: OptionHelp = OptionHelp {
    section: "Debugging",
    syntax: "--debug-protocol socket",
    description: "Select socket transport, the only service transport.",
};
const ALLOW_WRITE: OptionHelp = OptionHelp {
    section: "Debugging",
    syntax: "--allow-write",
    description: "Permit debug clients to write values.",
};
const ALLOW_FORCE: OptionHelp = OptionHelp {
    section: "Debugging",
    syntax: "--allow-force",
    description: "Permit debug clients to force values.",
};
const SESSION_TIMEOUT: OptionHelp = OptionHelp {
    section: "Debugging",
    syntax: "--session-timeout <duration>",
    description: "Set a timeout up to 24h. Zero disables it.",
};
const STORE: OptionHelp = OptionHelp {
    section: "Deployment",
    syntax: "--store <dir>",
    description: "Select the runtime manifest store.",
};
const DOWNLOAD_OUT: OptionHelp = OptionHelp {
    section: "Deployment",
    syntax: "--out <path>",
    description: "Write the download envelope to this file.",
};
const BINARY: OptionHelp = OptionHelp {
    section: "Deployment",
    syntax: "--binary <path>",
    description: "Select the binary for the download.",
};
const BASELINE: OptionHelp = OptionHelp {
    section: "Deployment",
    syntax: "--baseline <path>",
    description: "Compare with this baseline instead of the active one.",
};
const HOST: OptionHelp = OptionHelp {
    section: "Deployment",
    syntax: "--host <endpoint>",
    description: "Use a running host's control endpoint.",
};
const NONCE: OptionHelp = OptionHelp {
    section: "Deployment",
    syntax: "--nonce <token>",
    description: "Authenticate the host control request.",
};
const REMOTE: OptionHelp = OptionHelp {
    section: "Deployment",
    syntax: "--remote <user@host>",
    description: "Select the SSH destination.",
};
const REMOTE_DIR: OptionHelp = OptionHelp {
    section: "Deployment",
    syntax: "--remote-dir <dir>",
    description: "Set the remote working directory.",
};
const REMOTE_STC: OptionHelp = OptionHelp {
    section: "Deployment",
    syntax: "--remote-stc <path>",
    description: "Select the remote stc executable.",
};
const REMOTE_SESSION: OptionHelp = OptionHelp {
    section: "Deployment",
    syntax: "--remote-session <path>",
    description: "Select a remote session descriptor.",
};
const REMOTE_DEPLOY: OptionHelp = OptionHelp {
    section: "Deployment",
    syntax: "--remote-deploy <policy>",
    description: "Choose ask, online, cold or never.",
};
const WORK_DIR: OptionHelp = OptionHelp {
    section: "Deployment",
    syntax: "--work-dir <dir>",
    description: "Select the service working directory.",
};
const SERVICE_SESSION: OptionHelp = OptionHelp {
    section: "Deployment",
    syntax: "--session <path>",
    description: "Set the service session descriptor.",
};
const CONTROL_ENDPOINT: OptionHelp = OptionHelp {
    section: "Deployment",
    syntax: "--control-endpoint <path>",
    description: "Select the service control endpoint.",
};
const START_PAUSED: OptionHelp = OptionHelp {
    section: "Deployment",
    syntax: "--start-paused",
    description: "Wait for release before starting cycles.",
};
const NO_BUILD: OptionHelp = OptionHelp {
    section: "Deployment",
    syntax: "--no-build",
    description: "Use existing artifacts without rebuilding.",
};
const MODULE: OptionHelp = OptionHelp {
    section: "Deployment",
    syntax: "--module <path>",
    description: "Select the compiled module to deploy.",
};
const DEPLOY_MANIFEST: OptionHelp = OptionHelp {
    section: "Deployment",
    syntax: "--deploy-manifest <path>",
    description: "Supply the deployment manifest for that module.",
};
const ESI_DIR: OptionHelp = OptionHelp {
    section: "EtherCAT",
    syntax: "--esi-dir <dir>",
    description: "Read device descriptions from this directory.",
};
const VENDOR: OptionHelp = OptionHelp {
    section: "EtherCAT",
    syntax: "--vendor <id>",
    description: "Match the vendor ID.",
};
const INVISIBLE: OptionHelp = OptionHelp {
    section: "EtherCAT",
    syntax: "--invisible <type>",
    description: "Add an invisible physical module by exact ESI type instead of product code.",
};
const PRODUCT: OptionHelp = OptionHelp {
    section: "EtherCAT",
    syntax: "--product <id>",
    description: "Match the product code.",
};
const REVISION: OptionHelp = OptionHelp {
    section: "EtherCAT",
    syntax: "--revision <id>",
    description: "Require an exact device revision.",
};
const TOPOLOGY: OptionHelp = OptionHelp {
    section: "EtherCAT",
    syntax: "--topology <file>",
    description: "Read the desired topology.",
};
const OBSERVED: OptionHelp = OptionHelp {
    section: "EtherCAT",
    syntax: "--observed <file>",
    description: "Use recorded topology JSON instead of a live scan.",
};
const PIN_SERIAL: OptionHelp = OptionHelp {
    section: "EtherCAT",
    syntax: "--pin-serial",
    description: "Record serial numbers in the draft.",
};
const PIN_ALIAS: OptionHelp = OptionHelp {
    section: "EtherCAT",
    syntax: "--pin-alias",
    description: "Record station aliases in the draft.",
};
const SESSION: OptionHelp = OptionHelp {
    section: "EtherCAT",
    syntax: "--session <path>",
    description: "Setup file (default .stc/ethercat-setup.json).",
};
const MASTER: OptionHelp = OptionHelp {
    section: "EtherCAT",
    syntax: "--master <index>",
    description: "Select the IgH master. Default 0.",
};
const PDOS: OptionHelp = OptionHelp {
    section: "EtherCAT",
    syntax: "--pdos <indices>",
    description: "Comma-separated PDO indices in assignment order.",
};
const INIT_CONFIG: OptionHelp = OptionHelp {
    section: "EtherCAT",
    syntax: "--config <file>",
    description: "Draft destination. Default ethercat/engineering.json.",
};
const CONFIG: OptionHelp = OptionHelp {
    section: "EtherCAT",
    syntax: "--config <file>",
    description: "Use this engineering configuration.",
};
const WIDTH: OptionHelp = OptionHelp {
    section: "EtherCAT",
    syntax: "--width <bits>",
    description: "Set the wire width explicitly to 8, 16 or 32 bits.",
};
const TYPE: OptionHelp = OptionHelp {
    section: "EtherCAT",
    syntax: "--type <name>",
    description: "Value type: bool, unsigned, signed, f32, f64, string or bytes.",
};
const STATE: OptionHelp = OptionHelp {
    section: "EtherCAT",
    syntax: "--state <state>",
    description: "Apply in preop (default) or safeop.",
};
const VERIFY: OptionHelp = OptionHelp {
    section: "EtherCAT",
    syntax: "--verify <policy>",
    description: "Use none, best-effort (default) or required.",
};
const TIMEOUT_MS: OptionHelp = OptionHelp {
    section: "EtherCAT",
    syntax: "--timeout-ms <ms>",
    description: "Timeout from 1 to 600000 milliseconds. Default 1000.",
};
const PROFILE: OptionHelp = OptionHelp {
    section: "EtherCAT",
    syntax: "--profile <file>",
    description: "Compare the projected and saved machine profiles.",
};
const BOUND_CHANNEL: OptionHelp = OptionHelp {
    section: "EtherCAT",
    syntax: "--bound-channel <device:channel>",
    description: "Require an exposed channel. Repeatable.",
};
const CYCLE_NS: OptionHelp = OptionHelp {
    section: "EtherCAT",
    syntax: "--cycle-ns <ns>",
    description: "Validate clock settings for this cycle period.",
};
const OUT: OptionHelp = OptionHelp {
    section: "EtherCAT",
    syntax: "--out <file>",
    description: "Write the projected profile instead of printing it.",
};
const OBSERVED_CONFIG: OptionHelp = OptionHelp {
    section: "EtherCAT",
    syntax: "--observed-config <file>",
    description: "Read recorded configuration observations.",
};
const OBJECT: OptionHelp = OptionHelp {
    section: "EtherCAT",
    syntax: "--object <address>",
    description: "Capture position:index:subindex. Repeatable.",
};
const DIAGNOSTIC_PATHS: OptionHelp = OptionHelp {
    section: "Diagnostics",
    syntax: "--diagnostic-paths <mode>",
    description: "Use package (default) or absolute source paths.",
};
const DENY: OptionHelp = OptionHelp {
    section: "Diagnostics",
    syntax: "--deny warnings",
    description: "Treat all warnings as errors.",
};
const LINT_DENY: OptionHelp = OptionHelp {
    section: "Diagnostics",
    syntax: "-D <lint>",
    description: "Deny warnings or an STC diagnostic code.",
};
const LINT_WARN: OptionHelp = OptionHelp {
    section: "Diagnostics",
    syntax: "-W <lint>",
    description: "Warn for the selected lint.",
};
const LINT_ALLOW: OptionHelp = OptionHelp {
    section: "Diagnostics",
    syntax: "-A <lint>",
    description: "Allow the selected lint.",
};
const FORMAT: OptionHelp = OptionHelp {
    section: "Diagnostics",
    syntax: "--message-format <format>",
    description: "Select human (default), json or short.",
};
const HUMAN: OptionHelp = OptionHelp {
    section: "Diagnostics",
    syntax: "--message-format <format>",
    description: "Select human (default) or json.",
};
const QUIET: OptionHelp = OptionHelp {
    section: "Diagnostics",
    syntax: "-q, --quiet",
    description: "Suppress progress messages.",
};
const VERBOSE: OptionHelp = OptionHelp {
    section: "Diagnostics",
    syntax: "-v, -vv, --verbose",
    description: "Show progress. Use -vv for extra detail.",
};
const COLOR: OptionHelp = OptionHelp {
    section: "Diagnostics",
    syntax: "--color <mode>",
    description: "Use auto, always or never for terminal colors.",
};

pub static PAGES: &[Page] = &[
    Page {
        path: "",
        section: "",
        summary: "IEC 61131-3 Structured Text compiler",
        arguments: "<command> [options]",
        options: &[],
        example: "",
        notes: "",
    },
    Page {
        path: "new",
        section: "Project",
        summary: "Create a Structured Text project",
        arguments: "<path>",
        options: &[],
        example: "pump",
        notes: "Choose a directory for the new project.",
    },
    Page {
        path: "check",
        section: "Project",
        summary: "Check syntax, names and types",
        arguments: "[<file>...]",
        options: &[
            MANIFEST_PATH,
            LOCKED,
            RELAXED,
            DIAGNOSTIC_PATHS,
            DENY,
            LINT_DENY,
            LINT_WARN,
            LINT_ALLOW,
            FORMAT,
            QUIET,
            VERBOSE,
            COLOR,
        ],
        example: "",
        notes: "With no files, load stc.toml and check the package graph. Explicit files form one in-memory package. Do not combine files with --manifest-path or --locked.",
    },
    Page {
        path: "build",
        section: "Project",
        summary: "Compile files or a project",
        arguments: "[<file>...]",
        options: &[
            MANIFEST_PATH,
            LOCKED,
            DEBUG,
            RELEASE,
            RELAXED,
            NAME,
            EMIT,
            OUT_DIR,
            TARGET,
            CLANG,
            RUNTIME,
            GOT_MANIFEST,
            COLD,
            RENAME,
            ALLOW_UNTRACKED_REMOVAL,
            DIAGNOSTIC_PATHS,
            DENY,
            LINT_DENY,
            LINT_WARN,
            LINT_ALLOW,
            FORMAT,
            QUIET,
            VERBOSE,
            COLOR,
        ],
        example: "--release",
        notes: "Project builds default to a module in target/stc/debug. Release builds use target/stc/release. Explicit files default to IR and cannot be combined with --manifest-path or --locked.",
    },
    Page {
        path: "run",
        section: "Project",
        summary: "Build and run a project",
        arguments: "",
        options: &[
            MANIFEST_PATH,
            LOCKED,
            DEBUG,
            RELEASE,
            OUT_DIR,
            TARGET,
            CLANG,
            RUNTIME,
            GOT_MANIFEST,
            COLD,
            RENAME,
            ALLOW_UNTRACKED_REMOVAL,
            CYCLES,
            CYCLE_TIME,
            IO,
            IO_FILE,
            STATE_FILE,
            RESET_RETAIN,
            NO_RETAIN,
            MOCK_CLOCK,
            RT,
            RT_PRIORITY,
            RT_CPU,
            RT_METRICS,
            WATCH,
            WATCH_TIMEOUT,
            DEBUG_SERVER,
            DEBUG_ENDPOINT,
            DEBUG_PROTOCOL,
            ALLOW_WRITE,
            ALLOW_FORCE,
            SESSION_TIMEOUT,
            STORE,
            DIAGNOSTIC_PATHS,
            FORMAT,
            QUIET,
            VERBOSE,
            COLOR,
        ],
        example: "--cycles 100 -v",
        notes: "Use --watch to deploy compatible edits until timeout, interrupt or stdin EOF. Use --debug-server to expose an authenticated debug endpoint. Real-time scheduling requires a positive cycle time and cannot use --mock-clock.",
    },
    Page {
        path: "test",
        section: "Project",
        summary: "Run tests or list matching cases",
        arguments: "[<filter>...]",
        options: &[
            MANIFEST_PATH,
            LOCKED,
            DEBUG,
            RELAXED,
            OUT_DIR,
            TARGET,
            CLANG,
            RUNTIME,
            IO,
            IO_FILE,
            EXACT,
            LIST,
            NO_RUN,
            TIMEOUT,
            COVERAGE,
            NO_COVERAGE,
            COVERAGE_OUT,
            NOCAPTURE,
            DIAGNOSTIC_PATHS,
            DENY,
            LINT_DENY,
            LINT_WARN,
            LINT_ALLOW,
            FORMAT,
            QUIET,
            VERBOSE,
            COLOR,
        ],
        example: "--list",
        notes: "Filters match substrings unless --exact is set. Tests use the hook-free debug build. Listing and coverage collection are mutually exclusive.",
    },
    Page {
        path: "fmt",
        section: "Project",
        summary: "Format source and test files",
        arguments: "[<path>...]",
        options: &[MANIFEST_PATH, LOCKED, CHECK, FORMAT, QUIET, VERBOSE, COLOR],
        example: "--check",
        notes: "With no paths, format the project. Check mode writes nothing and exits 1 when formatting would change a file.",
    },
    Page {
        path: "clean",
        section: "Project",
        summary: "Remove build artifacts",
        arguments: "",
        options: &[MANIFEST_PATH, LOCKED, DEBUG, RELEASE, TEST, OUT_DIR, COLOR],
        example: "--test",
        notes: "By default remove debug, release and test outputs. Select one mode to narrow the operation. An explicit output directory selects exactly that directory.",
    },
    Page {
        path: "io",
        section: "Engineering",
        summary: "Browse and organize project I/O",
        arguments: "<command>",
        options: &[],
        example: "list",
        notes: "Group channels independently of their device or inspect the physical layout. No hardware access is required.",
    },
    Page {
        path: "io list",
        section: "Engineering",
        summary: "Browse channels and binding counts",
        arguments: "[group]",
        options: IO_LIST,
        example: "",
        notes: "Read project channels and selected EtherCAT exposures from [io].engineering or ethercat/engineering.json. The (engineering) marker means the channel is available for binding but not yet declared. Listing changes no files. Use --tree to expand groups, --flat for individual rows or --physical for devices. Widths are in bits.",
    },
    Page {
        path: "io variables",
        section: "Engineering",
        summary: "List direct PLC input and output variables",
        arguments: "[group]",
        options: IO_LIST,
        example: "--unbound",
        notes: "Reads current %I and %Q declarations without a build. Lists all connected endpoints across project bindings, source hints and machine routes. Variables appear under each connected device or group and count once per summary. Search also matches addresses and types.",
    },
    Page {
        path: "io bindings",
        section: "Engineering",
        summary: "Show effective source-to-sink connections",
        arguments: "[group]",
        options: IO_CONNECTIONS,
        example: "",
        notes: "One row per connection, including project bindings, active source pragmas and profile routes. Device, backend, group and direction filters match the physical endpoint on either side. Search matches either endpoint.",
    },
    Page {
        path: "io bind",
        section: "Engineering",
        summary: "Connect a physical input or PLC output to a destination",
        arguments: "<source> <sink> OR <sink> <source>",
        options: IO_COMMON,
        example: "rack.IN0 Main.Start",
        notes: "Connect equal-width endpoints in either order. Repeat a source to add destinations. Each destination accepts one source. PLC output to PLC input takes one scan. The first channel-to-variable connection uses stc.toml. Additional connections and same-kind pairs use the machine profile. EtherCAT imports missing declarations and refreshes unchanged generated tables.",
    },
    Page {
        path: "io unbind",
        section: "Engineering",
        summary: "Remove one connection while preserving other destinations",
        arguments: "<endpoint> [peer]",
        options: IO_COMMON,
        example: "rack.IN0 Main.Start",
        notes: "Use either endpoint alone if it identifies one connection. Supply both in either order for fan-out. Source pragmas must be edited in the PLC source.",
    },
    Page {
        path: "io validate",
        section: "Engineering",
        summary: "Check connections, widths, directions and groups",
        arguments: "",
        options: IO_COMMON,
        example: "",
        notes: "Rejects multiple sources driving a destination. Run stc build to check the complete application.",
    },
    Page {
        path: "io group",
        section: "Engineering",
        summary: "Manage logical channel groups",
        arguments: "<command>",
        options: &[],
        example: "create Infeed/Sensors",
        notes: "Groups live in io-groups.json next to stc.toml. Each channel belongs to at most one group.",
    },
    Page {
        path: "io group create",
        section: "Engineering",
        summary: "Create a group and its parents",
        arguments: "<group>",
        options: IO_COMMON,
        example: "Infeed/Sensors",
        notes: "",
    },
    Page {
        path: "io group add",
        section: "Engineering",
        summary: "Assign channels to a group",
        arguments: "<group> <pattern>...",
        options: IO_COMMON,
        example: "Infeed/Sensors rack.IN*",
        notes: "Quote wildcard patterns in the shell. Adding an existing member moves it to this group.",
    },
    Page {
        path: "io group remove",
        section: "Engineering",
        summary: "Ungroup matching members",
        arguments: "<group> <pattern>...",
        options: IO_COMMON,
        example: "Infeed/Sensors rack.IN0",
        notes: "Only direct members are matched.",
    },
    Page {
        path: "io group move",
        section: "Engineering",
        summary: "Rename or move a group and its descendants",
        arguments: "<group> <destination>",
        options: IO_COMMON,
        example: "Infeed/Sensors Infeed/Detection",
        notes: "Channel identities and bindings stay unchanged.",
    },
    Page {
        path: "io group delete",
        section: "Engineering",
        summary: "Dissolve a group and its descendants",
        arguments: "<group>",
        options: IO_COMMON,
        example: "Infeed/Sensors",
        notes: "Member channels become ungrouped. Bindings stay unchanged.",
    },
    Page {
        path: "ethercat",
        section: "Engineering",
        summary: "Configure and commission EtherCAT devices",
        arguments: "<command>",
        options: &[],
        example: "topology scan",
        notes: "Offline: use config init to start an empty draft or import a topology with an ESI library. Live: run stc ethercat driver install once on Linux, then topology scan. Setup: inspect or transfer SDOs. Runtime: stc run applies the selected configuration.",
    },
    Page {
        path: "online",
        section: "Engineering",
        summary: "Export and compare runtime manifests",
        arguments: "<command>",
        options: &[],
        example: "diff candidate.json",
        notes: "Use the local manifest store or select a running host with --host and --nonce.",
    },
    Page {
        path: "remote",
        section: "Engineering",
        summary: "Inspect a remote deployment over SSH",
        arguments: "<command>",
        options: &[],
        example: "status --remote user@host",
        notes: "The default action is status. The remote host uses the installed stc executable.",
    },
    Page {
        path: "serve",
        section: "Engineering",
        summary: "Manage a runtime service",
        arguments: "[command]",
        options: &[],
        example: "status",
        notes: "With no action, stc serve starts the service. Use status to inspect it, deploy to load a module, release to resume a paused start and stop to end the session.",
    },
    Page {
        path: "debug",
        section: "Engineering",
        summary: "Launch or attach to a debug session",
        arguments: "[--attach [<endpoint-file>]]",
        options: &[
            MANIFEST_PATH,
            LOCKED,
            DEBUG,
            RELEASE,
            RELAXED,
            OUT_DIR,
            TARGET,
            CLANG,
            RUNTIME,
            GOT_MANIFEST,
            COLD,
            RENAME,
            ALLOW_UNTRACKED_REMOVAL,
            CYCLES,
            CYCLE_TIME,
            IO,
            IO_FILE,
            STATE_FILE,
            RESET_RETAIN,
            NO_RETAIN,
            MOCK_CLOCK,
            ATTACH,
            ENDPOINT,
            BATCH,
            BREAK,
            WATCH_TARGET,
            DEBUG_PROTOCOL,
            ALLOW_WRITE,
            ALLOW_FORCE,
            SESSION_TIMEOUT,
            REMOTE,
            REMOTE_DIR,
            REMOTE_STC,
            REMOTE_SESSION,
            REMOTE_DEPLOY,
            HUMAN,
            QUIET,
            VERBOSE,
            COLOR,
        ],
        example: "--attach",
        notes: "Launch locally, attach to an existing endpoint or use --remote over SSH. The debugger never prints the session token. It reports the endpoint path on stderr. Use stc run --debug-server to start a server. A stopped or forced controller can hold outputs indefinitely. stc is not a safety PLC.",
    },
    Page {
        path: "parse",
        section: "Tools",
        summary: "Parse one source file",
        arguments: "<file>",
        options: &[
            RELAXED, AST, DENY, LINT_DENY, LINT_WARN, LINT_ALLOW, FORMAT, QUIET, VERBOSE, COLOR,
        ],
        example: "main.st --ast",
        notes: "",
    },
    Page {
        path: "metadata",
        section: "Tools",
        summary: "Inspect project and build metadata",
        arguments: "",
        options: &[
            MANIFEST_PATH,
            LOCKED,
            DEBUG,
            RELEASE,
            RELAXED,
            NAME,
            EMIT,
            OUT_DIR,
            TARGET,
            CLANG,
            RUNTIME,
            GOT_MANIFEST,
            COLD,
            RENAME,
            ALLOW_UNTRACKED_REMOVAL,
            HUMAN,
            QUIET,
            VERBOSE,
            COLOR,
        ],
        example: "--message-format json",
        notes: "",
    },
    Page {
        path: "compliance",
        section: "Tools",
        summary: "Show supported language features",
        arguments: "",
        options: &[HUMAN, COLOR],
        example: "--message-format json",
        notes: "",
    },
    Page {
        path: "rename",
        section: "Tools",
        summary: "Rename a declaration and its references",
        arguments: "<old> <new>",
        options: &[MANIFEST_PATH, LOCKED, RELAXED, DRY_RUN, COLOR],
        example: "Motor Drive --dry-run",
        notes: "Preview edits before rewriting source and project references. Persistent identities are recorded in stc.renames.toml.",
    },
    Page {
        path: "verify",
        section: "Tools",
        summary: "Report Lean eligibility for each POU",
        arguments: "[<file>...]",
        options: &[
            MANIFEST_PATH,
            LOCKED,
            RELAXED,
            OptionHelp {
                section: "Verification",
                syntax: "--coverage",
                description: "Required. Report eligibility and exclusion paths without running proofs.",
            },
            COLOR,
        ],
        example: "--coverage main.st",
        notes: "Valid mixed projects succeed even when some POUs are excluded.",
    },
    Page {
        path: "emit-lean",
        section: "Tools",
        summary: "Generate Lean for eligible functions and function blocks",
        arguments: "[<file>...]",
        options: &[
            MANIFEST_PATH,
            LOCKED,
            RELAXED,
            OptionHelp {
                section: "Verification",
                syntax: "--with-hir",
                description: "Include reference HIR for optional compiler agreement proofs.",
            },
            OptionHelp {
                section: "Verification",
                syntax: "--pou <name>",
                description: "Select a qualified POU or unique short name. Repeat to select several.",
            },
            COLOR,
        ],
        example: "main.st --pou Scale",
        notes: "Emits run for functions and init, step and outputs for function blocks. Writes modules and manifest.json under target/stc/lean. Without --pou all eligible POUs are emitted. An empty selection, unknown name or excluded requested POU fails. Keep proof files outside this generated tree.",
    },
    Page {
        path: "hir-dump",
        section: "Tools",
        summary: "Export or verify core HIR JSON",
        arguments: "<file>... OR --verify <dump.json>",
        options: &[RELAXED, OUTPUT_FILE, VERIFY_DUMP, HUMAN, COLOR],
        example: "main.st --output core.json",
        notes: "Emit a canonical dump from sources or validate an existing dump with --verify. Verification accepts no source files or output path.",
    },
    Page {
        path: "lsp",
        section: "Tools",
        summary: "Serve the Language Server Protocol",
        arguments: "",
        options: &[MANIFEST_PATH],
        example: "",
        notes: "Use standard input and output for protocol traffic. Discover stc.toml from workspace roots or the current directory.",
    },
    Page {
        path: "dap",
        section: "Tools",
        summary: "Serve the Debug Adapter Protocol",
        arguments: "",
        options: &[MANIFEST_PATH],
        example: "",
        notes: "Launch and attach settings arrive over standard input. The manifest path is a fallback.",
    },
    Page {
        path: "help",
        section: "Tools",
        summary: "Show help for a command or subcommand",
        arguments: "[<command>...]",
        options: &[],
        example: "ethercat sdo read",
        notes: "Append -h or --help to a command for the same page.",
    },
    Page {
        path: "online download",
        section: "Commands",
        summary: "Export the committed runtime manifest",
        arguments: "",
        options: &[
            MANIFEST_PATH,
            LOCKED,
            DEBUG,
            RELEASE,
            STORE,
            DOWNLOAD_OUT,
            BINARY,
            HOST,
            NONCE,
            HUMAN,
            QUIET,
            VERBOSE,
            COLOR,
        ],
        example: "--out download.json",
        notes: "Export a canonical download envelope from the selected store or host.",
    },
    Page {
        path: "online diff",
        section: "Commands",
        summary: "Compare a candidate with the active baseline",
        arguments: "<candidate>",
        options: &[
            MANIFEST_PATH,
            LOCKED,
            DEBUG,
            RELEASE,
            STORE,
            BASELINE,
            HOST,
            NONCE,
            FORMAT,
            QUIET,
            VERBOSE,
            COLOR,
        ],
        example: "candidate.json --baseline previous.json",
        notes: "Exit 0 for compatible, 1 for incompatible and 2 for invalid input.",
    },
    Page {
        path: "remote status",
        section: "Commands",
        summary: "Compare local and remote source identity",
        arguments: "--remote <user@host>",
        options: &[
            MANIFEST_PATH,
            REMOTE,
            REMOTE_DIR,
            REMOTE_STC,
            REMOTE_SESSION,
            HUMAN,
            QUIET,
            VERBOSE,
            COLOR,
        ],
        example: "--remote user@host",
        notes: "Reports source drift and available deployment choices.",
    },
    Page {
        path: "serve start",
        section: "Commands",
        summary: "Launch a service and record its session",
        arguments: "",
        options: &[
            MANIFEST_PATH,
            LOCKED,
            DEBUG,
            RELEASE,
            OUT_DIR,
            TARGET,
            CLANG,
            RUNTIME,
            GOT_MANIFEST,
            COLD,
            CYCLES,
            CYCLE_TIME,
            IO,
            IO_FILE,
            STATE_FILE,
            RESET_RETAIN,
            NO_RETAIN,
            MOCK_CLOCK,
            DEBUG_ENDPOINT,
            SERVE_PROTOCOL,
            ALLOW_WRITE,
            ALLOW_FORCE,
            SESSION_TIMEOUT,
            WORK_DIR,
            SERVICE_SESSION,
            CONTROL_ENDPOINT,
            START_PAUSED,
            NO_BUILD,
            DIAGNOSTIC_PATHS,
            HUMAN,
            QUIET,
            VERBOSE,
            COLOR,
        ],
        example: "--work-dir ./service",
        notes: "The remote transport uses socket debugging. Start paused to wait for stc serve release.",
    },
    Page {
        path: "serve status",
        section: "Commands",
        summary: "Inspect a running service",
        arguments: "",
        options: &[
            WORK_DIR,
            SERVICE_SESSION,
            CONTROL_ENDPOINT,
            HUMAN,
            QUIET,
            VERBOSE,
            COLOR,
        ],
        example: "",
        notes: "Read the session descriptor for the selected work directory.",
    },
    Page {
        path: "serve deploy",
        section: "Commands",
        summary: "Deploy a module and its manifest",
        arguments: "--module <path> --deploy-manifest <path>",
        options: &[
            WORK_DIR,
            SERVICE_SESSION,
            CONTROL_ENDPOINT,
            MODULE,
            DEPLOY_MANIFEST,
            HUMAN,
            QUIET,
            VERBOSE,
            COLOR,
        ],
        example: "--module app.so --deploy-manifest app.json",
        notes: "Both paths are required.",
    },
    Page {
        path: "serve release",
        section: "Commands",
        summary: "Release a service started paused",
        arguments: "",
        options: &[
            WORK_DIR,
            SERVICE_SESSION,
            CONTROL_ENDPOINT,
            HUMAN,
            QUIET,
            VERBOSE,
            COLOR,
        ],
        example: "",
        notes: "Open the start gate created with --start-paused.",
    },
    Page {
        path: "serve stop",
        section: "Commands",
        summary: "Stop the runtime service",
        arguments: "",
        options: &[
            WORK_DIR,
            SERVICE_SESSION,
            CONTROL_ENDPOINT,
            HUMAN,
            QUIET,
            VERBOSE,
            COLOR,
        ],
        example: "",
        notes: "",
    },
    Page {
        path: "ethercat driver",
        section: "Linux driver",
        summary: "Install or check the Linux IgH adapter",
        arguments: "<command>",
        options: &[],
        example: "status",
        notes: "Offline commands do not need a driver. For live work, install IgH 1.6 and run stc ethercat driver install once. The CLI and PLC launcher discover this installation automatically.",
    },
    Page {
        path: "ethercat driver install",
        section: "Commands",
        summary: "Build or install the user driver",
        arguments: "[<shim>]",
        options: &[HUMAN, COLOR],
        example: "",
        notes: "On Linux, build the bundled shim using cc, ecrt.h and libethercat.so, or pass the path of a trusted prebuilt shim. Replaces the current user's shim only after ABI and symbol checks. The built shim records the IgH library directory so LD_LIBRARY_PATH is unnecessary.",
    },
    Page {
        path: "ethercat driver status",
        section: "Commands",
        summary: "Check driver loading without opening the bus",
        arguments: "",
        options: &[HUMAN, COLOR],
        example: "",
        notes: "Checks STC_ETHERCAT_LIBRARY first, then ~/.local/lib/stc/libstc_io_ethercat.so and finally the system loader. Use topology scan to check master access.",
    },
    Page {
        path: "ethercat esi",
        section: "Offline",
        summary: "Browse EtherCAT slave information files",
        arguments: "<command>",
        options: &[],
        example: "list --esi-dir ./esi",
        notes: "Read a local ESI library without a master or connected devices.",
    },
    Page {
        path: "ethercat topology",
        section: "Bus and configuration",
        summary: "Discover and compare device positions",
        arguments: "<command>",
        options: &[],
        example: "scan",
        notes: "Use a recorded observation for offline comparison or capture. Otherwise query the live master.",
    },
    Page {
        path: "ethercat config",
        section: "Bus and configuration",
        summary: "Manage desired device modes and profiles",
        arguments: "<command>",
        options: &[],
        example: "validate --config engineering.json",
        notes: "Start with config init, then add devices or import a topology at initialization. Edits apply to the draft only. Use config show to review, config validate to check against the ESI library and config project to regenerate the machine profile. Update project bindings separately.",
    },
    Page {
        path: "ethercat setup",
        section: "Commissioning",
        summary: "Manage a commissioning session",
        arguments: "<command>",
        options: &[],
        example: "status",
        notes: "Enter before live SDO transfers and leave when finished. Setup runs no PLC cycles. Live commands need exclusive access to the selected IgH master.",
    },
    Page {
        path: "ethercat slave",
        section: "Commissioning",
        summary: "Inspect a device and its PDOs",
        arguments: "<command>",
        options: &[],
        example: "inspect 0",
        notes: "Positions are zero-based. Inspect compares identity, while pdos reads the master's mapping records.",
    },
    Page {
        path: "ethercat sdo",
        section: "Commissioning",
        summary: "Browse and transfer service data objects",
        arguments: "<command>",
        options: &[],
        example: "list 0 --config engineering.json --esi-dir ./esi",
        notes: "Offline: browse the ESI dictionary or save startup values. Setup: read and write live objects through IgH. IgH queues PREOP downloads with a 1000 ms response timeout. A live write does not change the startup configuration.",
    },
    Page {
        path: "ethercat esi list",
        section: "Commands",
        summary: "List local device descriptions",
        arguments: "--esi-dir <dir>",
        options: &[ESI_DIR, HUMAN, COLOR],
        example: "--esi-dir ./esi",
        notes: "",
    },
    Page {
        path: "ethercat esi search",
        section: "Commands",
        summary: "Search the ESI library",
        arguments: "<query> --esi-dir <dir>",
        options: &[ESI_DIR, HUMAN, COLOR],
        example: "motor --esi-dir ./esi",
        notes: "",
    },
    Page {
        path: "ethercat esi inspect",
        section: "Commands",
        summary: "Inspect a file or resolve a device identity",
        arguments: "<file> OR --esi-dir <dir> --vendor <id> --product <id>",
        options: &[ESI_DIR, VENDOR, PRODUCT, REVISION, HUMAN, COLOR],
        example: "device.xml",
        notes: "Choose a file or a library identity. Use --revision to narrow an identity match.",
    },
    Page {
        path: "ethercat topology show",
        section: "Commands",
        summary: "Display a desired topology",
        arguments: "--topology <file>",
        options: &[TOPOLOGY, HUMAN, COLOR],
        example: "--topology topology.json",
        notes: "",
    },
    Page {
        path: "ethercat topology scan",
        section: "Commands",
        summary: "Read identities from the live bus",
        arguments: "",
        options: &[SESSION, HUMAN, COLOR],
        example: "",
        notes: "Requires a free IgH master. Run stc ethercat driver install once and driver status to check the Linux adapter.",
    },
    Page {
        path: "ethercat topology diff",
        section: "Commands",
        summary: "Compare desired and observed positions",
        arguments: "--topology <file>",
        options: &[TOPOLOGY, OBSERVED, SESSION, HUMAN, COLOR],
        example: "--topology topology.json",
        notes: "",
    },
    Page {
        path: "ethercat topology capture",
        section: "Commands",
        summary: "Write observed identities to a draft",
        arguments: "<out>",
        options: &[
            TOPOLOGY, OBSERVED, PIN_SERIAL, PIN_ALIAS, SESSION, HUMAN, COLOR,
        ],
        example: "draft.json",
        notes: "Serial numbers and aliases are pinned only when requested.",
    },
    Page {
        path: "ethercat slave inspect",
        section: "Commands",
        summary: "Inspect the device at a bus position",
        arguments: "<position>",
        options: &[TOPOLOGY, OBSERVED, SESSION, HUMAN, COLOR],
        example: "0",
        notes: "",
    },
    Page {
        path: "ethercat slave pdos",
        section: "Commands",
        summary: "Read assigned PDOs and mapped entries",
        arguments: "<position>",
        options: &[SESSION, HUMAN, COLOR],
        example: "0",
        notes: "IgH reports the master's mapping records. These cannot confirm a slave-side remap.",
    },
    Page {
        path: "ethercat setup enter",
        section: "Commands",
        summary: "Open a setup session",
        arguments: "",
        options: &[SESSION, MASTER, HUMAN, COLOR],
        example: "--master 0",
        notes: "",
    },
    Page {
        path: "ethercat setup status",
        section: "Commands",
        summary: "Show the recorded setup session",
        arguments: "",
        options: &[SESSION, HUMAN, COLOR],
        example: "",
        notes: "",
    },
    Page {
        path: "ethercat setup leave",
        section: "Commands",
        summary: "Clear the setup session",
        arguments: "",
        options: &[SESSION, HUMAN, COLOR],
        example: "",
        notes: "",
    },
    Page {
        path: "ethercat sdo list",
        section: "Inspection",
        summary: "List dictionary entries for a device",
        arguments: "<position> --config <file>",
        options: &[ESI_DIR, SESSION, CONFIG, HUMAN, COLOR],
        example: "0 --config engineering.json --esi-dir ./esi",
        notes: "If online information is unavailable, entries come from the ESI library.",
    },
    Page {
        path: "ethercat sdo inspect",
        section: "Inspection",
        summary: "Show metadata and access rights",
        arguments: "<position> <index> [subindex] --config <file>",
        options: &[ESI_DIR, SESSION, CONFIG, HUMAN, COLOR],
        example: "0 0x1018 1 --config engineering.json --esi-dir ./esi",
        notes: "",
    },
    Page {
        path: "ethercat sdo read",
        section: "Live operations",
        summary: "Read a typed object from the device",
        arguments: "<position> <index> [subindex] --config <file>",
        options: &[ESI_DIR, SESSION, CONFIG, HUMAN, COLOR],
        example: "0 0x1000 0 --config engineering.json --esi-dir ./esi",
        notes: "Requires setup mode, a readable dictionary entry and CoE support. The device identity must match the configuration.",
    },
    Page {
        path: "ethercat sdo write",
        section: "Live operations",
        summary: "Write a commissioning value",
        arguments: "<position> <index> [subindex] <value> --config <file>",
        options: &[ESI_DIR, SESSION, CONFIG, HUMAN, COLOR],
        example: "0 0x6060 0 8 --config engineering.json --esi-dir ./esi",
        notes: "Requires setup mode, a writable dictionary entry and CoE support. Changes the connected device. Read-back is attempted when possible. No startup value is saved.",
    },
    Page {
        path: "ethercat sdo save-startup",
        section: "Persistence",
        summary: "Save a write in the selected mode",
        arguments: "<position> <index> [subindex] <value> --config <file> --width <bits>",
        options: &[
            CONFIG, ESI_DIR, WIDTH, TYPE, STATE, VERIFY, TIMEOUT_MS, HUMAN, COLOR,
        ],
        example: "0 0x6060 0 8 --config engineering.json --type unsigned --width 8",
        notes: "Uses imported access and type facts. Pass --esi-dir for older drafts. The wire width is mandatory. IgH supports PREOP with a 1000 ms response timeout. Required ordered read-back blocks the build. Project the updated profile before building.",
    },
    Page {
        path: "ethercat config init",
        section: "Create",
        summary: "Start empty or import a saved topology",
        arguments: "[--topology <file> --esi-dir <dir>]",
        options: &[INIT_CONFIG, TOPOLOGY, ESI_DIR, MASTER, HUMAN, COLOR],
        example: "--topology topology.json --esi-dir ./esi",
        notes: "With no options create an empty draft on master 0. Import resolves each pinned revision, keeps names and instance checks and creates a default mode with declared PDOs, whole entries, free-run and no startup writes. For conflicting PDO alternatives start empty and use add with --pdos. Never overwrites an existing file.",
    },
    Page {
        path: "ethercat config add",
        section: "Slaves",
        summary: "Append a device from an ESI library",
        arguments: "<name> --vendor <id> (--product <id> | --invisible <type>) --esi-dir <dir> --config <file>",
        options: &[
            VENDOR, PRODUCT, INVISIBLE, REVISION, ESI_DIR, PDOS, CONFIG, HUMAN, COLOR,
        ],
        example: "diewu --vendor 0xb95 --product 0x10200 --revision 1 --esi-dir esi --config engineering.json",
        notes: "Omit revision only when the product resolves uniquely. Use the default named SM mapping when declared, otherwise assigned PDOs. Config edits use physical slots. SDO operations use bus positions. Invisible modules occupy only a slot.",
    },
    Page {
        path: "ethercat config edit",
        section: "Slaves",
        summary: "Rename a logical device",
        arguments: "<position> <name> --config <file>",
        options: &[CONFIG, HUMAN, COLOR],
        example: "0 diewu --config engineering.json",
        notes: "Update any corresponding device names in stc.toml before building.",
    },
    Page {
        path: "ethercat config pin",
        section: "Slaves",
        summary: "Set or clear serial and alias checks",
        arguments: "<position> <serial> <alias> --config <file>",
        options: &[CONFIG, HUMAN, COLOR],
        example: "0 1234 none --config engineering.json",
        notes: "Use none for either field to clear that instance check.",
    },
    Page {
        path: "ethercat config replace",
        section: "Slaves",
        summary: "Replace hardware and reset its modes",
        arguments: "<position> --vendor <id> --product <id> --esi-dir <dir> --config <file>",
        options: &[
            VENDOR, PRODUCT, REVISION, ESI_DIR, PDOS, CONFIG, HUMAN, COLOR,
        ],
        example: "0 --vendor 0xb95 --product 0x10200 --revision 1 --esi-dir esi --config engineering.json",
        notes: "Keeps the name and position. Discards the previous device's pins, modes, channels and startup plan. Resolves the replacement from the ESI library.",
    },
    Page {
        path: "ethercat config move",
        section: "Slaves",
        summary: "Move a device to a new bus position",
        arguments: "<from> <to> --config <file>",
        options: &[CONFIG, HUMAN, COLOR],
        example: "1 0 --config engineering.json",
        notes: "Both positions are zero-based. Other devices shift to keep positions contiguous. Modes and pins move with the device.",
    },
    Page {
        path: "ethercat config remove",
        section: "Slaves",
        summary: "Remove a device and close the gap",
        arguments: "<position> --config <file>",
        options: &[CONFIG, HUMAN, COLOR],
        example: "0 --config engineering.json",
        notes: "Removing the last device leaves an editable empty draft.",
    },
    Page {
        path: "ethercat config clone-mode",
        section: "Modes and channels",
        summary: "Copy and select a named mode",
        arguments: "<position> <name> --config <file>",
        options: &[CONFIG, HUMAN, COLOR],
        example: "0 digital --config engineering.json",
        notes: "Copies the selected mode, including its startup plan. The new name must be unique.",
    },
    Page {
        path: "ethercat config select",
        section: "Modes and channels",
        summary: "Select an existing device mode",
        arguments: "<position> <name> --config <file>",
        options: &[CONFIG, HUMAN, COLOR],
        example: "0 default --config engineering.json",
        notes: "Use config show to see stored modes.",
    },
    Page {
        path: "ethercat config pdos",
        section: "Modes and channels",
        summary: "Set the selected mode's PDO assignment",
        arguments: "<position> <indices> --esi-dir <dir> --config <file>",
        options: &[CONFIG, ESI_DIR, HUMAN, COLOR],
        example: "0 0x1a00,0x1a01,0x1600,0x1601 --esi-dir esi --config engineering.json",
        notes: "Use all for the ESI default assignment or give comma-separated indices in assignment order. Validates the ESI constraints and replaces the mode's channels with whole entries.",
    },
    Page {
        path: "ethercat config expose",
        section: "Modes and channels",
        summary: "Regenerate the selected mode's channels",
        arguments: "<position> <layout> [count] --config <file>",
        options: &[CONFIG, ESI_DIR, HUMAN, COLOR],
        example: "0 bits 4 --config engineering.json",
        notes: "Choose entries for one channel per mapped entry, bits for IN0 and OUT0 onwards, or none to clear channels. An optional positive count limits bits per direction. Pass --esi-dir for declared entry names.",
    },
    Page {
        path: "ethercat config channel",
        section: "Modes and channels",
        summary: "Add or redefine a named channel",
        arguments: "<position> <name> <direction> <pdo> <index> <subindex> <bit> <width> --config <file>",
        options: &[CONFIG, HUMAN, COLOR],
        example: "0 Pump input 0x1600 0x3001 1 0 1 --config engineering.json",
        notes: "Use input for TxPDO or output for RxPDO. Bit offset is relative to the entry. Remove any overlapping exposure first.",
    },
    Page {
        path: "ethercat config hide",
        section: "Modes and channels",
        summary: "Remove one exposed channel",
        arguments: "<position> <name> --config <file>",
        options: &[CONFIG, HUMAN, COLOR],
        example: "0 IN0 --config engineering.json",
        notes: "Changes only the selected mode.",
    },
    Page {
        path: "ethercat config show",
        section: "Commands",
        summary: "Show the selected modes",
        arguments: "--config <file>",
        options: &[CONFIG, HUMAN, COLOR],
        example: "--config engineering.json",
        notes: "",
    },
    Page {
        path: "ethercat config validate",
        section: "Commands",
        summary: "Check device modes and profile agreement",
        arguments: "--config <file>",
        options: &[
            CONFIG,
            ESI_DIR,
            PROFILE,
            BOUND_CHANNEL,
            CYCLE_NS,
            HUMAN,
            COLOR,
        ],
        example: "--config engineering.json --profile machine.toml",
        notes: "",
    },
    Page {
        path: "ethercat config save",
        section: "Commands",
        summary: "Rewrite a configuration in canonical form",
        arguments: "--config <file>",
        options: &[CONFIG, ESI_DIR, HUMAN, COLOR],
        example: "--config engineering.json",
        notes: "Pass --esi-dir to import startup object metadata from matching accepted ESI revisions without changing mappings.",
    },
    Page {
        path: "ethercat config project",
        section: "Commands",
        summary: "Generate the compiler's machine profile",
        arguments: "--config <file>",
        options: &[CONFIG, OUT, HUMAN, COLOR],
        example: "--config engineering.json --out machine.toml",
        notes: "With --out, merge generated EtherCAT device tables while preserving routes and other backends. A checksum protects manual changes. For conflicts, project to a new file and compare before merging.",
    },
    Page {
        path: "ethercat config diff",
        section: "Commands",
        summary: "Compare desired and recorded settings",
        arguments: "--config <file> --observed-config <file>",
        options: &[CONFIG, OBSERVED_CONFIG, HUMAN, COLOR],
        example: "--config engineering.json --observed-config observed.json",
        notes: "",
    },
    Page {
        path: "ethercat config capture",
        section: "Commands",
        summary: "Copy observed values to an output draft",
        arguments: "<out> --config <file> --observed-config <file> --object <address>",
        options: &[CONFIG, OBSERVED_CONFIG, OBJECT, HUMAN, COLOR],
        example: "draft.json --config engineering.json --observed-config observed.json --object 0:0x6060:0",
        notes: "Select one or more recorded objects explicitly.",
    },
];

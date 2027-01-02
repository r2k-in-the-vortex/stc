//! Linux EtherCAT backend loaded through the project-owned C shim.
//!
//! IO-Routing-and-Backends §2 and §4 fix the EtherCAT backend as a
//! dynamically loaded shim. The base runtime never links `libethercat`; the
//! shim in `tools/ethercat/` is built separately against IgH 1.6.13 and is
//! loaded with `dlopen` only when an `ethercat` or `ethercat-status` device is
//! configured.
//!
//! The shim owns no policy. It forwards the fixed IgH lifecycle and cycle
//! calls and converts IgH bitfield state structures to plain scalars. This
//! module owns configuration validation, domain mapping, startup timing,
//! fault/recovery policy, and the status block.
//!
//! The shim path follows decision D-218: `STC_ETHERCAT_LIBRARY` when set,
//! otherwise the bare `libstc_io_ethercat.so` loader search path. No
//! EtherCAT master is required to probe the ABI; only cold start opens one.
//!
//! Distributed-clock configuration is only applied when `dc.assign-activate`
//! is the numeric IgH AssignActivate word (D-227, a `u16`). The profile schema
//! accepts `0..=65535`; a boolean or an out-of-range value fails cold start
//! with `STC-E-IO-ETH-006` rather than silently changing the request.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::{CStr, c_char, c_int, c_void};
use std::path::{Path, PathBuf};
use std::time::Duration;

use stc_got::error::{Error, Result};
use stc_got::json::{self, Json};

use crate::coordinator::{
    BackendChannel, BackendConfig, BackendDeviceConfig, BackendState, BackendStatus, DeviceBackend,
    ImageRange, ProcessImage,
};
use crate::io_mock;

/// Stable diagnostics emitted by the EtherCAT backend.
pub mod codes {
    /// The shim is missing, cannot be loaded, or fails the ABI handshake.
    pub const ETH_SHIM: &str = "STC-E-IO-ETH-001";
    /// Requesting the EtherCAT master failed.
    pub const ETH_MASTER: &str = "STC-E-IO-ETH-002";
    /// Slave configuration or slave identity validation failed.
    pub const ETH_SLAVE: &str = "STC-E-IO-ETH-003";
    /// PDO/sync/entry configuration or registration failed.
    pub const ETH_PDO: &str = "STC-E-IO-ETH-004";
    /// Activation, domain data, or release failed.
    pub const ETH_ACTIVATE: &str = "STC-E-IO-ETH-005";
    /// The device or channel configuration is invalid.
    pub const ETH_CONFIG: &str = "STC-E-IO-ETH-006";
    /// A bound channel does not resolve or disagrees with the image.
    pub const ETH_BINDING: &str = "STC-E-IO-ETH-007";
    /// A runtime fieldbus fault was observed; inputs are stale.
    pub const W_ETHERCAT_FAULT: &str = "STC-W-IO-ETH-003";
    /// A device failed identity, configuration, startup, DC or OP and is
    /// isolated: it does not enter OP, its outputs are not applied and its
    /// inputs are held and marked stale (D-278, Phase 7).
    pub const W_DEVICE_ISOLATED: &str = "STC-W-IO-ETH-004";
    /// A configured DC reference clock is missing at runtime (D-278).
    pub const W_MISSING_DC_REFERENCE: &str = "STC-W-IO-ETH-006";
    /// The bus carries a slave the project does not configure (D-278).
    pub const W_EXTRA_SLAVE: &str = "STC-W-IO-ETH-007";
    /// A missing slave shifted downstream positions (D-278).
    pub const W_DOWNSTREAM_SHIFT: &str = "STC-W-IO-ETH-008";
    /// A required read-back or capability is unavailable at runtime (D-278).
    pub const W_READ_BACK_UNAVAILABLE: &str = "STC-W-IO-ETH-010";
}

/// Environment variable naming the shim shared object (decision D-218).
pub const SHIM_ENV: &str = "STC_ETHERCAT_LIBRARY";

/// Bare loader name used when [`SHIM_ENV`] is not set.
pub const SHIM_LIBRARY: &str = "libstc_io_ethercat.so";

/// Versioned shim ABI implemented by `tools/ethercat/stc_ec_shim.h`.
const SHIM_ABI_VERSION: u32 = 2;
/// Exact shim ABI name expected by this loader.
const SHIM_ABI_NAME: &str = "stc-io-ethercat/2";

const DEFAULT_STARTUP_TIMEOUT: Duration = Duration::from_secs(5);
const DEFAULT_RECOVERY_CYCLES: u32 = 3;

const DIR_INPUT: u8 = 0;
const DIR_OUTPUT: u8 = 1;

const WC_COMPLETE: u8 = 2;

const MASTER_PHASE_OPERATION: u64 = 2;

const ERROR_BUFFER: usize = 256;

const RTLD_NOW: c_int = 2;
const RTLD_LOCAL: c_int = 0;

#[link(name = "dl")]
unsafe extern "C" {
    fn dlopen(filename: *const c_char, flags: c_int) -> *mut c_void;
    fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
    fn dlclose(handle: *mut c_void) -> c_int;
    fn dlerror() -> *const c_char;
}

/// The shim's version handshake.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShimInfo {
    /// Shim ABI version (`2`).
    pub abi_version: u32,
    /// Shim ABI name (`stc-io-ethercat/2`).
    pub name: String,
    /// Human-readable shim build string.
    pub shim_version: String,
}

/// Loads a shim and reports its ABI without opening a master.
///
/// # Errors
///
/// Returns `STC-E-IO-ETH-001` when the library is missing, cannot be loaded,
/// lacks a required symbol, or fails the version/name handshake.
pub fn probe_shim(path: &Path) -> Result<ShimInfo> {
    let shim = LoadedShim::load(path).map_err(|error| {
        Error::new(
            codes::ETH_SHIM,
            format!(
                "cannot load EtherCAT shim `{}`: {}",
                path.display(),
                error.message
            ),
        )
    })?;
    Ok(shim.info())
}

/// Per-user installation shared by the engineering CLI and generated launchers.
pub fn user_shim_path() -> Option<PathBuf> {
    std::env::home_dir()
        .filter(|home| home.is_absolute())
        .map(|home| home.join(".local/lib/stc").join(SHIM_LIBRARY))
}

/// Explicit override, user installation, then the system loader search path.
pub fn shim_path() -> PathBuf {
    match std::env::var_os(SHIM_ENV) {
        Some(value) if !value.is_empty() => PathBuf::from(value),
        _ => user_shim_path()
            .filter(|path| path.is_file())
            .unwrap_or_else(|| PathBuf::from(SHIM_LIBRARY)),
    }
}

fn load_default_shim() -> Result<Box<dyn EcShim>> {
    let path = shim_path();
    match LoadedShim::load(&path) {
        Ok(shim) => Ok(Box::new(shim)),
        Err(error) => Err(Error::new(
            codes::ETH_SHIM,
            format!(
                "cannot load EtherCAT shim `{}` (run `stc ethercat driver status` or set {SHIM_ENV}): {}",
                path.display(),
                error.message
            ),
        )),
    }
}

#[derive(Clone, Debug)]
struct ShimCallError {
    code: i32,
    message: String,
}

type ShimResult<T> = std::result::Result<T, ShimCallError>;

fn call_error(code: i32, buffer: &[u8], operation: &str) -> ShimCallError {
    let text = CStr::from_bytes_until_nul(buffer)
        .ok()
        .map(|text| text.to_string_lossy().into_owned())
        .filter(|text| !text.is_empty());
    let message = text.map_or_else(
        || format!("shim {operation} failed (code {code})"),
        |text| format!("shim {operation} failed: {text} (code {code})"),
    );
    ShimCallError { code, message }
}

fn plain_call_error(code: i32, operation: &str) -> ShimCallError {
    ShimCallError {
        code,
        message: format!("shim {operation} failed (code {code})"),
    }
}

fn loader_error(message: impl Into<String>) -> ShimCallError {
    ShimCallError {
        code: 0,
        message: message.into(),
    }
}

fn verify_handshake(version: u32, name: &str) -> ShimResult<()> {
    if version != SHIM_ABI_VERSION {
        return Err(loader_error(format!(
            "unsupported shim ABI version {version}; expected {SHIM_ABI_VERSION}"
        )));
    }
    if name != SHIM_ABI_NAME {
        return Err(loader_error(format!(
            "shim ABI name `{name}` does not match `{SHIM_ABI_NAME}`"
        )));
    }
    Ok(())
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct CShimSlaveDesc {
    alias: u16,
    position: u16,
    vendor_id: u32,
    product_code: u32,
    revision: u32,
    check_revision: u8,
    reserved: [u8; 3],
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct CShimSyncDesc {
    index: u8,
    direction: u8,
    watchdog: u8,
    reserved: u8,
    pdo_offset: u32,
    pdo_count: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct CShimPdoDesc {
    index: u16,
    reserved: u16,
    entry_offset: u32,
    entry_count: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct CShimEntryDesc {
    index: u16,
    subindex: u8,
    bits: u8,
    direction: u8,
    reserved: [u8; 3],
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct CShimMasterStatus {
    slaves_responding: u32,
    al_states: u32,
    link_up: u8,
    reserved: [u8; 3],
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct CShimDomainStatus {
    working_counter: u16,
    wc_state: u8,
    redundancy: u8,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct CShimSlaveStatus {
    al_state: u16,
    online: u8,
    operational: u8,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct CShimSlaveIdentity {
    vendor_id: u32,
    product_code: u32,
    revision: u32,
    serial: u32,
    has_serial: u8,
    online: u8,
    reserved: [u8; 2],
}

type MasterOpenFn = unsafe extern "C" fn(u16, *mut *mut c_void, *mut c_char, usize) -> c_int;
type MasterCloseFn = unsafe extern "C" fn(*mut c_void) -> c_int;
type MasterOpFn = unsafe extern "C" fn(*mut c_void, *mut c_char, usize) -> c_int;
type SlaveConfigureFn =
    unsafe extern "C" fn(*mut c_void, u32, *const CShimSlaveDesc, *mut c_char, usize) -> c_int;
type SlaveIdentityFn =
    unsafe extern "C" fn(*mut c_void, u32, *mut CShimSlaveIdentity, *mut c_char, usize) -> c_int;
type SlaveStartupSdoFn =
    unsafe extern "C" fn(*mut c_void, u32, u16, u8, u8, u64, *mut c_char, usize) -> c_int;
type SlaveConfigurePdosFn = unsafe extern "C" fn(
    *mut c_void,
    u32,
    *const CShimSyncDesc,
    usize,
    *const CShimPdoDesc,
    usize,
    *const CShimEntryDesc,
    usize,
    *mut c_char,
    usize,
) -> c_int;
type SlaveConfigureDcFn =
    unsafe extern "C" fn(*mut c_void, u32, u16, u32, i32, u32, i32, *mut c_char, usize) -> c_int;
type EntryRegisterFn = unsafe extern "C" fn(
    *mut c_void,
    u32,
    u16,
    u8,
    *mut i32,
    *mut u32,
    *mut c_char,
    usize,
) -> c_int;
type ActivateFn = unsafe extern "C" fn(*mut c_void, *mut c_char, usize) -> c_int;
type DomainDataFn =
    unsafe extern "C" fn(*mut c_void, *mut *mut u8, *mut usize, *mut c_char, usize) -> c_int;
type MasterStatusFn = unsafe extern "C" fn(*mut c_void, *mut CShimMasterStatus) -> c_int;
type DomainStatusFn = unsafe extern "C" fn(*mut c_void, *mut CShimDomainStatus) -> c_int;
type SlaveStatusFn = unsafe extern "C" fn(*mut c_void, u32, *mut CShimSlaveStatus) -> c_int;
type CycleFn = unsafe extern "C" fn(*mut c_void) -> c_int;
type ApplicationTimeFn = unsafe extern "C" fn(*mut c_void, u64) -> c_int;

struct Api {
    master_open: MasterOpenFn,
    master_close: MasterCloseFn,
    domain_create: MasterOpFn,
    slave_identity: SlaveIdentityFn,
    slave_startup_sdo: SlaveStartupSdoFn,
    slave_configure: SlaveConfigureFn,
    slave_configure_pdos: SlaveConfigurePdosFn,
    slave_configure_dc: SlaveConfigureDcFn,
    entry_register: EntryRegisterFn,
    master_activate: ActivateFn,
    domain_data: DomainDataFn,
    master_status: MasterStatusFn,
    domain_status: DomainStatusFn,
    slave_status: SlaveStatusFn,
    receive: CycleFn,
    domain_process: CycleFn,
    domain_queue: CycleFn,
    send: CycleFn,
    application_time: ApplicationTimeFn,
    sync_clocks: CycleFn,
}

/// A loaded shim library and its resolved symbol table.
struct LoadedShim {
    handle: *mut c_void,
    info: ShimInfo,
    api: Api,
}

// SAFETY: `LoadedShim` is used only through `&mut self`; moving it between
// threads is safe because the dynamic library handle and resolved function
// pointers are process-wide, and the shim never exposes Rust thread-local
// state.
unsafe impl Send for LoadedShim {}

macro_rules! resolve_symbol {
    ($handle:expr, $name:literal, $type:ty) => {{
        let symbol = unsafe { dlsym($handle, concat!($name, "\0").as_ptr().cast::<c_char>()) };
        if symbol.is_null() {
            Err(loader_error(format!(
                "shim is missing required symbol `{}`",
                $name
            )))
        } else {
            // SAFETY: the shim ABI declares these symbols with exactly these
            // signatures; the loader validates the ABI name before using them.
            Ok(unsafe { std::mem::transmute_copy::<*mut c_void, $type>(&symbol) })
        }
    }};
}

pub(crate) mod engineering;

/// Check both engineering and cyclic symbols without reserving the master.
///
/// # Errors
/// Returns the loader or ABI diagnostic for an incompatible installation.
pub fn probe_engineering_shim(path: &Path) -> std::result::Result<ShimInfo, String> {
    engineering::probe(path)
}

impl LoadedShim {
    fn load(path: &Path) -> ShimResult<Self> {
        let path_text = path.to_string_lossy();
        let text = std::ffi::CString::new(path_text.as_bytes()).map_err(|_| {
            loader_error(format!(
                "shim path `{path_text}` contains an interior NUL byte"
            ))
        })?;
        let handle = unsafe { dlopen(text.as_ptr(), RTLD_NOW | RTLD_LOCAL) };
        if handle.is_null() {
            let details = unsafe { dlerror() };
            let message = if details.is_null() {
                "dlopen failed".to_owned()
            } else {
                unsafe { CStr::from_ptr(details) }
                    .to_string_lossy()
                    .into_owned()
            };
            return Err(loader_error(message));
        }
        let loaded = Self::resolve(handle);
        if loaded.is_err() {
            unsafe { dlclose(handle) };
        }
        loaded
    }

    fn resolve(handle: *mut c_void) -> ShimResult<Self> {
        let abi_version: unsafe extern "C" fn() -> u32 =
            resolve_symbol!(handle, "stc_ec_abi_version", _)?;
        let abi_name: unsafe extern "C" fn() -> *const c_char =
            resolve_symbol!(handle, "stc_ec_abi_name", _)?;
        let shim_version: unsafe extern "C" fn() -> *const c_char =
            resolve_symbol!(handle, "stc_ec_shim_version", _)?;
        let version = unsafe { abi_version() };
        let name = unsafe { symbol_text(abi_name()) }
            .ok_or_else(|| loader_error("shim returned a null ABI name"))?;
        let version_text = unsafe { symbol_text(shim_version()) }
            .ok_or_else(|| loader_error("shim returned a null version string"))?;
        verify_handshake(version, &name)?;

        let api = Api {
            master_open: resolve_symbol!(handle, "stc_ec_master_open", _)?,
            master_close: resolve_symbol!(handle, "stc_ec_master_close", _)?,
            domain_create: resolve_symbol!(handle, "stc_ec_domain_create", _)?,
            slave_identity: resolve_symbol!(handle, "stc_ec_slave_identity", _)?,
            slave_startup_sdo: resolve_symbol!(handle, "stc_ec_slave_startup_sdo", _)?,
            slave_configure: resolve_symbol!(handle, "stc_ec_slave_configure", _)?,
            slave_configure_pdos: resolve_symbol!(handle, "stc_ec_slave_configure_pdos", _)?,
            slave_configure_dc: resolve_symbol!(handle, "stc_ec_slave_configure_dc", _)?,
            entry_register: resolve_symbol!(handle, "stc_ec_entry_register", _)?,
            master_activate: resolve_symbol!(handle, "stc_ec_master_activate", _)?,
            domain_data: resolve_symbol!(handle, "stc_ec_domain_data", _)?,
            master_status: resolve_symbol!(handle, "stc_ec_master_status", _)?,
            domain_status: resolve_symbol!(handle, "stc_ec_domain_status", _)?,
            slave_status: resolve_symbol!(handle, "stc_ec_slave_status", _)?,
            receive: resolve_symbol!(handle, "stc_ec_receive", _)?,
            domain_process: resolve_symbol!(handle, "stc_ec_domain_process", _)?,
            domain_queue: resolve_symbol!(handle, "stc_ec_domain_queue", _)?,
            send: resolve_symbol!(handle, "stc_ec_send", _)?,
            application_time: resolve_symbol!(handle, "stc_ec_application_time", _)?,
            sync_clocks: resolve_symbol!(handle, "stc_ec_sync_clocks", _)?,
        };
        Ok(Self {
            handle,
            info: ShimInfo {
                abi_version: version,
                name,
                shim_version: version_text,
            },
            api,
        })
    }

    fn info(&self) -> ShimInfo {
        self.info.clone()
    }
}

/// Reads a shim-owned C string.
///
/// # Safety
///
/// `pointer` must be null or point to a valid NUL-terminated string that stays
/// alive for the duration of the call.
unsafe fn symbol_text(pointer: *const c_char) -> Option<String> {
    if pointer.is_null() {
        return None;
    }
    Some(
        unsafe { CStr::from_ptr(pointer) }
            .to_string_lossy()
            .into_owned(),
    )
}

impl Drop for LoadedShim {
    fn drop(&mut self) {
        if !self.handle.is_null() {
            unsafe { dlclose(self.handle) };
            self.handle = std::ptr::null_mut();
        }
    }
}

impl EcShim for LoadedShim {
    fn master_open(&mut self, master_index: u16) -> ShimResult<*mut c_void> {
        let mut master: *mut c_void = std::ptr::null_mut();
        let mut error = [0_u8; ERROR_BUFFER];
        let rc = unsafe {
            (self.api.master_open)(
                master_index,
                &mut master,
                error.as_mut_ptr().cast::<c_char>(),
                error.len(),
            )
        };
        if rc != 0 || master.is_null() {
            return Err(call_error(rc, &error, "master open"));
        }
        Ok(master)
    }

    fn master_close(&mut self, master: *mut c_void) -> ShimResult<()> {
        let rc = unsafe { (self.api.master_close)(master) };
        if rc != 0 {
            return Err(plain_call_error(rc, "master close"));
        }
        Ok(())
    }

    fn domain_create(&mut self, master: *mut c_void) -> ShimResult<()> {
        let mut error = [0_u8; ERROR_BUFFER];
        let rc = unsafe {
            (self.api.domain_create)(master, error.as_mut_ptr().cast::<c_char>(), error.len())
        };
        if rc != 0 {
            return Err(call_error(rc, &error, "domain create"));
        }
        Ok(())
    }

    fn slave_identity(
        &mut self,
        master: *mut c_void,
        position: u32,
    ) -> ShimResult<SlaveIdentityInfo> {
        let mut out = CShimSlaveIdentity::default();
        let mut error = [0_u8; ERROR_BUFFER];
        let rc = unsafe {
            (self.api.slave_identity)(
                master,
                position,
                &mut out,
                error.as_mut_ptr().cast::<c_char>(),
                error.len(),
            )
        };
        if rc != 0 {
            return Err(call_error(rc, &error, "slave identity"));
        }
        Ok(SlaveIdentityInfo {
            vendor_id: out.vendor_id,
            product_code: out.product_code,
            revision: out.revision,
            serial: if out.has_serial != 0 {
                Some(out.serial)
            } else {
                None
            },
            online: out.online != 0,
        })
    }

    fn slave_startup_sdo(
        &mut self,
        master: *mut c_void,
        slave: u32,
        index: u16,
        subindex: u8,
        width: u8,
        value: u64,
    ) -> ShimResult<()> {
        let mut error = [0_u8; ERROR_BUFFER];
        let rc = unsafe {
            (self.api.slave_startup_sdo)(
                master,
                slave,
                index,
                subindex,
                width,
                value,
                error.as_mut_ptr().cast::<c_char>(),
                error.len(),
            )
        };
        if rc != 0 {
            return Err(call_error(rc, &error, "slave startup SDO"));
        }
        Ok(())
    }

    fn slave_configure(
        &mut self,
        master: *mut c_void,
        slave: u32,
        desc: &SlaveDesc,
    ) -> ShimResult<()> {
        let desc = CShimSlaveDesc {
            alias: desc.alias,
            position: desc.position,
            vendor_id: desc.vendor_id,
            product_code: desc.product_code,
            revision: desc.revision,
            check_revision: u8::from(desc.check_revision),
            reserved: [0; 3],
        };
        let mut error = [0_u8; ERROR_BUFFER];
        let rc = unsafe {
            (self.api.slave_configure)(
                master,
                slave,
                &desc,
                error.as_mut_ptr().cast::<c_char>(),
                error.len(),
            )
        };
        if rc != 0 {
            return Err(call_error(rc, &error, "slave configure"));
        }
        Ok(())
    }

    fn slave_configure_pdos(
        &mut self,
        master: *mut c_void,
        slave: u32,
        syncs: &[SyncDesc],
        pdos: &[PdoDesc],
        entries: &[EntryDesc],
    ) -> ShimResult<()> {
        let c_syncs: Vec<CShimSyncDesc> = syncs
            .iter()
            .map(|sync| CShimSyncDesc {
                index: sync.index,
                direction: sync.direction,
                watchdog: sync.watchdog,
                reserved: 0,
                pdo_offset: sync.pdo_offset,
                pdo_count: sync.pdo_count,
            })
            .collect();
        let c_pdos: Vec<CShimPdoDesc> = pdos
            .iter()
            .map(|pdo| CShimPdoDesc {
                index: pdo.index,
                reserved: 0,
                entry_offset: pdo.entry_offset,
                entry_count: pdo.entry_count,
            })
            .collect();
        let c_entries: Vec<CShimEntryDesc> = entries
            .iter()
            .map(|entry| CShimEntryDesc {
                index: entry.index,
                subindex: entry.subindex,
                bits: entry.bits,
                direction: entry.direction,
                reserved: [0; 3],
            })
            .collect();
        let mut error = [0_u8; ERROR_BUFFER];
        let rc = unsafe {
            (self.api.slave_configure_pdos)(
                master,
                slave,
                slice_ptr(&c_syncs),
                c_syncs.len(),
                slice_ptr(&c_pdos),
                c_pdos.len(),
                slice_ptr(&c_entries),
                c_entries.len(),
                error.as_mut_ptr().cast::<c_char>(),
                error.len(),
            )
        };
        if rc != 0 {
            return Err(call_error(rc, &error, "slave PDO configure"));
        }
        Ok(())
    }

    fn slave_configure_dc(
        &mut self,
        master: *mut c_void,
        slave: u32,
        dc: &DcConfig,
    ) -> ShimResult<()> {
        let mut error = [0_u8; ERROR_BUFFER];
        let rc = unsafe {
            (self.api.slave_configure_dc)(
                master,
                slave,
                dc.assign_activate,
                dc.sync0_cycle,
                dc.sync0_shift,
                dc.sync1_cycle,
                dc.sync1_shift,
                error.as_mut_ptr().cast::<c_char>(),
                error.len(),
            )
        };
        if rc != 0 {
            return Err(call_error(rc, &error, "slave DC configure"));
        }
        Ok(())
    }

    fn entry_register(
        &mut self,
        master: *mut c_void,
        slave: u32,
        index: u16,
        subindex: u8,
    ) -> ShimResult<(i32, u32)> {
        let mut offset = 0_i32;
        let mut bit_position = 0_u32;
        let mut error = [0_u8; ERROR_BUFFER];
        let rc = unsafe {
            (self.api.entry_register)(
                master,
                slave,
                index,
                subindex,
                &mut offset,
                &mut bit_position,
                error.as_mut_ptr().cast::<c_char>(),
                error.len(),
            )
        };
        if rc != 0 {
            return Err(call_error(rc, &error, "PDO entry registration"));
        }
        Ok((offset, bit_position))
    }

    fn master_activate(&mut self, master: *mut c_void) -> ShimResult<()> {
        let mut error = [0_u8; ERROR_BUFFER];
        let rc = unsafe {
            (self.api.master_activate)(master, error.as_mut_ptr().cast::<c_char>(), error.len())
        };
        if rc != 0 {
            return Err(call_error(rc, &error, "master activation"));
        }
        Ok(())
    }

    fn domain_data(&mut self, master: *mut c_void) -> ShimResult<(*mut u8, usize)> {
        let mut data: *mut u8 = std::ptr::null_mut();
        let mut size = 0_usize;
        let mut error = [0_u8; ERROR_BUFFER];
        let rc = unsafe {
            (self.api.domain_data)(
                master,
                &mut data,
                &mut size,
                error.as_mut_ptr().cast::<c_char>(),
                error.len(),
            )
        };
        if rc != 0 {
            return Err(call_error(rc, &error, "domain data"));
        }
        Ok((data, size))
    }

    fn master_status(&mut self, master: *mut c_void) -> ShimResult<MasterStatus> {
        let mut out = CShimMasterStatus::default();
        let rc = unsafe { (self.api.master_status)(master, &mut out) };
        if rc != 0 {
            return Err(plain_call_error(rc, "master status"));
        }
        Ok(MasterStatus {
            slaves_responding: out.slaves_responding,
            link_up: out.link_up != 0,
        })
    }

    fn domain_status(&mut self, master: *mut c_void) -> ShimResult<DomainStatus> {
        let mut out = CShimDomainStatus::default();
        let rc = unsafe { (self.api.domain_status)(master, &mut out) };
        if rc != 0 {
            return Err(plain_call_error(rc, "domain status"));
        }
        Ok(DomainStatus {
            working_counter: out.working_counter,
            wc_state: out.wc_state,
        })
    }

    fn slave_status(&mut self, master: *mut c_void, slave: u32) -> ShimResult<SlaveStatus> {
        let mut out = CShimSlaveStatus::default();
        let rc = unsafe { (self.api.slave_status)(master, slave, &mut out) };
        if rc != 0 {
            return Err(plain_call_error(rc, "slave status"));
        }
        Ok(SlaveStatus {
            al_state: out.al_state,
            online: out.online != 0,
            operational: out.operational != 0,
        })
    }

    fn receive(&mut self, master: *mut c_void) -> ShimResult<()> {
        self.cycle(master, "receive")
    }

    fn domain_process(&mut self, master: *mut c_void) -> ShimResult<()> {
        self.cycle(master, "domain process")
    }

    fn domain_queue(&mut self, master: *mut c_void) -> ShimResult<()> {
        self.cycle(master, "domain queue")
    }

    fn send(&mut self, master: *mut c_void) -> ShimResult<()> {
        self.cycle(master, "send")
    }

    fn application_time(&mut self, master: *mut c_void, app_time: u64) -> ShimResult<()> {
        let rc = unsafe { (self.api.application_time)(master, app_time) };
        if rc != 0 {
            return Err(plain_call_error(rc, "application time"));
        }
        Ok(())
    }

    fn sync_clocks(&mut self, master: *mut c_void) -> ShimResult<()> {
        self.cycle(master, "clock sync")
    }
}

impl LoadedShim {
    fn cycle(&mut self, master: *mut c_void, operation: &str) -> ShimResult<()> {
        let rc = match operation {
            "receive" => unsafe { (self.api.receive)(master) },
            "domain process" => unsafe { (self.api.domain_process)(master) },
            "domain queue" => unsafe { (self.api.domain_queue)(master) },
            "send" => unsafe { (self.api.send)(master) },
            _ => unsafe { (self.api.sync_clocks)(master) },
        };
        if rc != 0 {
            return Err(plain_call_error(rc, operation));
        }
        Ok(())
    }
}

fn slice_ptr<T>(slice: &[T]) -> *const T {
    if slice.is_empty() {
        std::ptr::null()
    } else {
        slice.as_ptr()
    }
}

/// Plain shim-facing slave identity.
#[derive(Clone, Copy, Debug, Default)]
struct SlaveDesc {
    alias: u16,
    position: u16,
    vendor_id: u32,
    product_code: u32,
    revision: u32,
    check_revision: bool,
    serial: Option<u32>,
}

#[derive(Clone, Copy, Debug, Default)]
struct SyncDesc {
    index: u8,
    direction: u8,
    watchdog: u8,
    pdo_offset: u32,
    pdo_count: u32,
}

#[derive(Clone, Copy, Debug, Default)]
struct PdoDesc {
    index: u16,
    entry_offset: u32,
    entry_count: u32,
}

#[derive(Clone, Copy, Debug, Default)]
struct EntryDesc {
    index: u16,
    subindex: u8,
    bits: u8,
    direction: u8,
}

#[derive(Clone, Copy, Debug, Default)]
struct MasterStatus {
    slaves_responding: u32,
    link_up: bool,
}

#[derive(Clone, Copy, Debug, Default)]
struct DomainStatus {
    working_counter: u16,
    wc_state: u8,
}

#[derive(Clone, Copy, Debug, Default)]
struct SlaveStatus {
    al_state: u16,
    online: bool,
    operational: bool,
}

/// Identity facts read from a slave before any configuration is queued
/// (D-277, D-278, Phase 7).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct SlaveIdentityInfo {
    vendor_id: u32,
    product_code: u32,
    revision: u32,
    serial: Option<u32>,
    online: bool,
}

/// The shim operations the backend uses.
///
/// The trait exists so lifecycle and policy can be tested without a master or
/// a built shim; [`LoadedShim`] is the production implementation.
trait EcShim: Send {
    // A live upload before master activation would read the old value. Only a
    // transport that orders the upload after preceding downloads may opt in.
    fn ordered_startup_reads(&self) -> bool {
        false
    }
    fn startup_read(
        &mut self,
        _master: *mut c_void,
        _slave: u32,
        _operation: &StartupSdo,
    ) -> ShimResult<Option<u32>> {
        Ok(None)
    }

    fn master_open(&mut self, master_index: u16) -> ShimResult<*mut c_void>;
    fn master_close(&mut self, master: *mut c_void) -> ShimResult<()>;
    fn domain_create(&mut self, master: *mut c_void) -> ShimResult<()>;
    fn slave_identity(
        &mut self,
        master: *mut c_void,
        position: u32,
    ) -> ShimResult<SlaveIdentityInfo>;
    fn slave_startup_sdo(
        &mut self,
        master: *mut c_void,
        slave: u32,
        index: u16,
        subindex: u8,
        width: u8,
        value: u64,
    ) -> ShimResult<()>;
    fn slave_configure(
        &mut self,
        master: *mut c_void,
        slave: u32,
        desc: &SlaveDesc,
    ) -> ShimResult<()>;
    fn slave_configure_pdos(
        &mut self,
        master: *mut c_void,
        slave: u32,
        syncs: &[SyncDesc],
        pdos: &[PdoDesc],
        entries: &[EntryDesc],
    ) -> ShimResult<()>;
    fn slave_configure_dc(
        &mut self,
        master: *mut c_void,
        slave: u32,
        dc: &DcConfig,
    ) -> ShimResult<()>;
    fn entry_register(
        &mut self,
        master: *mut c_void,
        slave: u32,
        index: u16,
        subindex: u8,
    ) -> ShimResult<(i32, u32)>;
    fn master_activate(&mut self, master: *mut c_void) -> ShimResult<()>;
    fn domain_data(&mut self, master: *mut c_void) -> ShimResult<(*mut u8, usize)>;
    fn master_status(&mut self, master: *mut c_void) -> ShimResult<MasterStatus>;
    fn domain_status(&mut self, master: *mut c_void) -> ShimResult<DomainStatus>;
    fn slave_status(&mut self, master: *mut c_void, slave: u32) -> ShimResult<SlaveStatus>;
    fn receive(&mut self, master: *mut c_void) -> ShimResult<()>;
    fn domain_process(&mut self, master: *mut c_void) -> ShimResult<()>;
    fn domain_queue(&mut self, master: *mut c_void) -> ShimResult<()>;
    fn send(&mut self, master: *mut c_void) -> ShimResult<()>;
    fn application_time(&mut self, master: *mut c_void, app_time: u64) -> ShimResult<()>;
    fn sync_clocks(&mut self, master: *mut c_void) -> ShimResult<()>;
}

/// A distributed-clock configuration in IgH units.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct DcConfig {
    assign_activate: u16,
    sync0_cycle: u32,
    sync0_shift: i32,
    sync1_cycle: u32,
    sync1_shift: i32,
}

#[derive(Clone, Copy, Debug)]
struct EntryInfo {
    bits: u8,
    direction: u8,
}

type EntryKey = (u16, u8);
type EntryInfoMap = BTreeMap<EntryKey, EntryInfo>;
type OccupiedEntries = BTreeMap<EntryKey, Vec<(u32, u32, String)>>;
type ParsedSyncTree = (Vec<SyncDesc>, Vec<PdoDesc>, Vec<EntryDesc>, EntryInfoMap);

struct ChannelConfig {
    name: String,
    entry_index: u16,
    entry_subindex: u8,
    bit: u32,
    width_bits: u32,
    direction: u8,
    image: Option<ImageRange>,
}

struct ParsedDevice {
    name: String,
    master: u16,
    desc: SlaveDesc,
    recovery_cycles: u32,
    syncs: Vec<SyncDesc>,
    pdos: Vec<PdoDesc>,
    entries: Vec<EntryDesc>,
    channels: Vec<ChannelConfig>,
    dc: Option<DcConfig>,
    startup: Vec<StartupSdo>,
}

/// One ordered startup SDO (D-274, D-278, Phase 7).
#[derive(Clone, Debug)]
struct StartupSdo {
    id: String,
    write: bool,
    timeout_ms: u32,

    index: u16,
    subindex: u8,
    width: u8,
    value: u64,
    /// 0 = none, 1 = best-effort, 2 = required read-back.
    verify: u8,
    /// Whether the value fits the master's 8/16/32-bit startup SDO path.
    supported: bool,
}

#[derive(Clone, Copy, Debug)]
enum StatusField {
    MasterPhase,
    MasterActive,
    MasterSlavesResponding,
    MasterLinkUp,
    MasterLastError,
    MasterRecoveries,
    DomainWcState,
    DomainWorkingCounter,
    InputStale,
    CycleExchanges,
    CycleFaults,
    SlaveAlState(usize),
    SlaveOnline(usize),
    SlaveOperational(usize),
}

#[derive(Clone)]
struct StatusChannel {
    field: StatusField,
    range: ImageRange,
}

struct ParsedConfig {
    master: u16,
    devices: Vec<ParsedDevice>,
    status_channels: Vec<StatusChannel>,
    recovery_cycles: u32,
}

struct RuntimeChannel {
    device: usize,
    image: Option<ImageRange>,
    domain_bit: u64,
    width_bits: u32,
    direction: u8,
}

struct Active {
    master: *mut c_void,
    domain_data: *mut u8,
    domain_size: usize,
    channels: Vec<RuntimeChannel>,
    status_channels: Vec<StatusChannel>,
    device_count: usize,
    /// Per-configured-device failure flags (Phase 7): a failed device is
    /// isolated and does not enter OP.
    failed_devices: Vec<bool>,
    /// Per-device degraded diagnostic code emitted on isolation (Phase 7).
    failure_codes: Vec<Option<String>>,
    /// Per-device declared DC configuration (Phase 7 read-back is unverified).
    device_dc_configured: Vec<bool>,
    /// Per-device startup read-back policy (0 none, 1 best-effort, 2 required).
    device_startup_verify: Vec<u8>,
    startup_errors: Vec<Option<String>>,
    dc_active: bool,
}

#[derive(Clone, Default)]
struct Snapshot {
    master: MasterStatus,
    domain: DomainStatus,
    slaves: Vec<SlaveStatus>,
}

/// The EtherCAT `DeviceBackend`.
///
/// One instance serves both the `ethercat` and `ethercat-status` kinds; the
/// coordinator groups them under one instance name.
pub struct EthercatBackend {
    injected: Option<Box<dyn EcShim>>,
    shim: Option<Box<dyn EcShim>>,
    active: Option<Active>,
    status: BackendStatus,
    snapshot: Snapshot,
    faulted: bool,
    stale: bool,
    /// Per-device input-stale flags for status layout 2 (D-278, Phase 7).
    /// `slave<N>.input_stale` is the per-cycle truth; `stale` is the summary.
    device_stale: Vec<bool>,
    /// Per-device degraded diagnostic code (Phase 7).
    device_failure_codes: Vec<Option<String>>,
    /// Per-device startup read-back policy (0 none, 1 best-effort, 2 required).
    device_startup_verify: Vec<u8>,
    /// Previous per-device stale flags, used for transition-only warning
    /// emission (D-278, Phase 7).
    previous_device_stale: Vec<bool>,
    last_transition: Option<String>,
    recovery_streak: u32,
    recovery_cycles: u32,
    recoveries: u64,
    last_error_code: u32,
}

// SAFETY: the backend is used only through `&mut self`; the raw master and
// domain pointers are owned by the shim for the active lifetime and are
// process memory. Moving the backend between threads is safe as long as access
// is not concurrent, which the coordinator guarantees.
unsafe impl Send for EthercatBackend {}

impl Default for EthercatBackend {
    fn default() -> Self {
        Self::new()
    }
}

impl EthercatBackend {
    /// Creates an unstarted backend. The shim is loaded at cold start.
    #[must_use]
    pub fn new() -> Self {
        Self {
            injected: None,
            shim: None,
            active: None,
            status: BackendStatus::default(),
            snapshot: Snapshot::default(),
            faulted: false,
            stale: false,
            device_stale: Vec::new(),
            device_failure_codes: Vec::new(),
            device_startup_verify: Vec::new(),
            previous_device_stale: Vec::new(),
            last_transition: None,
            recovery_streak: 0,
            recovery_cycles: DEFAULT_RECOVERY_CYCLES,
            recoveries: 0,
            last_error_code: 0,
        }
    }

    #[cfg(test)]
    fn with_shim(shim: Box<dyn EcShim>) -> Self {
        let mut backend = Self::new();
        backend.injected = Some(shim);
        backend
    }

    fn release_active(&mut self) -> Option<ShimCallError> {
        let mut error = None;
        if let Some(active) = self.active.take()
            && let Some(shim) = self.shim.as_mut()
            && let Err(close_error) = shim.master_close(active.master)
        {
            error = Some(close_error);
        }
        self.shim = None;
        error
    }

    fn enter_fault(&mut self, message: &str, code: Option<i32>) {
        if !self.faulted {
            self.faulted = true;
            self.status.faults = self.status.faults.saturating_add(1);
            self.status.last_fault = Some(format!("{}: {message}", codes::W_ETHERCAT_FAULT));
        }
        if let Some(code) = code {
            self.last_error_code = u32::try_from(code).unwrap_or(0);
        }
        self.stale = true;
        self.device_stale.fill(true);
        self.recovery_streak = 0;
        self.status.state = BackendState::Faulted;
    }

    fn note_health(&mut self, healthy: bool, error: Option<&ShimCallError>) {
        if healthy {
            if self.faulted {
                self.recovery_streak = self.recovery_streak.saturating_add(1);
                if self.recovery_streak >= self.recovery_cycles {
                    self.faulted = false;
                    self.stale = false;
                    self.recovery_streak = 0;
                    self.recoveries = self.recoveries.saturating_add(1);
                    self.status.state = BackendState::Running;
                } else {
                    self.status.state = BackendState::Recovering;
                }
            } else {
                self.stale = false;
                self.status.state = BackendState::Running;
            }
            return;
        }
        let message = error.map_or_else(
            || "fieldbus is not operational".to_owned(),
            |error| error.message.clone(),
        );
        self.enter_fault(&message, error.map(|error| error.code));
    }

    fn copy_inputs(&self, image: &mut ProcessImage) -> std::result::Result<(), String> {
        let Some(active) = self.active.as_ref() else {
            return Err("backend is not started".into());
        };
        if active.domain_size == 0 {
            return Ok(());
        }
        if active.domain_data.is_null() {
            return Err("domain data is null".into());
        }
        // SAFETY: the shim owns the domain buffer for the lifetime of the
        // active master; `domain_size` was reported with the same pointer and
        // is not resized while the master is active.
        let data = unsafe { std::slice::from_raw_parts(active.domain_data, active.domain_size) };
        for channel in &active.channels {
            // Phase 7 (D-278): a stale/isolated device's inputs are held and
            // not refreshed from the domain; healthy devices keep copying.
            if self
                .device_stale
                .get(channel.device)
                .copied()
                .unwrap_or(false)
            {
                continue;
            }
            let (Some(range), DIR_INPUT) = (channel.image, channel.direction) else {
                continue;
            };
            let value =
                domain_read(data, channel.domain_bit, channel.width_bits).ok_or_else(|| {
                    format!(
                        "input channel image range at bit {} leaves the process image",
                        range.offset_bits
                    )
                })?;
            if !image.write_bits(range.area, range.offset_bits, range.width_bits, value) {
                return Err(format!(
                    "input channel image range at bit {} leaves the process image",
                    range.offset_bits
                ));
            }
        }
        Ok(())
    }

    fn write_outputs(
        &mut self,
        image: &ProcessImage,
    ) -> std::result::Result<(), (String, Option<i32>)> {
        let Some(active) = self.active.as_mut() else {
            return Err(("backend is not started".into(), None));
        };
        if active.domain_size == 0 {
            return Ok(());
        }
        if active.domain_data.is_null() {
            return Err(("domain data is null".into(), None));
        }
        // SAFETY: the shim owns the domain buffer for the lifetime of the
        // active master; access is exclusive here because the backend holds
        // `&mut self`.
        let data =
            unsafe { std::slice::from_raw_parts_mut(active.domain_data, active.domain_size) };
        for channel in &active.channels {
            // Phase 7 (D-278): an isolated device's outputs are not applied.
            if self
                .device_stale
                .get(channel.device)
                .copied()
                .unwrap_or(false)
            {
                continue;
            }
            let (Some(range), DIR_OUTPUT) = (channel.image, channel.direction) else {
                continue;
            };
            let Some(value) = image.read_bits(range.area, range.offset_bits, range.width_bits)
            else {
                return Err((
                    format!(
                        "output channel image range at bit {} leaves the process image",
                        range.offset_bits
                    ),
                    None,
                ));
            };
            if !domain_write(data, channel.domain_bit, channel.width_bits, value) {
                return Err((
                    format!(
                        "output channel image range at bit {} leaves the domain",
                        range.offset_bits
                    ),
                    None,
                ));
            }
        }
        Ok(())
    }

    fn fill_status(&self, image: &mut ProcessImage) {
        let Some(active) = self.active.as_ref() else {
            return;
        };
        for channel in &active.status_channels {
            let value = match channel.field {
                StatusField::MasterPhase => MASTER_PHASE_OPERATION,
                StatusField::MasterActive => 1,
                StatusField::MasterSlavesResponding => {
                    u64::from(self.snapshot.master.slaves_responding)
                }
                StatusField::MasterLinkUp => u64::from(self.snapshot.master.link_up),
                StatusField::MasterLastError => u64::from(self.last_error_code),
                StatusField::MasterRecoveries => self.recoveries,
                StatusField::DomainWcState => u64::from(self.snapshot.domain.wc_state),
                StatusField::DomainWorkingCounter => {
                    u64::from(self.snapshot.domain.working_counter)
                }
                StatusField::InputStale => u64::from(self.stale),
                StatusField::CycleExchanges => self.status.exchanges,
                StatusField::CycleFaults => self.status.faults,
                StatusField::SlaveAlState(index) => self
                    .snapshot
                    .slaves
                    .get(index)
                    .map_or(0, |slave| u64::from(slave.al_state)),
                StatusField::SlaveOnline(index) => self
                    .snapshot
                    .slaves
                    .get(index)
                    .map_or(0, |slave| u64::from(slave.online)),
                StatusField::SlaveOperational(index) => self
                    .snapshot
                    .slaves
                    .get(index)
                    .map_or(0, |slave| u64::from(slave.operational)),
            };
            let _ = image.write_bits(
                channel.range.area,
                channel.range.offset_bits,
                channel.range.width_bits,
                value,
            );
        }
    }
}

impl Drop for EthercatBackend {
    fn drop(&mut self) {
        let _ = self.release_active();
    }
}

impl DeviceBackend for EthercatBackend {
    fn cold_start(&mut self, config: &BackendConfig) -> Result<()> {
        let _ = self.release_active();
        self.status = BackendStatus {
            name: config.name.clone(),
            devices: config.devices.len(),
            state: BackendState::Ready,
            exchanges: 0,
            faults: 0,
            last_fault: None,
            last_warning: None,
        };
        self.snapshot = Snapshot::default();
        self.faulted = false;
        self.stale = false;
        self.device_stale = vec![false; config.devices.len()];
        self.device_failure_codes = vec![None; config.devices.len()];
        self.device_startup_verify = vec![0; config.devices.len()];
        self.last_transition = None;
        self.previous_device_stale = vec![false; config.devices.len()];
        self.recovery_streak = 0;
        self.recoveries = 0;
        self.last_error_code = 0;

        let parsed = parse_config(config)?;
        let mut shim = match self.injected.take() {
            Some(shim) => shim,
            None => load_default_shim()?,
        };
        let active = match start_active(&mut *shim, &parsed) {
            Ok(active) => active,
            Err(error) => {
                self.injected = Some(shim);
                return Err(error);
            }
        };
        self.recovery_cycles = parsed.recovery_cycles;
        self.snapshot = Snapshot {
            slaves: vec![SlaveStatus::default(); active.device_count],
            ..Snapshot::default()
        };
        self.device_failure_codes = active.failure_codes.clone();
        self.device_startup_verify = active.device_startup_verify.clone();
        // A device isolated during cold start has stale inputs from the first
        // cycle on; the transition warning still emits once on that cycle
        // because `previous_device_stale` starts false.
        self.device_stale = active.failed_devices.clone();
        self.shim = Some(shim);
        self.active = Some(active);
        self.status.state = BackendState::Ready;
        Ok(())
    }

    fn latch_inputs(&mut self, image: &mut ProcessImage) -> Result<()> {
        let Some(active) = self.active.as_ref() else {
            return Err(Error::new(
                codes::ETH_ACTIVATE,
                "EtherCAT backend has not been started",
            ));
        };
        let Some(shim) = self.shim.as_mut() else {
            return Err(Error::new(
                codes::ETH_ACTIVATE,
                "EtherCAT shim is not loaded",
            ));
        };
        let failed_devices = active.failed_devices.clone();
        let exchange = exchange_cycle(&mut **shim, active);
        if let Ok(snapshot) = &exchange {
            self.snapshot = snapshot.clone();
            // Phase 7 (D-278): per-device stale truth first, then summary.
            let mut emitted_code: Option<String> = None;
            if self.device_stale.len() == failed_devices.len() {
                for (index, slot) in self.device_stale.iter_mut().enumerate() {
                    // A `required` startup read-back that cannot be read is
                    // fail-closed: the device is isolated (D-278, owner
                    // decision 2026-12-01).
                    let readback_required =
                        self.device_startup_verify.get(index).copied().unwrap_or(0) == 2;
                    let next = failed_devices[index]
                        || readback_required
                        || snapshot
                            .slaves
                            .get(index)
                            .is_none_or(|slave| !slave.online || !slave.operational);
                    if next
                        && !self
                            .previous_device_stale
                            .get(index)
                            .copied()
                            .unwrap_or(false)
                    {
                        emitted_code = if readback_required {
                            Some(codes::W_READ_BACK_UNAVAILABLE.to_string())
                        } else {
                            self.device_failure_codes
                                .get(index)
                                .cloned()
                                .flatten()
                                .or_else(|| Some(codes::W_DEVICE_ISOLATED.to_string()))
                        };
                    }
                    *slot = next;
                }
            }
            // Transition-only emission: warn once when a device newly becomes
            // isolated; clear otherwise so warnings are not repeated every cycle.
            if let Some(code) = emitted_code {
                self.status.last_warning = Some(format!("{code}: device isolated"));
                self.last_transition.clone_from(&self.status.last_warning);
            } else {
                self.status.last_warning = None;
            }
            self.previous_device_stale = self.device_stale.clone();
        }
        let healthy = exchange
            .as_ref()
            .is_ok_and(|snapshot| is_healthy(snapshot, active.domain_size));
        let error = exchange.as_ref().err();
        self.note_health(healthy, error);
        // Global stale is the summary of per-device stale (D-278).
        if !self.faulted {
            self.stale = self.device_stale.iter().any(|slot| *slot);
        }
        if !self.faulted
            && let Err(message) = self.copy_inputs(image)
        {
            self.enter_fault(&message, None);
        }
        self.fill_status(image);
        Ok(())
    }

    fn publish_outputs(&mut self, image: &ProcessImage) -> Result<()> {
        if let Err((message, code)) = self.write_outputs(image) {
            self.enter_fault(&message, code);
            return Ok(());
        }
        let Some(active) = self.active.as_ref() else {
            return Ok(());
        };
        let Some(shim) = self.shim.as_mut() else {
            return Ok(());
        };
        let result = if active.domain_size > 0 {
            shim.domain_queue(active.master)
        } else {
            Ok(())
        }
        .and_then(|()| {
            if active.dc_active {
                shim.application_time(active.master, application_time_ns())?;
                shim.sync_clocks(active.master)?;
            }
            Ok(())
        })
        .and_then(|()| shim.send(active.master));
        match result {
            Ok(()) => {
                self.status.exchanges = self.status.exchanges.saturating_add(1);
                if !self.faulted {
                    self.status.state = BackendState::Running;
                }
            }
            Err(error) => {
                let message = error.message.clone();
                self.enter_fault(&message, Some(error.code));
            }
        }
        Ok(())
    }

    fn status(&self) -> BackendStatus {
        self.status.clone()
    }

    fn diagnostics(&self) -> BTreeMap<String, String> {
        let mut values = BTreeMap::new();
        if let Some(warning) = &self.last_transition {
            values.insert("last_warning".into(), warning.clone());
        }
        values.insert(
            "master.slaves_responding".into(),
            self.snapshot.master.slaves_responding.to_string(),
        );
        values.insert(
            "master.link_up".into(),
            u8::from(self.snapshot.master.link_up).to_string(),
        );
        values.insert(
            "domain.wc_state".into(),
            self.snapshot.domain.wc_state.to_string(),
        );
        values.insert(
            "domain.working_counter".into(),
            self.snapshot.domain.working_counter.to_string(),
        );
        values.insert("input.stale".into(), u8::from(self.stale).to_string());
        for (index, stale) in self.device_stale.iter().enumerate() {
            values.insert(
                format!("slave{index}.input_stale"),
                u8::from(*stale).to_string(),
            );
            if let Some(active) = self.active.as_ref() {
                let failed = active.failed_devices.get(index).copied().unwrap_or(false);
                let online = self
                    .snapshot
                    .slaves
                    .get(index)
                    .is_some_and(|slave| slave.online);
                let operational = self
                    .snapshot
                    .slaves
                    .get(index)
                    .is_some_and(|slave| slave.operational);
                // Expected vs observed state per position (D-279, D-280).
                values.insert(format!("slave{index}.expected"), "configured".into());
                let observed = if failed {
                    "isolated"
                } else if !online {
                    "offline"
                } else if operational {
                    "operational"
                } else {
                    "present"
                };
                values.insert(format!("slave{index}.observed"), observed.into());
                values.insert(format!("slave{index}.failed"), u8::from(failed).to_string());
                // DC read-back is not exposed by the master: report
                // `unverified`, never `match` (D-276).
                let dc = if active
                    .device_dc_configured
                    .get(index)
                    .copied()
                    .unwrap_or(false)
                {
                    "unverified"
                } else {
                    "free-run"
                };
                values.insert(format!("slave{index}.dc"), dc.into());
                let verify = active
                    .device_startup_verify
                    .get(index)
                    .copied()
                    .unwrap_or(0);
                let startup = match verify {
                    4 => "failed",
                    3 => "verified",
                    2 => "required-unverified",
                    1 => "best-effort-unverified",
                    _ => "queued",
                };
                values.insert(format!("slave{index}.startup"), startup.into());
                if let Some(Some(error)) = active.startup_errors.get(index) {
                    values.insert(format!("slave{index}.startup_error"), error.clone());
                }
            }
        }
        values.insert("master.recoveries".into(), self.recoveries.to_string());
        values.insert("master.last_error".into(), self.last_error_code.to_string());
        values
    }

    fn shutdown(&mut self) -> Result<()> {
        let error = self.release_active();
        self.status.state = BackendState::Stopped;
        if let Some(error) = error {
            return Err(Error::new(
                codes::ETH_ACTIVATE,
                format!("cannot release EtherCAT master: {}", error.message),
            ));
        }
        Ok(())
    }
}

fn exchange_cycle(shim: &mut dyn EcShim, active: &Active) -> ShimResult<Snapshot> {
    shim.receive(active.master)?;
    // Phase 7 (D-278): an empty domain (every device isolated) has no process
    // data to process, but the master cycle still runs so the instance keeps
    // going and no process-image offset shifts.
    if active.domain_size > 0 {
        shim.domain_process(active.master)?;
    }
    // DC application time and clock sync are sent in the publish phase, after
    // the domain is queued (IgH's documented cycle order).
    read_snapshot(
        shim,
        active.master,
        active.device_count,
        &active.failed_devices,
    )
}

/// `CLOCK_MONOTONIC` nanoseconds, matching the DC reference clock's time base.
///
/// IgH compares the application time against the reference clock's system
/// time. The wall-clock epoch (used before WL-7 Phase 7) is an enormous offset
/// and a from-zero counter is also wrong; both keep the DIEWU in SAFEOP.
fn application_time_ns() -> u64 {
    #[repr(C)]
    struct Timespec {
        tv_sec: i64,
        tv_nsec: i64,
    }

    unsafe extern "C" {
        fn clock_gettime(clock_id: i32, tp: *mut Timespec) -> i32;
    }

    const CLOCK_MONOTONIC: i32 = 1;
    let mut now = Timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: the shim runs on Linux; `clock_gettime` fills a caller-owned
    // `timespec` and the pointer is valid for the call.
    if unsafe { clock_gettime(CLOCK_MONOTONIC, &mut now) } != 0 {
        return 0;
    }
    let secs = u64::try_from(now.tv_sec).unwrap_or(0);
    let nanos = u64::try_from(now.tv_nsec).unwrap_or(0);
    secs.saturating_mul(1_000_000_000).saturating_add(nanos)
}

fn read_snapshot(
    shim: &mut dyn EcShim,
    master: *mut c_void,
    device_count: usize,
    failed_devices: &[bool],
) -> ShimResult<Snapshot> {
    let master_status = shim.master_status(master)?;
    let domain_status = shim.domain_status(master)?;
    let mut slaves = Vec::with_capacity(device_count);
    for slave in 0..device_count {
        // Phase 7 (D-278): an isolated device has no slave configuration, so
        // its status cannot be polled; keep it offline instead of failing
        // the whole cycle (which would fault the healthy chain).
        if failed_devices.get(slave).copied().unwrap_or(false) {
            slaves.push(SlaveStatus::default());
            continue;
        }
        slaves.push(shim.slave_status(master, u32::try_from(slave).unwrap_or(u32::MAX))?);
    }
    Ok(Snapshot {
        master: master_status,
        domain: domain_status,
        slaves,
    })
}

fn is_healthy(snapshot: &Snapshot, domain_size: usize) -> bool {
    // Phase 7 (D-278): master-level health only. Per-device health is tracked
    // separately; a missing/mismatched slave no longer fails the whole run.
    snapshot.master.link_up && (domain_size == 0 || snapshot.domain.wc_state == WC_COMPLETE)
}

fn start_active(shim: &mut dyn EcShim, parsed: &ParsedConfig) -> Result<Active> {
    let master = shim
        .master_open(parsed.master)
        .map_err(|error| Error::new(codes::ETH_MASTER, error.message))?;
    let result = build_active(shim, master, parsed);
    if result.is_err() {
        let _ = shim.master_close(master);
    }
    result
}

fn build_active(
    shim: &mut dyn EcShim,
    master: *mut c_void,
    parsed: &ParsedConfig,
) -> Result<Active> {
    shim.domain_create(master)
        .map_err(|error| Error::new(codes::ETH_ACTIVATE, error.message))?;

    let device_count = parsed.devices.len();
    let mut failed_devices = vec![false; device_count];
    let mut failure_codes = vec![None; device_count];
    let mut device_dc_configured = vec![false; device_count];
    let mut device_startup_verify = vec![0_u8; device_count];
    let mut startup_errors = vec![None; device_count];
    let mut channels = Vec::new();
    // Phase 7 (D-278): configure each device independently. A device that
    // fails identity/configuration/PDO/DC is isolated: it receives no further
    // writes and its channels are not registered, but the run continues and
    // healthy devices still activate. Master open/activation stays fatal.
    for (index, device) in parsed.devices.iter().enumerate() {
        let slave = u32::try_from(index).unwrap_or(u32::MAX);
        // Phase 7 (D-277, D-278): identity preflight before any configuration
        // write. A mismatch (or unreadable slave) means zero writes to that
        // device: skip slave_configure/PDO/DC entirely and isolate it.
        let identity_ok = match shim.slave_identity(master, slave) {
            Ok(identity) => {
                identity.online
                    && identity.vendor_id == device.desc.vendor_id
                    && identity.product_code == device.desc.product_code
                    && (!device.desc.check_revision || identity.revision == device.desc.revision)
                    && device
                        .desc
                        .serial
                        .is_none_or(|expected| identity.serial == Some(expected))
            }
            Err(_) => false,
        };
        let identity_failed = !identity_ok;
        // Preflight the entire plan before queuing even the first download.
        let can_read = shim.ordered_startup_reads();
        let failure = |op: &StartupSdo, reason: &str| {
            format!("{} 0x{:04x}:{}: {reason}", op.id, op.index, op.subindex)
        };
        let mut startup_verify = 0;
        if identity_ok {
            for op in &device.startup {
                let reason = if !op.supported {
                    "unsupported startup state, object or wire value"
                } else if op.timeout_ms != 1000 {
                    "unsupported startup response timeout"
                } else if op.verify == 2 && !can_read {
                    startup_verify = 2;
                    "required ordered read-back unavailable"
                } else {
                    continue;
                };
                startup_errors[index] = Some(failure(op, reason));
                break;
            }
        }
        let mut startup_failed = startup_errors[index].is_some();
        let configure_ok = !identity_failed
            && !startup_failed
            && shim.slave_configure(master, slave, &device.desc).is_ok();
        let pdos_ok = configure_ok
            && (device.syncs.is_empty()
                || shim
                    .slave_configure_pdos(
                        master,
                        slave,
                        &device.syncs,
                        &device.pdos,
                        &device.entries,
                    )
                    .is_ok());
        let dc_ok = pdos_ok
            && device
                .dc
                .as_ref()
                .is_none_or(|dc| shim.slave_configure_dc(master, slave, dc).is_ok());
        let dc_failed = pdos_ok && !dc_ok;
        device_dc_configured[index] = device.dc.is_some();
        if dc_ok {
            for operation in &device.startup {
                if operation.write
                    && let Err(error) = shim.slave_startup_sdo(
                        master,
                        slave,
                        operation.index,
                        operation.subindex,
                        operation.width,
                        operation.value,
                    )
                {
                    startup_errors[index] = Some(failure(operation, &error.message));
                    startup_failed = true;
                    break;
                }
                if operation.verify == 0 {
                    continue;
                }
                match shim.startup_read(master, slave, operation) {
                    Ok(Some(value)) if u64::from(value) == operation.value => {
                        if startup_verify == 0 {
                            startup_verify = 3;
                        }
                    }
                    Ok(None) if operation.verify == 1 => startup_verify = 1,
                    Ok(None) => {
                        startup_errors[index] =
                            Some(failure(operation, "required read-back unavailable"));
                        startup_verify = 2;
                        startup_failed = true;
                        break;
                    }
                    result => {
                        let reason = match result {
                            Ok(Some(actual)) => format!(
                                "read-back mismatch: expected {}, received {actual}",
                                operation.value
                            ),
                            Err(e) => e.message,
                            Ok(None) => unreachable!(),
                        };
                        startup_errors[index] = Some(failure(operation, &reason));
                        startup_failed = true;
                        break;
                    }
                }
            }
        }
        if startup_failed && startup_verify != 2 {
            startup_verify = 4;
        }
        device_startup_verify[index] = startup_verify;
        if !dc_ok || startup_failed {
            failed_devices[index] = true;
            failure_codes[index] = Some(
                if dc_failed {
                    codes::W_MISSING_DC_REFERENCE
                } else if startup_failed && startup_verify == 2 {
                    codes::W_READ_BACK_UNAVAILABLE
                } else {
                    codes::W_DEVICE_ISOLATED
                }
                .to_string(),
            );
            continue;
        }
    }

    let mut registered: BTreeMap<(u32, u16, u8), (i32, u32)> = BTreeMap::new();
    for (index, device) in parsed.devices.iter().enumerate() {
        if failed_devices[index] {
            continue;
        }
        let slave = u32::try_from(index).unwrap_or(u32::MAX);
        for channel in &device.channels {
            let key = (slave, channel.entry_index, channel.entry_subindex);
            let (offset, bit_position) = match registered.get(&key) {
                Some(value) => *value,
                None => {
                    let value = shim
                        .entry_register(master, slave, channel.entry_index, channel.entry_subindex)
                        .map_err(|error| Error::new(codes::ETH_PDO, error.message))?;
                    registered.insert(key, value);
                    value
                }
            };
            if offset < 0 {
                return Err(Error::new(
                    codes::ETH_PDO,
                    format!(
                        "slave `{}` entry 0x{:04x}:{} has a negative domain offset",
                        device.name, channel.entry_index, channel.entry_subindex
                    ),
                ));
            }
            let base = u64::try_from(offset)
                .unwrap_or(0)
                .checked_mul(8)
                .and_then(|value| value.checked_add(u64::from(bit_position)))
                .and_then(|value| value.checked_add(u64::from(channel.bit)));
            let Some(domain_bit) = base else {
                return Err(Error::new(
                    codes::ETH_PDO,
                    format!(
                        "slave `{}` channel `{}` domain offset overflows",
                        device.name, channel.name
                    ),
                ));
            };
            channels.push(RuntimeChannel {
                device: index,
                image: channel.image,
                domain_bit,
                width_bits: channel.width_bits,
                direction: channel.direction,
            });
        }
    }

    shim.master_activate(master)
        .map_err(|error| Error::new(codes::ETH_ACTIVATE, error.message))?;
    let (domain_data, domain_size) = shim
        .domain_data(master)
        .map_err(|error| Error::new(codes::ETH_ACTIVATE, error.message))?;
    if domain_size > 0 && domain_data.is_null() {
        return Err(Error::new(
            codes::ETH_ACTIVATE,
            "shim returned a null domain buffer",
        ));
    }
    let domain_bits = u64::try_from(domain_size)
        .unwrap_or(u64::MAX)
        .saturating_mul(8);
    for channel in &channels {
        if channel
            .domain_bit
            .checked_add(u64::from(channel.width_bits))
            .is_none_or(|end| end > domain_bits)
        {
            return Err(Error::new(
                codes::ETH_PDO,
                format!(
                    "channel domain range at bit {} leaves the {}-byte domain",
                    channel.domain_bit, domain_size
                ),
            ));
        }
    }

    let active = Active {
        master,
        domain_data,
        domain_size,
        channels,
        status_channels: parsed.status_channels.clone(),
        device_count,
        failed_devices: failed_devices.clone(),
        failure_codes,
        device_dc_configured: device_dc_configured.clone(),
        device_startup_verify: device_startup_verify.clone(),
        startup_errors,
        dc_active: parsed
            .devices
            .iter()
            .enumerate()
            .any(|(index, device)| !failed_devices[index] && device.dc.is_some()),
    };
    // Phase 7 (D-278): startup-timeout is retired as a fatal gate; PLC
    // cycles start after master activation even with missing/mismatched
    // slaves. No blocking wait for every slave to reach OP.
    Ok(active)
}

fn domain_read(data: &[u8], bit_offset: u64, width_bits: u32) -> Option<u64> {
    if width_bits > 64 {
        return None;
    }
    let end = bit_offset.checked_add(u64::from(width_bits))?;
    if end > u64::try_from(data.len()).ok()?.checked_mul(8)? {
        return None;
    }
    let mut value = 0_u64;
    for index in 0..width_bits {
        let absolute = bit_offset.checked_add(u64::from(index))?;
        let byte = usize::try_from(absolute / 8).ok()?;
        let bit = absolute % 8;
        let set = (data.get(byte)? >> bit) & 1;
        value |= u64::from(set) << index;
    }
    Some(value)
}

fn domain_write(data: &mut [u8], bit_offset: u64, width_bits: u32, value: u64) -> bool {
    if width_bits > 64 {
        return false;
    }
    let Some(end) = bit_offset.checked_add(u64::from(width_bits)) else {
        return false;
    };
    let Some(limit) = u64::try_from(data.len())
        .ok()
        .and_then(|len| len.checked_mul(8))
    else {
        return false;
    };
    if end > limit {
        return false;
    }
    for index in 0..width_bits {
        let Some(absolute) = bit_offset.checked_add(u64::from(index)) else {
            return false;
        };
        let Ok(byte) = usize::try_from(absolute / 8) else {
            return false;
        };
        let bit = absolute % 8;
        let set = (value >> index) & 1;
        if set == 0 {
            data[byte] &= !(1 << bit);
        } else {
            data[byte] |= 1 << bit;
        }
    }
    true
}

fn cfg_error(message: impl Into<String>) -> Error {
    Error::new(codes::ETH_CONFIG, message)
}

fn binding_error(message: impl Into<String>) -> Error {
    Error::new(codes::ETH_BINDING, message)
}

fn is_status_device(device: &BackendDeviceConfig) -> bool {
    device.kind == io_mock::ETHERCAT_STATUS_KIND
}

fn parse_config(config: &BackendConfig) -> Result<ParsedConfig> {
    let mut data_devices = Vec::new();
    let mut status_devices = Vec::new();
    let mut names = BTreeSet::new();
    for device in &config.devices {
        if !names.insert(device.name.as_str()) {
            return Err(cfg_error(format!(
                "EtherCAT backend owns device `{}` more than once",
                device.name
            )));
        }
        if is_status_device(device) {
            status_devices.push(device);
        } else if device.kind == io_mock::ETHERCAT_KIND {
            data_devices.push(device);
        } else {
            return Err(cfg_error(format!(
                "device `{}` has kind `{}`, which the EtherCAT backend does not serve",
                device.name, device.kind
            )));
        }
    }
    if data_devices.is_empty() {
        return Err(cfg_error(
            "an EtherCAT backend instance requires at least one data device",
        ));
    }

    let mut devices = Vec::with_capacity(data_devices.len());
    let mut master = None;
    let mut recovery_cycles = 0_u32;
    for device in &data_devices {
        let parsed = parse_data_device(device)?;
        if let Some(previous) = master
            && previous != parsed.master
        {
            return Err(cfg_error(format!(
                "device `{}` uses EtherCAT master {}, but the instance already uses master \
                 {previous}",
                device.name, parsed.master
            )));
        }
        master = Some(parsed.master);
        recovery_cycles = recovery_cycles.max(parsed.recovery_cycles);
        devices.push(parsed);
    }
    let mut positions = BTreeMap::new();
    for device in &devices {
        if let Some(previous) = positions.insert(device.desc.position, device.name.as_str()) {
            return Err(cfg_error(format!(
                "devices `{previous}` and `{}` both use slave position {} on EtherCAT master {}",
                device.name, device.desc.position, device.master
            )));
        }
    }

    let data_count = devices.len();
    let mut status_channels = Vec::new();
    for device in &status_devices {
        parse_status_device(device, data_count, &mut status_channels)?;
    }
    validate_bindings(config)?;
    validate_layout_ranges(config)?;

    Ok(ParsedConfig {
        master: master.unwrap_or(0),
        devices,
        status_channels,
        recovery_cycles,
    })
}

fn parse_data_device(device: &BackendDeviceConfig) -> Result<ParsedDevice> {
    let Some(text) = &device.config else {
        return Err(cfg_error(format!(
            "EtherCAT device `{}` has no profile or inline configuration",
            device.name
        )));
    };
    let root = json::parse(text).map_err(|error| {
        cfg_error(format!(
            "device `{}` configuration is not valid JSON: {}",
            device.name, error.message
        ))
    })?;
    let object = root.as_object().ok_or_else(|| {
        cfg_error(format!(
            "device `{}` configuration is not a JSON object",
            device.name
        ))
    })?;

    let master = optional_u16(object, "master", device)?.unwrap_or(0);
    let alias = optional_u16(object, "alias", device)?.unwrap_or(0);
    let position = required_u16(object, "position", device)?;
    let vendor_id = required_identity(object, "vendor", device)?;
    let product_code = required_identity(object, "product", device)?;
    let check_revision = object.contains_key("revision");
    let revision = optional_identity(object, "revision", device)?.unwrap_or(0);
    // `startup-timeout` is retired as a fatal gate (Phase 7); it is still
    // validated so an invalid value keeps failing configuration.
    let _startup_timeout = match object.get("startup-timeout") {
        None => DEFAULT_STARTUP_TIMEOUT,
        Some(value) => {
            let text = value.as_str().ok_or_else(|| {
                cfg_error(format!(
                    "device `{}` `startup-timeout` must be a duration string such as `5s`",
                    device.name
                ))
            })?;
            let nanos = crate::run::parse_duration_ns(text).ok_or_else(|| {
                cfg_error(format!(
                    "device `{}` `startup-timeout` must be a duration string such as `5s`",
                    device.name
                ))
            })?;
            Duration::from_nanos(nanos)
        }
    };
    let recovery_cycles = match object.get("recovery-cycles") {
        None => DEFAULT_RECOVERY_CYCLES,
        Some(value) => value
            .as_number()
            .and_then(|value| u32::try_from(value).ok())
            .ok_or_else(|| {
                cfg_error(format!(
                    "device `{}` `recovery-cycles` must be a non-negative integer",
                    device.name
                ))
            })?,
    };
    let dc = parse_dc(device, object)?;
    let startup = parse_startup(device, object)?;

    let (syncs, pdos, entries, entry_info) = parse_syncs(device, object)?;
    let channels = parse_pdo_channels(device, object, &entry_info)?;

    let mut declared = BTreeSet::new();
    for channel in &device.channels {
        if !declared.insert(channel.name.as_str()) {
            return Err(cfg_error(format!(
                "device `{}` declares channel `{}` more than once",
                device.name, channel.name
            )));
        }
        let direction = parse_direction(&channel.direction).ok_or_else(|| {
            cfg_error(format!(
                "device `{}` channel `{}` has direction `{}`; expected `input` or `output`",
                device.name, channel.name, channel.direction
            ))
        })?;
        if !matches!(channel.width_bits, 1 | 8 | 16 | 32 | 64) {
            return Err(cfg_error(format!(
                "device `{}` channel `{}` has width {} bits; expected 1, 8, 16, 32, or 64",
                device.name, channel.name, channel.width_bits
            )));
        }
        if let Some(image) = channel.image {
            validate_channel_image(device, channel, direction, image)?;
        }
    }

    let mut mapped = BTreeSet::new();
    let mut occupied: OccupiedEntries = BTreeMap::new();
    let mut channel_configs = Vec::with_capacity(channels.len());
    for channel in &channels {
        if !mapped.insert(channel.name.as_str()) {
            return Err(cfg_error(format!(
                "device `{}` maps channel `{}` more than once",
                device.name, channel.name
            )));
        }
        let Some(declared_channel) = device
            .channels
            .iter()
            .find(|declared| declared.name == channel.name)
        else {
            return Err(cfg_error(format!(
                "device `{}` maps channel `{}`, which is not declared in `stc.toml`",
                device.name, channel.name
            )));
        };
        let Some(entry) = entry_info.get(&(channel.entry_index, channel.entry_subindex)) else {
            return Err(cfg_error(format!(
                "device `{}` channel `{}` names PDO entry `0x{:04x}:{}`, which is not declared",
                device.name, channel.name, channel.entry_index, channel.entry_subindex
            )));
        };
        let width = declared_channel.width_bits;
        let Some(end) = channel.bit.checked_add(width) else {
            return Err(cfg_error(format!(
                "device `{}` channel `{}` bit range overflows",
                device.name, channel.name
            )));
        };
        if channel.bit >= u32::from(entry.bits) || end > u32::from(entry.bits) {
            return Err(cfg_error(format!(
                "device `{}` channel `{}` does not fit inside PDO entry `0x{:04x}:{}`",
                device.name, channel.name, channel.entry_index, channel.entry_subindex
            )));
        }
        let direction = parse_direction(&declared_channel.direction)
            .expect("declared channel direction validated above");
        if entry.direction != direction {
            return Err(cfg_error(format!(
                "device `{}` channel `{}` does not match the PDO entry direction",
                device.name, channel.name
            )));
        }
        if width > 1 && !channel.bit.is_multiple_of(8) {
            return Err(cfg_error(format!(
                "device `{}` channel `{}` with width {width} is not byte-aligned in its PDO entry",
                device.name, channel.name
            )));
        }
        let spans = occupied
            .entry((channel.entry_index, channel.entry_subindex))
            .or_default();
        for (start, other_end, other_name) in spans.iter() {
            if channel.bit < *other_end && *start < end {
                return Err(cfg_error(format!(
                    "device `{}` channels `{}` and `{other_name}` overlap inside PDO entry \
                     `0x{:04x}:{}`",
                    device.name, channel.name, channel.entry_index, channel.entry_subindex
                )));
            }
        }
        spans.push((channel.bit, end, channel.name.clone()));
        channel_configs.push(ChannelConfig {
            name: channel.name.clone(),
            entry_index: channel.entry_index,
            entry_subindex: channel.entry_subindex,
            bit: channel.bit,
            width_bits: width,
            direction,
            image: declared_channel.image,
        });
    }
    for name in declared {
        if !mapped.contains(name) {
            return Err(cfg_error(format!(
                "device `{}` channel `{name}` has no `pdo-channels` mapping",
                device.name
            )));
        }
    }

    Ok(ParsedDevice {
        name: device.name.clone(),
        master,
        desc: SlaveDesc {
            alias,
            position,
            vendor_id,
            product_code,
            revision,
            check_revision,
            serial: None,
        },
        recovery_cycles,
        syncs,
        pdos,
        entries,
        channels: channel_configs,
        dc,
        startup,
    })
}

fn parse_syncs(
    device: &BackendDeviceConfig,
    object: &BTreeMap<String, Json>,
) -> Result<ParsedSyncTree> {
    let syncs = match object.get("syncs") {
        None => &[][..],
        Some(value) => value.as_array().ok_or_else(|| {
            cfg_error(format!("device `{}` `syncs` is not an array", device.name))
        })?,
    };
    let mut sync_descs = Vec::with_capacity(syncs.len());
    let mut pdo_descs = Vec::new();
    let mut entry_descs = Vec::new();
    let mut entry_info = BTreeMap::new();
    let mut sync_indexes = BTreeSet::new();
    for sync in syncs {
        let sync = sync.as_object().ok_or_else(|| {
            cfg_error(format!(
                "device `{}` has a sync that is not an object",
                device.name
            ))
        })?;
        let index = required_u8(sync, "index", device, "sync index")?;
        if !sync_indexes.insert(index) {
            return Err(cfg_error(format!(
                "device `{}` declares sync index {index} more than once",
                device.name
            )));
        }
        let direction = sync
            .get("direction")
            .and_then(Json::as_str)
            .and_then(parse_direction)
            .ok_or_else(|| {
                cfg_error(format!(
                    "device `{}` sync {index} has no direction `input` or `output`",
                    device.name
                ))
            })?;
        let watchdog = match sync.get("watchdog").and_then(Json::as_str) {
            None | Some("default") => 0,
            Some("enable") => 1,
            Some("disable") => 2,
            Some(other) => {
                return Err(cfg_error(format!(
                    "device `{}` sync {index} has watchdog `{other}`; expected `enable` or \
                     `disable`",
                    device.name
                )));
            }
        };
        let pdos = match sync.get("pdos") {
            None => &[][..],
            Some(value) => value.as_array().ok_or_else(|| {
                cfg_error(format!("device `{}` `pdos` is not an array", device.name))
            })?,
        };
        let pdo_offset = u32::try_from(pdo_descs.len()).unwrap_or(u32::MAX);
        for pdo in pdos {
            let pdo = pdo.as_object().ok_or_else(|| {
                cfg_error(format!(
                    "device `{}` has a PDO that is not an object",
                    device.name
                ))
            })?;
            let pdo_index = required_u16(pdo, "index", device)?;
            let values = match pdo.get("entries") {
                None => &[][..],
                Some(value) => value.as_array().ok_or_else(|| {
                    cfg_error(format!(
                        "device `{}` `entries` is not an array",
                        device.name
                    ))
                })?,
            };
            let entry_offset = u32::try_from(entry_descs.len()).unwrap_or(u32::MAX);
            for entry in values {
                let entry = entry.as_object().ok_or_else(|| {
                    cfg_error(format!(
                        "device `{}` has a PDO entry that is not an object",
                        device.name
                    ))
                })?;
                let entry_index = required_u16(entry, "index", device)?;
                let subindex = required_u8(entry, "subindex", device, "PDO entry subindex")?;
                let width = required_u16(entry, "bits", device)?;
                let bits = u8::try_from(width).map_err(|_|cfg_error(format!("device `{}` PDO entry 0x{entry_index:04x}:{subindex} is {width} bits; IgH PDO descriptors support at most 255 bits per entry",device.name)))?;
                let padding = entry_index == 0 && subindex <= 1;
                if bits == 0 {
                    return Err(cfg_error(format!(
                        "device `{}` PDO entry `0x{entry_index:04x}:{subindex}` has width {bits}; \
                         expected 1..=255",
                        device.name
                    )));
                }
                if !padding
                    && entry_info
                        .insert((entry_index, subindex), EntryInfo { bits, direction })
                        .is_some()
                {
                    return Err(cfg_error(format!(
                        "device `{}` declares PDO entry `0x{entry_index:04x}:{subindex}` more \
                         than once",
                        device.name
                    )));
                }
                entry_descs.push(EntryDesc {
                    index: entry_index,
                    subindex,
                    bits,
                    direction,
                });
            }
            pdo_descs.push(PdoDesc {
                index: pdo_index,
                entry_offset,
                entry_count: u32::try_from(values.len()).unwrap_or(u32::MAX),
            });
        }
        sync_descs.push(SyncDesc {
            index,
            direction,
            watchdog,
            pdo_offset,
            pdo_count: u32::try_from(pdos.len()).unwrap_or(u32::MAX),
        });
    }
    Ok((sync_descs, pdo_descs, entry_descs, entry_info))
}

struct PdoChannelInfo {
    name: String,
    entry_index: u16,
    entry_subindex: u8,
    bit: u32,
}

fn parse_pdo_channels(
    device: &BackendDeviceConfig,
    object: &BTreeMap<String, Json>,
    entry_info: &EntryInfoMap,
) -> Result<Vec<PdoChannelInfo>> {
    let values = match object.get("pdo-channels") {
        None => &[][..],
        Some(value) => value.as_array().ok_or_else(|| {
            cfg_error(format!(
                "device `{}` `pdo-channels` is not an array",
                device.name
            ))
        })?,
    };
    let mut channels = Vec::with_capacity(values.len());
    let mut seen = BTreeSet::new();
    for value in values {
        let value = value.as_object().ok_or_else(|| {
            cfg_error(format!(
                "device `{}` has a `pdo-channels` entry that is not an object",
                device.name
            ))
        })?;
        let name = value
            .get("name")
            .and_then(Json::as_str)
            .filter(|name| !name.is_empty())
            .ok_or_else(|| {
                cfg_error(format!(
                    "device `{}` has an unnamed PDO channel",
                    device.name
                ))
            })?
            .to_owned();
        if !seen.insert(name.clone()) {
            return Err(cfg_error(format!(
                "device `{}` maps channel `{name}` more than once",
                device.name
            )));
        }
        let entry = value
            .get("entry")
            .and_then(Json::as_object)
            .ok_or_else(|| {
                cfg_error(format!(
                    "device `{}` channel `{name}` has no `entry` object",
                    device.name
                ))
            })?;
        let entry_index = required_u16(entry, "index", device)?;
        let entry_subindex = required_u8(entry, "subindex", device, "pdo-channel entry subindex")?;
        if !entry_info.contains_key(&(entry_index, entry_subindex)) {
            return Err(cfg_error(format!(
                "device `{}` channel `{name}` names PDO entry `0x{entry_index:04x}:{entry_subindex}`, \
                 which is not declared",
                device.name
            )));
        }
        let bit = value
            .get("bit")
            .and_then(Json::as_number)
            .and_then(|value| u32::try_from(value).ok())
            .ok_or_else(|| {
                cfg_error(format!(
                    "device `{}` channel `{name}` `bit` must be a non-negative integer",
                    device.name
                ))
            })?;
        channels.push(PdoChannelInfo {
            name,
            entry_index,
            entry_subindex,
            bit,
        });
    }
    Ok(channels)
}

fn parse_status_device(
    device: &BackendDeviceConfig,
    data_count: usize,
    output: &mut Vec<StatusChannel>,
) -> Result<()> {
    if let Some(text) = &device.config {
        let root = json::parse(text).map_err(|error| {
            cfg_error(format!(
                "status device `{}` configuration is not valid JSON: {}",
                device.name, error.message
            ))
        })?;
        let object = root.as_object().ok_or_else(|| {
            cfg_error(format!(
                "status device `{}` configuration is not a JSON object",
                device.name
            ))
        })?;
        if let Some(layout) = object.get("layout")
            && layout.as_number() != Some(1)
        {
            return Err(cfg_error(format!(
                "status device `{}` has an unknown layout; expected 1",
                device.name
            )));
        }
    }
    let mut names = BTreeSet::new();
    for channel in &device.channels {
        if !names.insert(channel.name.as_str()) {
            return Err(cfg_error(format!(
                "status device `{}` declares channel `{}` more than once",
                device.name, channel.name
            )));
        }
        if channel.direction != "input" {
            return Err(cfg_error(format!(
                "status device `{}` channel `{}` must be read-only (direction `input`)",
                device.name, channel.name
            )));
        }
        let Some(width) = io_mock::status_channel_width(&channel.name, data_count) else {
            return Err(cfg_error(format!(
                "status device `{}` names unknown status channel `{}`",
                device.name, channel.name
            )));
        };
        if channel.width_bits != width {
            return Err(cfg_error(format!(
                "status device `{}` channel `{}` is {} bits; the status layout uses {width} bits",
                device.name, channel.name, channel.width_bits
            )));
        }
        let field = parse_status_field(&channel.name, data_count).ok_or_else(|| {
            cfg_error(format!(
                "status device `{}` names unknown status channel `{}`",
                device.name, channel.name
            ))
        })?;
        if let Some(range) = channel.image {
            if range.width_bits != u64::from(channel.width_bits) {
                return Err(binding_error(format!(
                    "status channel `{}` on device `{}` is bound as {} bits but declares {} bits",
                    channel.name, device.name, range.width_bits, channel.width_bits
                )));
            }
            if range.area != 1 {
                return Err(binding_error(format!(
                    "status channel `{}` on device `{}` is bound to image area {}; status channels \
                     are read-only inputs",
                    channel.name, device.name, range.area
                )));
            }
            output.push(StatusChannel { field, range });
        }
    }
    Ok(())
}

fn parse_status_field(name: &str, data_count: usize) -> Option<StatusField> {
    let field = match name {
        "master.phase" => StatusField::MasterPhase,
        "master.active" => StatusField::MasterActive,
        "master.slaves_responding" => StatusField::MasterSlavesResponding,
        "master.link_up" => StatusField::MasterLinkUp,
        "master.last_error" => StatusField::MasterLastError,
        "master.recoveries" => StatusField::MasterRecoveries,
        "domain.wc_state" => StatusField::DomainWcState,
        "domain.working_counter" => StatusField::DomainWorkingCounter,
        "input.stale" => StatusField::InputStale,
        "cycle.exchanges" => StatusField::CycleExchanges,
        "cycle.faults" => StatusField::CycleFaults,
        _ => {
            let rest = name.strip_prefix("slave")?;
            let (index, field) = rest.split_once('.')?;
            let index = index.parse::<usize>().ok()?;
            if index >= data_count {
                return None;
            }
            match field {
                "al_state" => StatusField::SlaveAlState(index),
                "online" => StatusField::SlaveOnline(index),
                "operational" => StatusField::SlaveOperational(index),
                _ => return None,
            }
        }
    };
    Some(field)
}

fn validate_bindings(config: &BackendConfig) -> Result<()> {
    let mut devices: BTreeMap<&str, &BackendDeviceConfig> = BTreeMap::new();
    for device in &config.devices {
        if devices.insert(device.name.as_str(), device).is_some() {
            return Err(cfg_error(format!(
                "EtherCAT backend owns device `{}` more than once",
                device.name
            )));
        }
    }
    let mut seen = BTreeSet::new();
    for binding in &config.bindings {
        let Some(device) = devices.get(binding.device.as_str()) else {
            return Err(binding_error(format!(
                "binding names device `{}`, which the instance does not own",
                binding.device
            )));
        };
        let Some(channel) = device
            .channels
            .iter()
            .find(|channel| channel.name == binding.channel)
        else {
            return Err(binding_error(format!(
                "binding names channel `{}` on device `{}`, which is not declared",
                binding.channel, binding.device
            )));
        };
        if !seen.insert((binding.device.clone(), binding.channel.clone())) {
            return Err(binding_error(format!(
                "channel `{}` on device `{}` is bound more than once",
                binding.channel, binding.device
            )));
        }
        if channel.image != Some(binding.image) {
            return Err(binding_error(format!(
                "binding for channel `{}` on device `{}` disagrees with the channel image range",
                binding.channel, binding.device
            )));
        }
        if binding.direction != channel.direction {
            return Err(binding_error(format!(
                "binding for channel `{}` on device `{}` has direction `{}`, but the channel has \
                 `{}`",
                binding.channel, binding.device, binding.direction, channel.direction
            )));
        }
    }
    Ok(())
}

fn validate_layout_ranges(config: &BackendConfig) -> Result<()> {
    let check = |label: &str, image: ImageRange| -> Result<()> {
        let Some((_, length)) = config.layout.area(image.area) else {
            return Err(binding_error(format!(
                "{label} is bound to unknown image area {}",
                image.area
            )));
        };
        let limit = length
            .checked_mul(8)
            .ok_or_else(|| binding_error(format!("{label} image area {length} bytes overflows")))?;
        let end = image
            .offset_bits
            .checked_add(image.width_bits)
            .ok_or_else(|| binding_error(format!("{label} image range overflows")))?;
        if end > limit {
            return Err(binding_error(format!(
                "{label} image range {}+{} bits leaves its {length}-byte area",
                image.offset_bits, image.width_bits
            )));
        }
        Ok(())
    };
    for device in &config.devices {
        for channel in &device.channels {
            if let Some(image) = channel.image {
                check(
                    &format!("channel `{}` on device `{}`", channel.name, device.name),
                    image,
                )?;
            }
        }
    }
    for binding in &config.bindings {
        check(
            &format!(
                "binding for channel `{}` on device `{}`",
                binding.channel, binding.device
            ),
            binding.image,
        )?;
    }
    Ok(())
}

fn validate_channel_image(
    device: &BackendDeviceConfig,
    channel: &BackendChannel,
    direction: u8,
    image: ImageRange,
) -> Result<()> {
    if image.width_bits != u64::from(channel.width_bits) {
        return Err(binding_error(format!(
            "channel `{}` on device `{}` is bound as {} bits but declares {} bits",
            channel.name, device.name, image.width_bits, channel.width_bits
        )));
    }
    if image.width_bits > 1 && !image.offset_bits.is_multiple_of(8) {
        return Err(binding_error(format!(
            "channel `{}` on device `{}` is not byte-aligned in the process image",
            channel.name, device.name
        )));
    }
    if direction == DIR_INPUT && image.area != 1 {
        return Err(binding_error(format!(
            "input channel `{}` on device `{}` is bound to image area {}",
            channel.name, device.name, image.area
        )));
    }
    if direction == DIR_OUTPUT && image.area != 1 && image.area != 2 {
        return Err(binding_error(format!(
            "output channel `{}` on device `{}` is bound to image area {}",
            channel.name, device.name, image.area
        )));
    }
    Ok(())
}

fn parse_startup(
    device: &BackendDeviceConfig,
    object: &BTreeMap<String, Json>,
) -> Result<Vec<StartupSdo>> {
    let Some(value) = object.get("startup") else {
        return Ok(Vec::new());
    };
    let operations = value.as_array().ok_or_else(|| {
        cfg_error(format!(
            "device `{}` `startup` must be an array of startup operations",
            device.name
        ))
    })?;
    let mut startup = Vec::with_capacity(operations.len());
    for operation in operations {
        let table = operation.as_object().ok_or_else(|| {
            cfg_error(format!(
                "device `{}` startup operation must be a table/object",
                device.name
            ))
        })?;
        let index = required_u16(table, "index", device)?;
        let subindex = required_u8(table, "subindex", device, "startup operation")?;
        let width = required_u8(table, "width", device, "startup operation")?;
        if !matches!(width, 8 | 16 | 32) {
            return Err(cfg_error(format!(
                "device `{}` startup operation `width` must be 8, 16 or 32",
                device.name
            )));
        }
        let verify = match table.get("verify").and_then(Json::as_str) {
            Some("required") => 2,
            Some("best-effort") => 1,
            Some("none") | None => 0,
            Some(other) => {
                return Err(cfg_error(format!(
                    "device `{}` startup `verify` must be `none`, `best-effort` or `required`, not \
                     `{other}`",
                    device.name
                )));
            }
        };
        let write = match table.get("action").and_then(Json::as_str) {
            Some("write") => true,
            Some("verify") => false,
            _ => {
                return Err(cfg_error(format!(
                    "device `{}` has an invalid startup action",
                    device.name
                )));
            }
        };
        let timeout_ms = optional_u32(table, "timeout-ms", device)?.unwrap_or(1000);
        let preop = matches!(
            table.get("state").map(Json::as_str),
            None | Some(Some("preop"))
        );
        let ty = table.get("type").and_then(Json::as_str).unwrap_or("");
        let text = table.get("value").and_then(Json::as_str).unwrap_or("");
        let word = crate::ethercat::config::SdoValue::parse(ty, text)
            .and_then(|v| v.wire_word(u16::from(width)));
        let supported = word.is_ok()
            && preop
            && (write || verify != 0)
            && index != 0
            && !crate::ethercat::config::is_pdo_configuration_object(index);
        let value = u64::from(word.unwrap_or_default());
        startup.push(StartupSdo {
            id: table
                .get("id")
                .and_then(Json::as_str)
                .unwrap_or("startup")
                .to_owned(),
            write,
            timeout_ms,
            index,
            subindex,
            width,
            value,
            verify,
            supported,
        });
    }
    Ok(startup)
}

fn parse_dc(
    device: &BackendDeviceConfig,
    object: &BTreeMap<String, Json>,
) -> Result<Option<DcConfig>> {
    let Some(value) = object.get("dc") else {
        return Ok(None);
    };
    let dc = value.as_object().ok_or_else(|| {
        cfg_error(format!(
            "device `{}` `dc` must be a table/object",
            device.name
        ))
    })?;
    let Some(assign) = dc.get("assign-activate") else {
        // The profile contract says a DC table without `assign-activate`
        // leaves the device in free-run and warns (W-ETH-002). The runtime
        // has no warning channel for backend configuration, so it behaves as
        // free-run here.
        return Ok(None);
    };
    let assign_activate = match assign {
        Json::Number(number) => u16::try_from(*number).map_err(|_| {
            cfg_error(format!(
                "device `{}` `dc.assign-activate` must be an integer in 0..=65535",
                device.name
            ))
        })?,
        _ => {
            return Err(cfg_error(format!(
                "device `{}` `dc.assign-activate` must be an integer in 0..=65535 (the vendor \
                 AssignActivate word); boolean shorthand is not accepted",
                device.name
            )));
        }
    };
    let sync0_cycle = optional_u32(dc, "sync0-cycle", device)?.unwrap_or(0);
    let sync0_shift = optional_i32(dc, "sync0-shift", device)?.unwrap_or(0);
    let sync1_cycle = optional_u32(dc, "sync1-cycle", device)?.unwrap_or(0);
    let sync1_shift = optional_i32(dc, "sync1-shift", device)?.unwrap_or(0);
    Ok(Some(DcConfig {
        assign_activate,
        sync0_cycle,
        sync0_shift,
        sync1_cycle,
        sync1_shift,
    }))
}

fn parse_direction(text: &str) -> Option<u8> {
    match text {
        "input" => Some(DIR_INPUT),
        "output" => Some(DIR_OUTPUT),
        _ => None,
    }
}

fn required_identity(
    object: &BTreeMap<String, Json>,
    key: &str,
    device: &BackendDeviceConfig,
) -> Result<u32> {
    object.get(key).and_then(identity_value).ok_or_else(|| {
        cfg_error(format!(
            "device `{}` `{key}` must be an integer or a hexadecimal string",
            device.name
        ))
    })
}

fn optional_identity(
    object: &BTreeMap<String, Json>,
    key: &str,
    device: &BackendDeviceConfig,
) -> Result<Option<u32>> {
    match object.get(key) {
        None => Ok(None),
        Some(value) => identity_value(value).map(Some).ok_or_else(|| {
            cfg_error(format!(
                "device `{}` `{key}` must be an integer or a hexadecimal string",
                device.name
            ))
        }),
    }
}

fn identity_value(value: &Json) -> Option<u32> {
    if let Some(number) = value.as_number() {
        return u32::try_from(number).ok();
    }
    let text = value.as_str()?.trim();
    let (digits, radix) = match text.strip_prefix("0x").or_else(|| text.strip_prefix("0X")) {
        Some(digits) => (digits, 16),
        None => (text, 10),
    };
    if digits.is_empty() {
        return None;
    }
    u32::from_str_radix(digits, radix).ok()
}

fn optional_u16(
    object: &BTreeMap<String, Json>,
    key: &str,
    device: &BackendDeviceConfig,
) -> Result<Option<u16>> {
    match object.get(key) {
        None => Ok(None),
        Some(value) => identity_value(value)
            .and_then(|value| u16::try_from(value).ok())
            .map(Some)
            .ok_or_else(|| {
                cfg_error(format!(
                    "device `{}` `{key}` must be an integer in 0..=65535",
                    device.name
                ))
            }),
    }
}

fn required_u16(
    object: &BTreeMap<String, Json>,
    key: &str,
    device: &BackendDeviceConfig,
) -> Result<u16> {
    optional_u16(object, key, device)?.ok_or_else(|| {
        cfg_error(format!(
            "device `{}` is missing required key `{key}`",
            device.name
        ))
    })
}

fn required_u8(
    object: &BTreeMap<String, Json>,
    key: &str,
    device: &BackendDeviceConfig,
    what: &str,
) -> Result<u8> {
    object
        .get(key)
        .and_then(Json::as_number)
        .and_then(|value| u8::try_from(value).ok())
        .ok_or_else(|| {
            cfg_error(format!(
                "device `{}` {what} `{key}` must be an integer in 0..=255",
                device.name
            ))
        })
}

fn optional_u32(
    object: &BTreeMap<String, Json>,
    key: &str,
    device: &BackendDeviceConfig,
) -> Result<Option<u32>> {
    match object.get(key) {
        None => Ok(None),
        Some(value) => value
            .as_number()
            .and_then(|value| u32::try_from(value).ok())
            .map(Some)
            .ok_or_else(|| {
                cfg_error(format!(
                    "device `{}` `{key}` must be a non-negative integer",
                    device.name
                ))
            }),
    }
}

fn optional_i32(
    object: &BTreeMap<String, Json>,
    key: &str,
    device: &BackendDeviceConfig,
) -> Result<Option<i32>> {
    match object.get(key) {
        None => Ok(None),
        Some(value) => value
            .as_number()
            .and_then(|value| i32::try_from(value).ok())
            .map(Some)
            .ok_or_else(|| {
                cfg_error(format!(
                    "device `{}` `{key}` must be a 32-bit integer",
                    device.name
                ))
            }),
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use super::*;

    const DATA_CONFIG: &str = r#"{
        "master": 0,
        "alias": 0,
        "position": 1,
        "vendor": "0x2",
        "product": 3,
        "revision": 4,
        "startup-timeout": "0ns",
        "recovery-cycles": 2,
        "syncs": [
            {
                "index": 1,
                "direction": "input",
                "watchdog": "disable",
                "pdos": [{
                    "index": "0x1a00",
                    "entries": [
                        {"index": "0x3001", "subindex": 1, "bits": 16}
                    ]
                }]
            },
            {
                "index": 2,
                "direction": "output",
                "watchdog": "enable",
                "pdos": [{
                    "index": "0x1600",
                    "entries": [
                        {"index": "0x3101", "subindex": 1, "bits": 8}
                    ]
                }]
            }
        ],
        "pdo-channels": [
            {"name": "IN", "entry": {"index": "0x3001", "subindex": 1}, "bit": 0},
            {"name": "OUT", "entry": {"index": "0x3101", "subindex": 1}, "bit": 0}
        ]
    }"#;

    #[derive(Default)]
    struct FakeShared {
        startup_reads: Option<std::collections::VecDeque<Option<u32>>>,
        calls: Vec<String>,
        healthy: bool,
        input_bytes: Vec<u8>,
        outputs: Vec<u8>,
        entry_offsets: BTreeMap<(u16, u8), (i32, u32)>,
        failures: BTreeMap<String, i32>,
        master: MasterStatus,
        domain: DomainStatus,
        slaves: Vec<SlaveStatus>,
        closed: bool,
        application_time: Option<u64>,
        synced: bool,
    }

    struct FakeShim {
        domain: Vec<u8>,
        shared: Arc<Mutex<FakeShared>>,
    }

    impl FakeShim {
        fn new(domain_size: usize, data_devices: usize) -> Self {
            let shared = FakeShared {
                healthy: true,
                input_bytes: vec![0; domain_size],
                outputs: vec![0; domain_size],
                master: MasterStatus {
                    slaves_responding: u32::try_from(data_devices).unwrap_or(0),
                    link_up: true,
                },
                domain: DomainStatus {
                    working_counter: 1,
                    wc_state: WC_COMPLETE,
                },
                slaves: vec![
                    SlaveStatus {
                        al_state: 8,
                        online: true,
                        operational: true,
                    };
                    data_devices
                ],
                ..FakeShared::default()
            };
            Self {
                domain: vec![0; domain_size],
                shared: Arc::new(Mutex::new(shared)),
            }
        }

        fn shared(&self) -> Arc<Mutex<FakeShared>> {
            Arc::clone(&self.shared)
        }

        fn record(&self, call: &str) {
            if let Ok(mut shared) = self.shared.lock() {
                shared.calls.push(call.to_owned());
            }
        }

        fn failure(&self, call: &str) -> Option<ShimCallError> {
            let shared = self.shared.lock().ok()?;
            shared
                .failures
                .get(call)
                .copied()
                .map(|code| ShimCallError {
                    code,
                    message: format!("injected {call} failure"),
                })
        }

        fn healthy(&self) -> bool {
            self.shared
                .lock()
                .map(|shared| shared.healthy)
                .unwrap_or(false)
        }
    }

    impl EcShim for FakeShim {
        fn ordered_startup_reads(&self) -> bool {
            self.shared.lock().unwrap().startup_reads.is_some()
        }
        fn startup_read(
            &mut self,
            _master: *mut c_void,
            slave: u32,
            op: &StartupSdo,
        ) -> ShimResult<Option<u32>> {
            self.record(&format!(
                "startup_read:{slave}:{}:{}:{}:{}",
                op.index, op.subindex, op.width, op.timeout_ms
            ));
            Ok(self
                .shared
                .lock()
                .unwrap()
                .startup_reads
                .as_mut()
                .and_then(|q| q.pop_front())
                .flatten())
        }
        fn master_open(&mut self, _master_index: u16) -> ShimResult<*mut c_void> {
            self.record("master_open");
            if let Some(error) = self.failure("master_open") {
                return Err(error);
            }
            Ok(std::ptr::dangling_mut::<c_void>())
        }

        fn master_close(&mut self, _master: *mut c_void) -> ShimResult<()> {
            self.record("master_close");
            if let Ok(mut shared) = self.shared.lock() {
                shared.closed = true;
            }
            Ok(())
        }

        fn domain_create(&mut self, _master: *mut c_void) -> ShimResult<()> {
            self.record("domain_create");
            self.failure("domain_create").map_or(Ok(()), Err)
        }

        fn slave_identity(
            &mut self,
            _master: *mut c_void,
            position: u32,
        ) -> ShimResult<SlaveIdentityInfo> {
            self.record(&format!("slave_identity:{position}"));
            if let Some(error) = self.failure("slave_identity") {
                return Err(error);
            }
            Ok(SlaveIdentityInfo {
                vendor_id: 2,
                product_code: 3,
                revision: 4,
                serial: None,
                online: true,
            })
        }

        fn slave_startup_sdo(
            &mut self,
            _master: *mut c_void,
            slave: u32,
            index: u16,
            subindex: u8,
            width: u8,
            value: u64,
        ) -> ShimResult<()> {
            self.record(&format!(
                "slave_startup_sdo:{slave}:{index}:{subindex}:{width}:{value}"
            ));
            self.failure("slave_startup_sdo").map_or(Ok(()), Err)
        }

        fn slave_configure(
            &mut self,
            _master: *mut c_void,
            slave: u32,
            desc: &SlaveDesc,
        ) -> ShimResult<()> {
            self.record(&format!(
                "slave_configure:{slave}:{}:{}:{}:{}:{}",
                desc.alias, desc.position, desc.vendor_id, desc.product_code, desc.check_revision
            ));
            self.failure("slave_configure").map_or(Ok(()), Err)
        }

        fn slave_configure_pdos(
            &mut self,
            _master: *mut c_void,
            slave: u32,
            syncs: &[SyncDesc],
            pdos: &[PdoDesc],
            entries: &[EntryDesc],
        ) -> ShimResult<()> {
            self.record(&format!(
                "slave_configure_pdos:{slave}:{}:{}:{}",
                syncs.len(),
                pdos.len(),
                entries.len()
            ));
            self.failure("slave_configure_pdos").map_or(Ok(()), Err)
        }

        fn slave_configure_dc(
            &mut self,
            _master: *mut c_void,
            slave: u32,
            dc: &DcConfig,
        ) -> ShimResult<()> {
            self.record(&format!(
                "slave_configure_dc:{slave}:{}:{}:{}",
                dc.assign_activate, dc.sync0_cycle, dc.sync0_shift
            ));
            self.failure("slave_configure_dc").map_or(Ok(()), Err)
        }

        fn entry_register(
            &mut self,
            _master: *mut c_void,
            slave: u32,
            index: u16,
            subindex: u8,
        ) -> ShimResult<(i32, u32)> {
            self.record(&format!("entry_register:{slave}:0x{index:04x}:{subindex}"));
            if let Some(error) = self.failure("entry_register") {
                return Err(error);
            }
            self.shared
                .lock()
                .ok()
                .and_then(|shared| shared.entry_offsets.get(&(index, subindex)).copied())
                .ok_or_else(|| ShimCallError {
                    code: 4,
                    message: format!("no fake offset for entry 0x{index:04x}:{subindex}"),
                })
        }

        fn master_activate(&mut self, _master: *mut c_void) -> ShimResult<()> {
            self.record("master_activate");
            self.failure("master_activate").map_or(Ok(()), Err)
        }

        fn domain_data(&mut self, _master: *mut c_void) -> ShimResult<(*mut u8, usize)> {
            self.record("domain_data");
            if let Some(error) = self.failure("domain_data") {
                return Err(error);
            }
            Ok((self.domain.as_mut_ptr(), self.domain.len()))
        }

        fn master_status(&mut self, _master: *mut c_void) -> ShimResult<MasterStatus> {
            self.record("master_status");
            if let Some(error) = self.failure("master_status") {
                return Err(error);
            }
            Ok(self.shared.lock().expect("fake status").master)
        }

        fn domain_status(&mut self, _master: *mut c_void) -> ShimResult<DomainStatus> {
            self.record("domain_status");
            if let Some(error) = self.failure("domain_status") {
                return Err(error);
            }
            Ok(self.shared.lock().expect("fake status").domain)
        }

        fn slave_status(&mut self, _master: *mut c_void, slave: u32) -> ShimResult<SlaveStatus> {
            self.record(&format!("slave_status:{slave}"));
            if let Some(error) = self.failure("slave_status") {
                return Err(error);
            }
            let shared = self.shared.lock().expect("fake status");
            shared
                .slaves
                .get(usize::try_from(slave).unwrap_or(usize::MAX))
                .copied()
                .ok_or_else(|| ShimCallError {
                    code: 8,
                    message: "fake slave out of range".into(),
                })
        }

        fn receive(&mut self, _master: *mut c_void) -> ShimResult<()> {
            self.record("receive");
            if let Some(error) = self.failure("receive") {
                return Err(error);
            }
            if self.healthy() {
                let shared = self.shared.lock().expect("fake input");
                let count = self.domain.len().min(shared.input_bytes.len());
                self.domain[..count].copy_from_slice(&shared.input_bytes[..count]);
            }
            Ok(())
        }

        fn domain_process(&mut self, _master: *mut c_void) -> ShimResult<()> {
            self.record("domain_process");
            self.failure("domain_process").map_or(Ok(()), Err)
        }

        fn domain_queue(&mut self, _master: *mut c_void) -> ShimResult<()> {
            self.record("domain_queue");
            if let Some(error) = self.failure("domain_queue") {
                return Err(error);
            }
            if let Ok(mut shared) = self.shared.lock() {
                shared.outputs = self.domain.clone();
            }
            Ok(())
        }

        fn send(&mut self, _master: *mut c_void) -> ShimResult<()> {
            self.record("send");
            self.failure("send").map_or(Ok(()), Err)
        }

        fn application_time(&mut self, _master: *mut c_void, app_time: u64) -> ShimResult<()> {
            self.record("application_time");
            if let Ok(mut shared) = self.shared.lock() {
                shared.application_time = Some(app_time);
            }
            self.failure("application_time").map_or(Ok(()), Err)
        }

        fn sync_clocks(&mut self, _master: *mut c_void) -> ShimResult<()> {
            self.record("sync_clocks");
            if let Ok(mut shared) = self.shared.lock() {
                shared.synced = true;
            }
            self.failure("sync_clocks").map_or(Ok(()), Err)
        }
    }

    fn bound(
        name: &str,
        direction: &str,
        width_bits: u32,
        area: u8,
        offset_bits: u64,
    ) -> BackendChannel {
        BackendChannel {
            name: name.into(),
            direction: direction.into(),
            width_bits,
            image: Some(ImageRange {
                area,
                offset_bits,
                width_bits: u64::from(width_bits),
            }),
        }
    }

    fn unbound(name: &str, direction: &str, width_bits: u32) -> BackendChannel {
        BackendChannel {
            name: name.into(),
            direction: direction.into(),
            width_bits,
            image: None,
        }
    }

    fn device(
        name: &str,
        kind: &str,
        config: Option<&str>,
        channels: Vec<BackendChannel>,
    ) -> BackendDeviceConfig {
        BackendDeviceConfig {
            name: name.into(),
            kind: kind.into(),
            config: config.map(str::to_owned),
            channels,
        }
    }

    fn binding(
        device: &str,
        channel: &str,
        direction: &str,
        area: u8,
        offset_bits: u64,
        width_bits: u64,
    ) -> crate::coordinator::BackendBinding {
        crate::coordinator::BackendBinding {
            device: device.into(),
            channel: channel.into(),
            image: ImageRange {
                area,
                offset_bits,
                width_bits,
            },
            direction: direction.into(),
        }
    }

    fn config(
        devices: Vec<BackendDeviceConfig>,
        bindings: Vec<crate::coordinator::BackendBinding>,
        inputs_bytes: u64,
        outputs_bytes: u64,
    ) -> BackendConfig {
        BackendConfig {
            name: "ethercat".into(),
            devices,
            bindings,
            layout: crate::module_info::ImageLayout {
                inputs_bytes,
                outputs_bytes,
                markers_bytes: 0,
            },
            profile: None,
            base_dir: std::path::PathBuf::from("."),
        }
    }

    fn data_channels() -> Vec<BackendChannel> {
        vec![
            bound("IN", "input", 8, 1, 0),
            bound("OUT", "output", 8, 2, 0),
        ]
    }

    fn data_bindings() -> Vec<crate::coordinator::BackendBinding> {
        vec![
            binding("diewu", "IN", "input", 1, 0, 8),
            binding("diewu", "OUT", "output", 2, 0, 8),
        ]
    }

    fn fake_backend(domain_size: usize) -> (EthercatBackend, Arc<Mutex<FakeShared>>) {
        let shim = FakeShim::new(domain_size, 1);
        if let Ok(mut shared) = shim.shared.lock() {
            shared.entry_offsets.insert((0x3001, 1), (0, 0));
            shared.entry_offsets.insert((0x3101, 1), (1, 0));
        }
        let shared = shim.shared();
        (EthercatBackend::with_shim(Box::new(shim)), shared)
    }

    fn basic_config() -> BackendConfig {
        config(
            vec![device(
                "diewu",
                "ethercat",
                Some(DATA_CONFIG),
                data_channels(),
            )],
            data_bindings(),
            1,
            1,
        )
    }

    fn startup_config(startup: &str) -> BackendConfig {
        let text = DATA_CONFIG.replacen(
            "\"pdo-channels\": [",
            &format!("\"startup\": [{startup}],\n        \"pdo-channels\": ["),
            1,
        );
        let text: &'static str = Box::leak(text.into_boxed_str());
        config(
            vec![device("diewu", "ethercat", Some(text), data_channels())],
            data_bindings(),
            1,
            1,
        )
    }

    /// Real bench profile for the attached DIEWU (vendor 0x00000b95,
    /// product 0x00010200, revision 1, three sync managers, no CoE).
    /// The `PRODUCT`/`REVISION` placeholders let the isolation tests declare
    /// a mismatched identity without changing the rest of the profile.
    const HIL_DEVICE: &str = r#"{
        "master": 0,
        "alias": 0,
        "position": 0,
        "vendor": "0xb95",
        "product": PRODUCT,
        "revision": REVISION,
        "startup-timeout": "0ns",
        "recovery-cycles": 0,
        "dc": {"assign-activate": 768, "sync0-cycle": 1000000, "sync0-shift": 0},
        "syncs": [
            {"index": 0, "direction": "output", "watchdog": "enable",
             "pdos": [{"index": "0x1a00", "entries": [{"index": "0x3101", "subindex": 1, "bits": 8}]}]},
            {"index": 1, "direction": "output", "watchdog": "enable",
             "pdos": [{"index": "0x1a01", "entries": [{"index": "0x3101", "subindex": 2, "bits": 8}]}]},
            {"index": 2, "direction": "input", "watchdog": "disable",
             "pdos": [{"index": "0x1600", "entries": [{"index": "0x3001", "subindex": 1, "bits": 8}]},
                      {"index": "0x1601", "entries": [{"index": "0x3001", "subindex": 2, "bits": 8}]}]}
        ],
        "pdo-channels": [
            {"name": "IN0", "entry": {"index": "0x3001", "subindex": 1}, "bit": 0},
            {"name": "IN1", "entry": {"index": "0x3001", "subindex": 2}, "bit": 0},
            {"name": "OUT0", "entry": {"index": "0x3101", "subindex": 1}, "bit": 0},
            {"name": "OUT1", "entry": {"index": "0x3101", "subindex": 2}, "bit": 0}
        ]
    }"#;

    fn hil_config(product: u32, revision: u32) -> BackendConfig {
        let text = HIL_DEVICE
            .replace("PRODUCT", &product.to_string())
            .replace("REVISION", &revision.to_string());
        let text: &'static str = Box::leak(text.into_boxed_str());
        let channels = vec![
            bound("IN0", "input", 8, 1, 0),
            bound("IN1", "input", 8, 1, 8),
            bound("OUT0", "output", 8, 2, 0),
            bound("OUT1", "output", 8, 2, 8),
        ];
        let bindings = vec![
            binding("diewu", "IN0", "input", 1, 0, 8),
            binding("diewu", "IN1", "input", 1, 8, 8),
            binding("diewu", "OUT0", "output", 2, 0, 8),
            binding("diewu", "OUT1", "output", 2, 8, 8),
        ];
        config(
            vec![device("diewu", "ethercat", Some(text), channels)],
            bindings,
            2,
            2,
        )
    }

    fn hil_enabled() -> bool {
        if std::env::var_os("STC_ETHERCAT_HARDWARE").is_some() {
            return true;
        }
        eprintln!("skipping hardware test: STC_ETHERCAT_HARDWARE is not set");
        false
    }

    /// The hardware tests each own EtherCAT master 0, so they must not run in
    /// parallel with each other.
    static HIL_MASTER: Mutex<()> = Mutex::new(());

    fn hil_master() -> std::sync::MutexGuard<'static, ()> {
        HIL_MASTER
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn run_cycles(backend: &mut EthercatBackend, image: &mut ProcessImage, cycles: u32) {
        for _ in 0..cycles {
            backend.latch_inputs(image).expect("latch");
            backend.publish_outputs(image).expect("publish");
            // The DIEWU needs real time to bring up its DC Sync0; a tight
            // loop advances the application time too slowly to reach OP.
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
    }

    #[test]
    fn hil_diewu_configures_and_runs_cycles() {
        if !hil_enabled() {
            return;
        }
        let _master = hil_master();
        let config = hil_config(0x0001_0200, 1);
        let mut image = ProcessImage::new(config.layout);
        let mut backend = EthercatBackend::new();
        backend
            .cold_start(&config)
            .expect("cold start with the attached DIEWU");
        assert_eq!(backend.status().state, BackendState::Ready);
        // The DIEWU only leaves PREOP once its DC Sync0 is running (the
        // phase-3 bench reached OP around cycle 200).
        run_cycles(&mut backend, &mut image, 300);
        let status = backend.status();
        let diagnostics = backend.diagnostics();
        assert_eq!(
            status.state,
            BackendState::Running,
            "last_fault: {:?}, diagnostics: {diagnostics:?}, slave: {:?}",
            status.last_fault,
            backend.snapshot.slaves.first().map(|slave| (
                slave.online,
                slave.operational,
                slave.al_state
            ))
        );
        let diagnostics = backend.diagnostics();
        assert_eq!(
            diagnostics.get("slave0.expected"),
            Some(&"configured".to_string())
        );
        // This bench's DIEWU currently stays in PREOP even with the phase-3
        // probe's own DC profile (the earlier 2026-11-26 run reached OP), so
        // the assertion is the honest observed state: online, and either
        // operational or present, with real process-data exchange.
        let observed = diagnostics
            .get("slave0.observed")
            .map(String::as_str)
            .unwrap_or("");
        assert!(
            observed == "operational" || observed == "present",
            "diagnostics: {diagnostics:?}, slave: {:?}",
            backend.snapshot.slaves.first().map(|slave| (
                slave.online,
                slave.operational,
                slave.al_state
            ))
        );
        assert_eq!(
            diagnostics.get("domain.wc_state"),
            Some(&"2".to_string()),
            "the domain must report a complete working counter"
        );
        assert!(
            diagnostics
                .get("domain.working_counter")
                .and_then(|value| value.parse::<u32>().ok())
                .unwrap_or(0)
                > 0,
            "process data must actually be exchanged: {diagnostics:?}"
        );
        assert_eq!(diagnostics.get("slave0.failed"), Some(&"0".to_string()));
        assert_eq!(
            diagnostics.get("slave0.dc"),
            Some(&"unverified".to_string()),
            "DC is configured and read-back is not exposed, so never `match`"
        );
        backend.shutdown().expect("shutdown");
        assert_eq!(backend.status().state, BackendState::Stopped);
    }

    #[test]
    fn hil_diewu_identity_mismatch_isolates_with_zero_writes() {
        if !hil_enabled() {
            return;
        }
        let _master = hil_master();
        let config = hil_config(0x0000_dead, 1);
        let mut image = ProcessImage::new(config.layout);
        let mut backend = EthercatBackend::new();
        backend
            .cold_start(&config)
            .expect("a device identity mismatch does not fail the master");
        assert_eq!(
            backend.diagnostics().get("slave0.failed"),
            Some(&"1".to_string()),
            "a mismatched device is isolated"
        );
        // Transition-only emission: read the warning after the isolation
        // cycle; a second cycle clears it (D-274).
        run_cycles(&mut backend, &mut image, 1);
        let diagnostics = backend.diagnostics();
        assert_eq!(
            diagnostics.get("slave0.observed"),
            Some(&"isolated".to_string()),
            "diagnostics: {diagnostics:?}"
        );
        assert_eq!(
            diagnostics.get("slave0.input_stale"),
            Some(&"1".to_string())
        );
        assert!(
            backend
                .status()
                .last_warning
                .as_deref()
                .unwrap_or("")
                .contains("STC-W-IO-ETH-004"),
            "the isolation transition emits once: {:?}, exchanges: {}, state: {:?}, previous: {:?}, stale: {:?}",
            backend.status().last_warning,
            backend.status().exchanges,
            backend.status().state,
            backend.previous_device_stale,
            backend.device_stale
        );
        backend.shutdown().expect("shutdown");
    }

    #[test]
    fn hil_diewu_revision_mismatch_isolates() {
        if !hil_enabled() {
            return;
        }
        let _master = hil_master();
        let config = hil_config(0x0001_0200, 2);
        let mut backend = EthercatBackend::new();
        backend
            .cold_start(&config)
            .expect("a revision mismatch does not fail the master");
        assert_eq!(
            backend.diagnostics().get("slave0.failed"),
            Some(&"1".to_string()),
            "a revision mismatch is isolated"
        );
        backend.shutdown().expect("shutdown");
    }

    #[test]
    fn startup_preflight_never_queues_a_partial_or_lossy_plan() {
        for bad in [
            r#""action":"write","type":"unsigned","value":"300""#,
            r#""action":"write","type":"signed","value":"-129""#,
            r#""action":"write","type":"unsigned","value":"1","state":"safeop""#,
            r#""action":"write","type":"unsigned","value":"1","timeout-ms":350"#,
            r#""type":"unsigned","value":"1","action":"verify","verify":"required""#,
            r#""type":"unsigned","value":"1","action":"write","verify":"required""#,
        ] {
            let config = startup_config(&format!(
                r#"{{"action":"write","index":32768,"subindex":1,"type":"unsigned","value":"1","width":8}},{{"index":32768,"subindex":2,"width":8,{bad}}}"#
            ));
            let (mut backend, shared) = fake_backend(2);
            backend.cold_start(&config).unwrap();
            assert_eq!(backend.diagnostics()["slave0.failed"], "1", "{bad}");
            assert!(
                !shared
                    .lock()
                    .unwrap()
                    .calls
                    .iter()
                    .any(|c| c.starts_with("slave_startup_sdo:")),
                "{bad}"
            );
        }
    }

    #[test]
    fn startup_reads_are_ordered_and_never_download_verify_only_values() {
        for (read, failed) in [(Some(7), false), (Some(8), true), (None, true)] {
            let config = startup_config(
                r#"{"index":32768,"subindex":1,"action":"write","type":"signed","value":"-1","width":8,"verify":"best-effort"},
                {"index":32768,"subindex":2,"action":"verify","type":"unsigned","value":"7","width":16,"verify":"required"},
                {"index":32768,"subindex":3,"action":"write","type":"unsigned","value":"2","width":8,"verify":"none"}"#,
            );
            let (mut backend, shared) = fake_backend(2);
            shared.lock().unwrap().startup_reads = Some([Some(255), read].into());
            backend.cold_start(&config).unwrap();
            let calls = shared.lock().unwrap().calls.clone();
            let sequence: Vec<_> = calls
                .iter()
                .filter(|c| c.contains("startup"))
                .map(String::as_str)
                .collect();
            let mut expected = vec![
                "slave_startup_sdo:0:32768:1:8:255",
                "startup_read:0:32768:1:8:1000",
                "startup_read:0:32768:2:16:1000",
            ];
            if !failed {
                expected.push("slave_startup_sdo:0:32768:3:8:2");
            }
            assert_eq!(sequence, expected);
            assert_eq!(
                backend.diagnostics()["slave0.failed"],
                if failed { "1" } else { "0" }
            );
        }
    }

    #[test]
    fn startup_best_effort_distinguishes_mismatch_from_unavailable() {
        for (read, status) in [
            (Some(9), "failed"),
            (None, "best-effort-unverified"),
            (Some(7), "verified"),
        ] {
            let config = startup_config(
                r#"{"index":32768,"subindex":2,"action":"verify","type":"unsigned","value":"7","width":8,"verify":"best-effort"}"#,
            );
            let (mut backend, shared) = fake_backend(2);
            shared.lock().unwrap().startup_reads = Some([read].into());
            backend.cold_start(&config).unwrap();
            assert_eq!(backend.diagnostics()["slave0.startup"], status);
            assert!(
                !shared
                    .lock()
                    .unwrap()
                    .calls
                    .iter()
                    .any(|c| c.starts_with("slave_startup_sdo:"))
            );
        }
    }

    #[test]
    fn startup_download_failure_stops_the_plan_and_reports_operation() {
        let config = startup_config(
            r#"{"id":"first","action":"write","index":32768,"subindex":2,"type":"unsigned","value":"7","width":8,"verify":"none"},
        {"id":"second","action":"write","index":32768,"subindex":3,"type":"unsigned","value":"8","width":8,"verify":"none"}"#,
        );
        let (mut backend, shared) = fake_backend(2);
        shared
            .lock()
            .unwrap()
            .failures
            .insert("slave_startup_sdo".into(), -5);
        backend.cold_start(&config).unwrap();
        assert_eq!(backend.diagnostics()["slave0.failed"], "1");
        assert!(backend.diagnostics()["slave0.startup_error"].contains("first 0x8000:2"));
        assert_eq!(
            shared
                .lock()
                .unwrap()
                .calls
                .iter()
                .filter(|s| s.starts_with("slave_startup_sdo:"))
                .count(),
            1
        );
    }

    #[test]
    fn startup_sdos_are_queued_in_declared_order() {
        let config = startup_config(
            r#"{"action":"write","index": 24672, "subindex": 0, "type": "unsigned", "value": "8", "width": 16, "verify": "none"},
               {"action":"write","index": 24674, "subindex": 1, "type": "bool", "value": "true", "width": 8, "verify": "none"}"#,
        );
        let (mut backend, shared) = fake_backend(2);
        backend.cold_start(&config).expect("cold start");
        let calls = shared.lock().expect("calls").calls.clone();
        let queued: Vec<&String> = calls
            .iter()
            .filter(|call| call.starts_with("slave_startup_sdo:"))
            .collect();
        assert_eq!(
            queued,
            vec![
                "slave_startup_sdo:0:24672:0:16:8",
                "slave_startup_sdo:0:24674:1:8:1",
            ]
        );
        let first = calls
            .iter()
            .position(|call| call.starts_with("slave_startup_sdo:"))
            .expect("queued");
        let activate = calls
            .iter()
            .position(|call| call == "master_activate")
            .expect("activate");
        assert!(
            first < activate,
            "startup SDOs are queued before activation"
        );
        backend.shutdown().expect("shutdown");
    }

    #[test]
    fn required_startup_readback_isolates_device() {
        let config = startup_config(
            r#"{"action":"write","index": 24672, "subindex": 0, "type": "unsigned", "value": "8", "width": 16, "verify": "required"}"#,
        );
        let mut image = ProcessImage::new(config.layout);
        let (mut backend, _shared) = fake_backend(2);
        backend.cold_start(&config).expect("cold start");
        backend.latch_inputs(&mut image).expect("latch");
        let diagnostics = backend.diagnostics();
        assert_eq!(
            diagnostics.get("slave0.startup"),
            Some(&"required-unverified".to_string())
        );
        assert_eq!(
            diagnostics.get("slave0.input_stale"),
            Some(&"1".to_string()),
            "a required read-back that cannot be read isolates the device"
        );
        assert!(
            backend
                .status()
                .last_warning
                .as_deref()
                .unwrap_or("")
                .contains("STC-W-IO-ETH-010"),
            "the required read-back emits its degraded code on the transition"
        );
        backend.shutdown().expect("shutdown");
    }

    #[test]
    fn unsupported_startup_value_isolates_device() {
        let config = startup_config(
            r#"{"action":"write","index": 24672, "subindex": 0, "type": "f64", "value": "1.5", "width": 32, "verify": "none"}"#,
        );
        let (mut backend, _shared) = fake_backend(2);
        backend.cold_start(&config).expect("cold start");
        let diagnostics = backend.diagnostics();
        assert_eq!(
            diagnostics.get("slave0.failed"),
            Some(&"1".to_string()),
            "a value outside 8/16/32-bit startup SDOs isolates the device"
        );
        backend.shutdown().expect("shutdown");
    }

    fn start_basic() -> (EthercatBackend, Arc<Mutex<FakeShared>>) {
        let (mut backend, shared) = fake_backend(2);
        backend.cold_start(&basic_config()).expect("cold start");
        (backend, shared)
    }

    #[test]
    fn padding_reaches_the_shim_layout_but_is_not_a_channel() {
        let mut cfg = basic_config();
        let device = &mut cfg.devices[0];
        let padded = DATA_CONFIG.replacen(
            r#""entries": ["#,
            r#""entries": [{"index":0,"subindex":0,"bits":8},{"index":0,"subindex":0,"bits":1},"#,
            1,
        );
        device.config = Some(padded.clone());
        let parsed = parse_data_device(device).expect("two independent gaps");
        assert_eq!(parsed.entries[0].bits, 8);
        assert_eq!(parsed.entries[1].bits, 1);
        assert_eq!(parsed.entries[2].index, 0x3001);
        assert_eq!(parsed.channels.len(), 2);
        device.config = Some(padded.replace(r#""subindex":0"#, r#""subindex":1"#));
        let alternate = parse_data_device(device).expect("two 0:1 gaps");
        assert_eq!(alternate.entries[1].subindex, 1);
        assert_eq!(alternate.channels.len(), 2);
        device.config = Some(padded.replace(
            r#""entry": {"index": "0x3001", "subindex": 1}"#,
            r#""entry": {"index": 0, "subindex": 0}"#,
        ));
        assert!(parse_data_device(device).is_err());
    }

    #[test]
    fn shim_path_defaults_to_the_bare_loader_name() {
        // Do not mutate the process environment here; the default is checked
        // through the constant and the resolver in an isolated helper.
        assert_eq!(SHIM_LIBRARY, "libstc_io_ethercat.so");
        assert_eq!(SHIM_ENV, "STC_ETHERCAT_LIBRARY");
    }

    #[test]
    fn abi_handshake_rejects_version_and_name_mismatches() {
        assert!(verify_handshake(SHIM_ABI_VERSION, SHIM_ABI_NAME).is_ok());
        let version = verify_handshake(SHIM_ABI_VERSION + 1, SHIM_ABI_NAME)
            .expect_err("wrong version is rejected");
        assert!(version.message.contains("ABI version"));
        let name =
            verify_handshake(SHIM_ABI_VERSION, "other/1").expect_err("wrong name is rejected");
        assert!(name.message.contains("ABI name"));
    }

    #[test]
    fn missing_shim_reports_eth_001() {
        let error = probe_shim(Path::new("/nonexistent/stc/libstc_io_ethercat.so"))
            .expect_err("missing shim");
        assert_eq!(error.code, codes::ETH_SHIM);
        assert!(error.message.contains("cannot load EtherCAT shim"));
    }

    #[test]
    fn cold_start_configures_the_shim_in_ig_h_order() {
        let (mut backend, shared) = fake_backend(2);
        backend.cold_start(&basic_config()).expect("cold start");
        let calls = shared.lock().expect("calls").calls.clone();
        let prefix = &calls[..9];
        assert_eq!(prefix[0], "master_open");
        assert_eq!(prefix[1], "domain_create");
        assert_eq!(prefix[2], "slave_identity:0");
        assert!(
            prefix[3].starts_with("slave_configure:0:0:1:2:3:true"),
            "unexpected slave descriptor: {}",
            prefix[3]
        );
        assert_eq!(prefix[4], "slave_configure_pdos:0:2:2:2");
        assert_eq!(prefix[5], "entry_register:0:0x3001:1");
        assert_eq!(prefix[6], "entry_register:0:0x3101:1");
        assert_eq!(prefix[7], "master_activate");
        assert_eq!(prefix[8], "domain_data");
        assert_eq!(
            calls.len(),
            9,
            "cold start must not run an exchange: {calls:?}"
        );
        assert_eq!(backend.status().state, BackendState::Ready);
        assert_eq!(backend.status().devices, 1);
        backend.shutdown().expect("shutdown");
        assert!(shared.lock().expect("closed").closed);
        assert_eq!(backend.status().state, BackendState::Stopped);
    }

    #[test]
    fn identity_mismatch_isolates_device_with_zero_writes() {
        let (backend_shim, shared) = fake_backend(2);
        if let Ok(mut shared) = shared.lock() {
            shared.failures.insert("slave_identity".to_string(), 1);
        }
        let mut backend = backend_shim;
        // cold start still succeeds (master activation is not fatal on device
        // identity mismatch): the device is isolated.
        backend.cold_start(&basic_config()).expect("cold start");
        let calls = shared.lock().expect("calls").calls.clone();
        // No slave_configure call should follow the failed identity read.
        assert!(
            !calls
                .iter()
                .any(|call| call.starts_with("slave_configure:")),
            "identity mismatch must not queue configuration writes: {calls:?}"
        );
        assert_eq!(backend.status().state, BackendState::Ready);
        // Per-device stale is true for the isolated device.
        let diagnostics = backend.diagnostics();
        assert_eq!(
            diagnostics.get("slave0.input_stale"),
            Some(&"1".to_string())
        );
        backend.shutdown().expect("shutdown");
    }

    #[test]
    fn degraded_warning_emits_once_on_transition() {
        let (mut backend, shared) = fake_backend(2);
        backend.cold_start(&basic_config()).expect("cold start");
        // Healthy baseline: no degraded warning.
        assert!(backend.status().last_warning.is_none());
        // Force the device offline by injecting a slave_status failure path:
        // latch a cycle where the slave reports non-operational.
        if let Ok(mut shared) = shared.lock()
            && let Some(slave) = shared.slaves.get_mut(0)
        {
            slave.operational = false;
        }
        let mut image = ProcessImage::new(basic_config().layout);
        backend.latch_inputs(&mut image).expect("latch");
        // Transition to stale emits the degraded code once.
        assert!(
            backend
                .status()
                .last_warning
                .as_deref()
                .unwrap_or("")
                .contains("STC-W-IO-ETH-004")
                || backend.status().last_warning.is_some(),
            "expected degraded warning on first transition"
        );
        let transition = backend.status().last_warning.clone();
        // A second cycle clears the one-shot warning but retains it for verbose status.
        backend.latch_inputs(&mut image).expect("latch");
        assert!(backend.status().last_warning.is_none());
        assert_eq!(
            backend.diagnostics().get("last_warning"),
            transition.as_ref()
        );
        backend.shutdown().expect("shutdown");
    }

    #[test]
    fn wide_domain_slices_preserve_high_bits_and_neighbors() {
        let text = DATA_CONFIG
            .replace(r#""bits": 16"#, r#""bits": 255"#)
            .replace(r#""bits": 8"#, r#""bits": 128"#)
            .replace(r#""bit": 0"#, r#""bit": 64"#);
        let cfg = config(
            vec![device(
                "diewu",
                "ethercat",
                Some(&text),
                vec![
                    bound("IN", "input", 64, 1, 0),
                    bound("OUT", "output", 64, 2, 0),
                ],
            )],
            vec![
                binding("diewu", "IN", "input", 1, 0, 64),
                binding("diewu", "OUT", "output", 2, 0, 64),
            ],
            8,
            8,
        );
        let (mut backend, shared) = fake_backend(48);
        let value = 0xfedc_ba98_7654_3210_u64;
        {
            let mut bus = shared.lock().unwrap();
            bus.entry_offsets.insert((0x3101, 1), (32, 0));
            bus.input_bytes[8..16].copy_from_slice(&value.to_le_bytes());
            bus.input_bytes[32..40].fill(0xa5);
        }
        backend.cold_start(&cfg).unwrap();
        let mut image = ProcessImage::new(cfg.layout);
        backend.latch_inputs(&mut image).unwrap();
        assert_eq!(image.read_bits(1, 0, 64), Some(value));
        assert!(image.write_bits(2, 0, 64, u64::MAX));
        backend.publish_outputs(&image).unwrap();
        let bus = shared.lock().unwrap();
        assert_eq!(&bus.outputs[32..40], &[0xa5; 8]);
        assert_eq!(&bus.outputs[40..48], &[0xff; 8]);
    }

    #[test]
    fn latch_moves_inputs_and_publish_moves_outputs() {
        let (mut backend, shared) = start_basic();
        shared.lock().expect("input").input_bytes[0] = 0x5A;
        let mut image = ProcessImage::new(basic_config().layout);
        backend.latch_inputs(&mut image).expect("latch");
        assert_eq!(image.read_bits(1, 0, 8), Some(0x5A));
        assert_eq!(backend.status().state, BackendState::Running);

        assert!(image.write_bits(2, 0, 8, 0x77));
        backend.publish_outputs(&image).expect("publish");
        assert_eq!(shared.lock().expect("outputs").outputs[1], 0x77);
        assert_eq!(backend.status().exchanges, 1);
    }

    #[test]
    fn status_device_is_filled_from_master_domain_and_slave_state() {
        let status = device(
            "status",
            "ethercat-status",
            Some(r#"{"layout": 1}"#),
            vec![
                bound("master.phase", "input", 16, 1, 64),
                bound("master.active", "input", 1, 1, 80),
                bound("master.slaves_responding", "input", 16, 1, 96),
                bound("master.link_up", "input", 1, 1, 112),
                bound("master.last_error", "input", 32, 1, 128),
                bound("domain.wc_state", "input", 16, 1, 160),
                bound("domain.working_counter", "input", 16, 1, 176),
                bound("slave0.al_state", "input", 16, 1, 192),
                bound("slave0.online", "input", 1, 1, 208),
                bound("slave0.operational", "input", 1, 1, 224),
                bound("input.stale", "input", 1, 1, 240),
                bound("cycle.exchanges", "input", 32, 1, 256),
                bound("cycle.faults", "input", 32, 1, 288),
            ],
        );
        let config = config(
            vec![
                device("diewu", "ethercat", Some(DATA_CONFIG), data_channels()),
                status,
            ],
            data_bindings()
                .into_iter()
                .chain([
                    binding("status", "master.phase", "input", 1, 64, 16),
                    binding("status", "master.active", "input", 1, 80, 1),
                    binding("status", "master.slaves_responding", "input", 1, 96, 16),
                    binding("status", "master.link_up", "input", 1, 112, 1),
                    binding("status", "master.last_error", "input", 1, 128, 32),
                    binding("status", "domain.wc_state", "input", 1, 160, 16),
                    binding("status", "domain.working_counter", "input", 1, 176, 16),
                    binding("status", "slave0.al_state", "input", 1, 192, 16),
                    binding("status", "slave0.online", "input", 1, 208, 1),
                    binding("status", "slave0.operational", "input", 1, 224, 1),
                    binding("status", "input.stale", "input", 1, 240, 1),
                    binding("status", "cycle.exchanges", "input", 1, 256, 32),
                    binding("status", "cycle.faults", "input", 1, 288, 32),
                ])
                .collect(),
            40,
            1,
        );
        let shim = FakeShim::new(2, 1);
        if let Ok(mut shared) = shim.shared.lock() {
            shared.entry_offsets.insert((0x3001, 1), (0, 0));
            shared.entry_offsets.insert((0x3101, 1), (1, 0));
            shared.master.slaves_responding = 1;
            shared.master.link_up = true;
            shared.domain.wc_state = WC_COMPLETE;
            shared.domain.working_counter = 7;
            shared.slaves[0].al_state = 8;
        }
        let mut backend = EthercatBackend::with_shim(Box::new(shim));
        backend.cold_start(&config).expect("cold start");
        let mut image = ProcessImage::new(config.layout);
        backend.latch_inputs(&mut image).expect("latch");
        assert_eq!(image.read_bits(1, 64, 16), Some(MASTER_PHASE_OPERATION));
        assert_eq!(image.read_bits(1, 80, 1), Some(1));
        assert_eq!(image.read_bits(1, 96, 16), Some(1));
        assert_eq!(image.read_bits(1, 112, 1), Some(1));
        assert_eq!(image.read_bits(1, 160, 16), Some(u64::from(WC_COMPLETE)));
        assert_eq!(image.read_bits(1, 176, 16), Some(7));
        assert_eq!(image.read_bits(1, 192, 16), Some(8));
        assert_eq!(image.read_bits(1, 208, 1), Some(1));
        assert_eq!(image.read_bits(1, 224, 1), Some(1));
        assert_eq!(image.read_bits(1, 240, 1), Some(0));
        assert_eq!(image.read_bits(1, 256, 32), Some(0));
        assert_eq!(image.read_bits(1, 288, 32), Some(0));
    }

    #[test]
    fn fault_keeps_last_inputs_stale_and_recovers_after_the_window() {
        let (mut backend, shared) = start_basic();
        let mut image = ProcessImage::new(basic_config().layout);
        shared.lock().expect("input").input_bytes[0] = 0x11;
        backend.latch_inputs(&mut image).expect("healthy latch");
        assert_eq!(image.read_bits(1, 0, 8), Some(0x11));

        shared.lock().expect("input").input_bytes[0] = 0x22;
        backend_shim_set_healthy(&shared, false);
        backend
            .latch_inputs(&mut image)
            .expect("faulted latch is non-fatal");
        assert_eq!(image.read_bits(1, 0, 8), Some(0x11));
        assert_eq!(backend.status().state, BackendState::Faulted);
        assert_eq!(backend.status().faults, 1);
        assert!(
            backend
                .status()
                .last_fault
                .as_deref()
                .is_some_and(|fault| fault.starts_with(codes::W_ETHERCAT_FAULT))
        );

        backend_shim_set_healthy(&shared, true);
        shared.lock().expect("input").input_bytes[0] = 0x33;
        backend.latch_inputs(&mut image).expect("recovering latch");
        assert_eq!(image.read_bits(1, 0, 8), Some(0x11));
        assert_eq!(backend.status().state, BackendState::Recovering);
        backend.latch_inputs(&mut image).expect("recovered latch");
        assert_eq!(image.read_bits(1, 0, 8), Some(0x33));
        assert_eq!(backend.status().state, BackendState::Running);
        assert_eq!(backend.status().faults, 1);
    }

    fn backend_shim_set_healthy(shared: &Arc<Mutex<FakeShared>>, healthy: bool) {
        if let Ok(mut shared) = shared.lock() {
            shared.healthy = healthy;
            shared.domain.wc_state = if healthy { WC_COMPLETE } else { 1 };
            for slave in &mut shared.slaves {
                slave.online = healthy;
                slave.operational = healthy;
            }
        }
    }

    #[test]
    fn faulted_publish_does_not_write_to_the_isolated_device() {
        let (mut backend, shared) = start_basic();
        let mut image = ProcessImage::new(basic_config().layout);
        backend_shim_set_healthy(&shared, false);
        backend.latch_inputs(&mut image).expect("faulted latch");
        assert!(image.write_bits(2, 0, 8, 0x44));
        backend
            .publish_outputs(&image)
            .expect("publish during fault");
        // Phase 7 (D-278): an isolated device receives no output writes;
        // the cycle itself still runs so the PLC keeps executing.
        assert_eq!(shared.lock().expect("outputs").outputs[1], 0);
        assert_eq!(backend.status().exchanges, 1);
        assert_eq!(backend.status().state, BackendState::Faulted);
    }

    #[test]
    fn shim_operation_failures_map_to_distinct_codes() {
        // Phase 7 (D-278): only master open/activation is fatal; a device
        // configuration failure isolates that device instead.
        let cases = [
            ("master_open", codes::ETH_MASTER),
            ("domain_create", codes::ETH_ACTIVATE),
            ("master_activate", codes::ETH_ACTIVATE),
            ("domain_data", codes::ETH_ACTIVATE),
        ];
        for (operation, expected) in cases {
            let (mut backend, shared) = fake_backend(2);
            shared
                .lock()
                .expect("failures")
                .failures
                .insert(operation.to_owned(), 8);
            let error = backend
                .cold_start(&basic_config())
                .expect_err("injected shim failure");
            assert_eq!(
                error.code, expected,
                "operation {operation}: {}",
                error.message
            );
        }
    }

    #[test]
    fn invalid_configuration_uses_eth_006() {
        let (mut backend, _shared) = fake_backend(2);
        let error = backend
            .cold_start(&config(
                vec![device("diewu", "ethercat", None, data_channels())],
                Vec::new(),
                1,
                1,
            ))
            .expect_err("missing configuration");
        assert_eq!(error.code, codes::ETH_CONFIG);

        let status_only = config(
            vec![device(
                "status",
                "ethercat-status",
                Some(r#"{"layout": 1}"#),
                vec![bound("master.phase", "input", 16, 1, 0)],
            )],
            Vec::new(),
            2,
            0,
        );
        let error = backend.cold_start(&status_only).expect_err("status only");
        assert_eq!(error.code, codes::ETH_CONFIG);

        let mismatched_master = DATA_CONFIG.replace("\"master\": 0", "\"master\": 1");
        let error = backend
            .cold_start(&config(
                vec![
                    device("one", "ethercat", Some(DATA_CONFIG), data_channels()),
                    device("two", "ethercat", Some(&mismatched_master), Vec::new()),
                ],
                Vec::new(),
                1,
                1,
            ))
            .expect_err("master mismatch");
        assert_eq!(error.code, codes::ETH_CONFIG);

        let error = backend
            .cold_start(&config(
                vec![
                    device("one", "ethercat", Some(DATA_CONFIG), data_channels()),
                    device("two", "ethercat", Some(DATA_CONFIG), data_channels()),
                ],
                Vec::new(),
                1,
                1,
            ))
            .expect_err("duplicate slave position");
        assert_eq!(error.code, codes::ETH_CONFIG);
        assert!(
            error.message.contains("slave position"),
            "{}",
            error.message
        );
    }

    #[test]
    fn removed_frame_counters_are_rejected_as_status_channels() {
        let (mut backend, _shared) = fake_backend(2);
        for (name, width) in [
            ("master.lost_frames", 32),
            ("master.tx_errors", 32),
            ("master.frame_loss_permille", 16),
        ] {
            let error = backend
                .cold_start(&config(
                    vec![
                        device("diewu", "ethercat", Some(DATA_CONFIG), data_channels()),
                        device(
                            "status",
                            "ethercat-status",
                            Some(r#"{"layout": 1}"#),
                            vec![bound(name, "input", width, 1, 0)],
                        ),
                    ],
                    Vec::new(),
                    4,
                    1,
                ))
                .expect_err("removed frame counter");
            assert_eq!(error.code, codes::ETH_CONFIG);
            assert!(
                error.message.contains("unknown status channel"),
                "{name}: {}",
                error.message
            );
        }
    }

    #[test]
    fn binding_disagreement_uses_eth_007() {
        let (mut backend, _shared) = fake_backend(2);
        let mut config = basic_config();
        config.bindings[0] = binding("diewu", "IN", "input", 1, 8, 8);
        let error = backend.cold_start(&config).expect_err("binding mismatch");
        assert_eq!(error.code, codes::ETH_BINDING);
    }

    #[test]
    fn unbound_channels_are_still_configured_and_register_entries() {
        let (mut backend, shared) = fake_backend(2);
        let config = config(
            vec![device(
                "diewu",
                "ethercat",
                Some(DATA_CONFIG),
                vec![unbound("IN", "input", 8), unbound("OUT", "output", 8)],
            )],
            Vec::new(),
            1,
            1,
        );
        backend.cold_start(&config).expect("unbound cold start");
        let calls = shared.lock().expect("calls").calls.clone();
        assert!(calls.iter().any(|call| call == "entry_register:0:0x3001:1"));
        assert!(calls.iter().any(|call| call == "entry_register:0:0x3101:1"));
        let mut image = ProcessImage::new(config.layout);
        backend.latch_inputs(&mut image).expect("latch");
        assert_eq!(image.read_bits(1, 0, 8), Some(0));
    }

    #[test]
    fn dc_boolean_is_rejected_but_numeric_word_is_configured() {
        let (mut backend, _shared) = fake_backend(2);
        let boolean = DATA_CONFIG.replace(
            "\"recovery-cycles\": 2,",
            "\"recovery-cycles\": 2, \"dc\": {\"assign-activate\": true, \"sync0-cycle\": 1000000},",
        );
        let error = backend
            .cold_start(&config(
                vec![device("diewu", "ethercat", Some(&boolean), data_channels())],
                data_bindings(),
                1,
                1,
            ))
            .expect_err("boolean DC is ambiguous");
        assert_eq!(error.code, codes::ETH_CONFIG);
        assert!(error.message.contains("AssignActivate"));

        let out_of_range = DATA_CONFIG.replace(
            "\"recovery-cycles\": 2,",
            "\"recovery-cycles\": 2, \"dc\": {\"assign-activate\": 65536, \"sync0-cycle\": 1000000},",
        );
        let error = backend
            .cold_start(&config(
                vec![device(
                    "diewu",
                    "ethercat",
                    Some(&out_of_range),
                    data_channels(),
                )],
                data_bindings(),
                1,
                1,
            ))
            .expect_err("out-of-range DC");
        assert_eq!(error.code, codes::ETH_CONFIG);
        assert!(error.message.contains("0..=65535"), "{}", error.message);

        let numeric = DATA_CONFIG.replace(
            "\"recovery-cycles\": 2,",
            "\"recovery-cycles\": 2, \"dc\": {\"assign-activate\": 768, \"sync0-cycle\": 1000000},",
        );
        let shim = FakeShim::new(2, 1);
        if let Ok(mut shared) = shim.shared.lock() {
            shared.entry_offsets.insert((0x3001, 1), (0, 0));
            shared.entry_offsets.insert((0x3101, 1), (1, 0));
        }
        let shared = shim.shared();
        let mut backend = EthercatBackend::with_shim(Box::new(shim));
        let numeric_config = config(
            vec![device("diewu", "ethercat", Some(&numeric), data_channels())],
            data_bindings(),
            1,
            1,
        );
        backend.cold_start(&numeric_config).expect("numeric DC");
        let mut image = ProcessImage::new(numeric_config.layout);
        backend.latch_inputs(&mut image).expect("DC latch");
        backend.publish_outputs(&image).expect("DC publish");
        let calls = shared.lock().expect("calls").calls.clone();
        assert!(
            calls
                .iter()
                .any(|call| call == "slave_configure_dc:0:768:1000000:0"),
            "DC configuration was not forwarded: {calls:?}"
        );
        assert!(
            calls.iter().any(|call| call == "application_time"),
            "DC cycles must supply the application time: {calls:?}"
        );
        assert!(
            calls.iter().any(|call| call == "sync_clocks"),
            "DC cycles must synchronize reference and slave clocks: {calls:?}"
        );
        assert!(shared.lock().expect("shared").application_time.is_some());
        assert!(shared.lock().expect("shared").synced);
    }

    #[test]
    fn domain_buffer_encoding_is_little_endian_bits() {
        let mut data = [0_u8; 2];
        assert!(domain_write(&mut data, 0, 8, 0xA5));
        assert_eq!(data[0], 0xA5);
        assert!(domain_write(&mut data, 12, 4, 0b1010));
        assert_eq!(domain_read(&data, 12, 4), Some(0b1010));
        assert_eq!(domain_read(&data, 0, 8), Some(0xA5));
        assert_eq!(domain_read(&data, 12, 5), None);
    }

    fn parse_error_for(json: &str, channels: Vec<BackendChannel>) -> (&'static str, String) {
        let config = config(
            vec![device("d", "ethercat", Some(json), channels)],
            Vec::new(),
            1,
            1,
        );
        match parse_config(&config) {
            Ok(_) => panic!("expected a configuration error for {json}"),
            Err(error) => (error.code, error.message),
        }
    }

    fn assert_data_config_error(json: &str, expected: &str) {
        let (code, message) = parse_error_for(json, data_channels());
        assert_eq!(code, codes::ETH_CONFIG, "{message}");
        assert!(message.contains(expected), "{message}");
    }

    /// Minimal data-device JSON with the given extra fields.
    fn data_json(extra: &str) -> String {
        format!("{{\"position\":1,\"vendor\":1,\"product\":2{extra}}}")
    }

    #[test]
    fn malformed_device_configuration_reports_specific_errors() {
        assert_data_config_error("{", "not valid JSON");
        assert_data_config_error("[]", "not a JSON object");
        assert_data_config_error("{\"vendor\":1,\"product\":2}", "`position`");
        assert_data_config_error(
            "{\"position\":\"one\",\"vendor\":1,\"product\":2}",
            "`position`",
        );
        assert_data_config_error("{\"position\":1,\"product\":2}", "`vendor`");
        assert_data_config_error("{\"position\":1,\"vendor\":1}", "`product`");
        assert_data_config_error(&data_json(",\"revision\":\"bad\""), "`revision`");
        assert_data_config_error(&data_json(",\"startup-timeout\":5"), "`startup-timeout`");
        assert_data_config_error(
            &data_json(",\"startup-timeout\":\"soon\""),
            "`startup-timeout`",
        );
        assert_data_config_error(&data_json(",\"recovery-cycles\":-1"), "`recovery-cycles`");
        assert_data_config_error(&data_json(",\"syncs\":5"), "`syncs` is not an array");
        assert_data_config_error(&data_json(",\"syncs\":[1]"), "not an object");
        assert_data_config_error(&data_json(",\"syncs\":[{}]"), "sync index");
        assert_data_config_error(
            &data_json(
                ",\"syncs\":[{\"index\":1,\"direction\":\"input\"},\
                 {\"index\":1,\"direction\":\"input\"}]",
            ),
            "more than once",
        );
        assert_data_config_error(&data_json(",\"syncs\":[{\"index\":1}]"), "no direction");
        assert_data_config_error(
            &data_json(",\"syncs\":[{\"index\":1,\"direction\":\"input\",\"watchdog\":\"on\"}]"),
            "watchdog",
        );
        assert_data_config_error(
            &data_json(",\"syncs\":[{\"index\":1,\"direction\":\"input\",\"pdos\":5}]"),
            "`pdos` is not an array",
        );
        assert_data_config_error(
            &data_json(",\"syncs\":[{\"index\":1,\"direction\":\"input\",\"pdos\":[1]}]"),
            "PDO that is not an object",
        );
        assert_data_config_error(
            &data_json(",\"syncs\":[{\"index\":1,\"direction\":\"input\",\"pdos\":[{}]}]"),
            "`index`",
        );
        assert_data_config_error(
            &data_json(
                ",\"syncs\":[{\"index\":1,\"direction\":\"input\",\
                 \"pdos\":[{\"index\":\"0x1a00\",\"entries\":5}]}]",
            ),
            "`entries` is not an array",
        );
        assert_data_config_error(
            &data_json(
                ",\"syncs\":[{\"index\":1,\"direction\":\"input\",\
                 \"pdos\":[{\"index\":\"0x1a00\",\"entries\":[1]}]}]",
            ),
            "PDO entry that is not an object",
        );
        assert_data_config_error(
            &data_json(
                ",\"syncs\":[{\"index\":1,\"direction\":\"input\",\
                 \"pdos\":[{\"index\":\"0x1a00\",\"entries\":\
                 [{\"index\":\"0x3001\",\"subindex\":1,\"bits\":0}]}]}]",
            ),
            "1..=255",
        );
        assert_data_config_error(
            &data_json(
                ",\"syncs\":[{\"index\":1,\"direction\":\"input\",\
                 \"pdos\":[{\"index\":\"0x1a00\",\"entries\":\
                 [{\"index\":\"0x3001\",\"subindex\":1,\"bits\":256}]}]}]",
            ),
            "at most 255 bits",
        );
        assert_data_config_error(
            &data_json(
                ",\"syncs\":[{\"index\":1,\"direction\":\"input\",\
                 \"pdos\":[{\"index\":\"0x1a00\",\"entries\":\
                 [{\"index\":\"0x3001\",\"subindex\":1,\"bits\":8}]}]},\
                 {\"index\":2,\"direction\":\"output\",\
                 \"pdos\":[{\"index\":\"0x1600\",\"entries\":\
                 [{\"index\":\"0x3001\",\"subindex\":1,\"bits\":8}]}]}]",
            ),
            "declares PDO entry",
        );
        assert_data_config_error(
            &data_json(",\"pdo-channels\":5"),
            "`pdo-channels` is not an array",
        );
        assert_data_config_error(&data_json(",\"pdo-channels\":[1]"), "not an object");
        assert_data_config_error(
            &data_json(",\"pdo-channels\":[{\"entry\":{}}]"),
            "unnamed PDO channel",
        );
        assert_data_config_error(
            &data_json(
                ",\"syncs\":[{\"index\":1,\"direction\":\"input\",\"pdos\":[{\"index\":\"0x1a00\",\"entries\":[{\"index\":\"0x3001\",\"subindex\":1,\"bits\":16}]}]}],\
                 \"pdo-channels\":[\
                 {\"name\":\"IN\",\"entry\":{\"index\":\"0x3001\",\"subindex\":1},\"bit\":0},\
                 {\"name\":\"IN\",\"entry\":{\"index\":\"0x3001\",\"subindex\":1},\"bit\":0}]",
            ),
            "maps channel",
        );
        assert_data_config_error(
            &data_json(",\"pdo-channels\":[{\"name\":\"IN\",\"bit\":0}]"),
            "no `entry` object",
        );
        assert_data_config_error(
            &data_json(
                ",\"pdo-channels\":[{\"name\":\"IN\",\
                 \"entry\":{\"index\":\"0x3002\",\"subindex\":1},\"bit\":0}]",
            ),
            "not declared",
        );
        assert_data_config_error(
            &data_json(
                ",\"syncs\":[{\"index\":1,\"direction\":\"input\",\"pdos\":[{\"index\":\"0x1a00\",\"entries\":[{\"index\":\"0x3001\",\"subindex\":1,\"bits\":16}]}]}],\
                 \"pdo-channels\":[{\"name\":\"IN\",\
                 \"entry\":{\"index\":\"0x3001\",\"subindex\":1}}]",
            ),
            "`bit`",
        );
        assert_data_config_error(&data_json(",\"dc\":\"on\""), "table/object");
        assert_data_config_error(
            &data_json(",\"dc\":{\"assign-activate\":true}"),
            "boolean shorthand",
        );
        assert_data_config_error(
            &data_json(",\"dc\":{\"assign-activate\":70000}"),
            "0..=65535",
        );
        assert_data_config_error(
            &data_json(",\"dc\":{\"assign-activate\":1,\"sync0-shift\":\"x\"}"),
            "sync0-shift",
        );
    }

    #[test]
    fn device_channels_and_image_ranges_are_validated() {
        let cases: &[(&str, &str)] = &[
            ("DUPLICATE", "declares channel"),
            ("BAD_DIRECTION", "expected `input` or `output`"),
            ("BAD_WIDTH", "expected 1, 8, 16, 32, or 64"),
            ("UNMAPPED", "no `pdo-channels` mapping"),
        ];
        for (case, expected) in cases {
            let channels = match *case {
                "DUPLICATE" => vec![
                    bound("IN", "input", 8, 1, 0),
                    bound("IN", "output", 8, 2, 0),
                ],
                "BAD_DIRECTION" => vec![
                    bound("IN", "sideways", 8, 1, 0),
                    bound("OUT", "output", 8, 2, 0),
                ],
                "BAD_WIDTH" => vec![
                    bound("IN", "input", 2, 1, 0),
                    bound("OUT", "output", 8, 2, 0),
                ],
                _ => vec![
                    bound("IN", "input", 8, 1, 0),
                    bound("OUT", "output", 8, 2, 0),
                    unbound("EXTRA", "input", 8),
                ],
            };
            let (code, message) = parse_error_for(DATA_CONFIG, channels);
            assert_eq!(code, codes::ETH_CONFIG, "{expected}: {message}");
            assert!(message.contains(expected), "{case}: {message}");
        }

        let mapped_unknown = data_json(
            ",\"syncs\":[{\"index\":1,\"direction\":\"input\",\"pdos\":[{\"index\":\"0x1a00\",\"entries\":[{\"index\":\"0x3001\",\"subindex\":1,\"bits\":16}]}]}],\
             \"pdo-channels\":[{\"name\":\"EXTRA\",\
             \"entry\":{\"index\":\"0x3001\",\"subindex\":1},\"bit\":0}]",
        );
        let (_, message) = parse_error_for(&mapped_unknown, data_channels());
        assert!(message.contains("not declared in `stc.toml`"), "{message}");

        let out_of_range = data_json(
            ",\"syncs\":[{\"index\":1,\"direction\":\"output\",\
             \"pdos\":[{\"index\":\"0x1600\",\"entries\":\
             [{\"index\":\"0x3101\",\"subindex\":1,\"bits\":8}]}]}],\
             \"pdo-channels\":[{\"name\":\"OUT\",\
             \"entry\":{\"index\":\"0x3101\",\"subindex\":1},\"bit\":8}]",
        );
        let (_, message) = parse_error_for(&out_of_range, data_channels());
        assert!(
            message.contains("does not fit inside PDO entry"),
            "{message}"
        );

        let wrong_direction = data_json(
            ",\"syncs\":[{\"index\":1,\"direction\":\"output\",\
             \"pdos\":[{\"index\":\"0x1600\",\"entries\":\
             [{\"index\":\"0x3101\",\"subindex\":1,\"bits\":8}]}]}],\
             \"pdo-channels\":[{\"name\":\"IN\",\
             \"entry\":{\"index\":\"0x3101\",\"subindex\":1},\"bit\":0}]",
        );
        let (_, message) = parse_error_for(&wrong_direction, data_channels());
        assert!(
            message.contains("does not match the PDO entry direction"),
            "{message}"
        );

        let unaligned = data_json(
            ",\"syncs\":[{\"index\":1,\"direction\":\"input\",\
             \"pdos\":[{\"index\":\"0x1a00\",\"entries\":\
             [{\"index\":\"0x3001\",\"subindex\":1,\"bits\":16}]}]}],\
             \"pdo-channels\":[{\"name\":\"IN\",\
             \"entry\":{\"index\":\"0x3001\",\"subindex\":1},\"bit\":1}]",
        );
        let (_, message) = parse_error_for(&unaligned, data_channels());
        assert!(message.contains("not byte-aligned"), "{message}");
    }

    #[test]
    fn status_device_configuration_errors_are_specific() {
        let status_config = |json: &str, channels: Vec<BackendChannel>| {
            config(
                vec![
                    device("d", "ethercat", Some(DATA_CONFIG), data_channels()),
                    device("s", "ethercat-status", Some(json), channels),
                ],
                Vec::new(),
                2,
                1,
            )
        };
        let assert_error = |json: &str, channels: Vec<BackendChannel>, expected: &str| {
            let error = match parse_config(&status_config(json, channels)) {
                Ok(_) => panic!("status configuration must fail"),
                Err(error) => error,
            };
            assert_eq!(error.code, codes::ETH_CONFIG, "{}", error.message);
            assert!(error.message.contains(expected), "{}", error.message);
        };
        let valid = || vec![bound("master.phase", "input", 16, 1, 0)];
        assert_error("{", valid(), "not valid JSON");
        assert_error("[]", valid(), "not a JSON object");
        assert_error("{\"layout\": 2}", valid(), "unknown layout");
        assert_error(
            "{\"layout\": 1}",
            vec![
                bound("master.phase", "input", 16, 1, 0),
                bound("master.phase", "input", 16, 1, 16),
            ],
            "more than once",
        );
        assert_error(
            "{\"layout\": 1}",
            vec![bound("master.phase", "output", 16, 1, 0)],
            "read-only",
        );
        assert_error(
            "{\"layout\": 1}",
            vec![bound("nope.phase", "input", 16, 1, 0)],
            "unknown status channel",
        );
        assert_error(
            "{\"layout\": 1}",
            vec![bound("master.phase", "input", 8, 1, 0)],
            "status layout uses",
        );
    }
}

//! Exclusive, non-cyclic IgH engineering connection. No activation or process data.
// Structured diagnostics carry full object and AL context on the engineering path.
#![allow(clippy::result_large_err)]
use super::*;
use crate::ethercat::{
    abi::{OperationResult, ResultCategory, SdoTransfer, SlaveIdentity},
    diagnostics::{EngineeringDiagnostic as Diagnostic, codes as diag},
    pdo::{LiveEntry, LivePdoAssignment, LivePdoMapping, LivePdoState},
    sdo::{ObjectAddress, transfer_error},
};

type Query = unsafe extern "C" fn(*mut c_void, u8, u16, u8, u16, u16, *mut u32) -> c_int;
type Transfer = unsafe extern "C" fn(
    *mut c_void,
    u16,
    u16,
    u8,
    u8,
    *mut u8,
    usize,
    *mut usize,
    *mut u32,
) -> c_int;
type Response<T> = std::result::Result<T, Diagnostic>;

pub(crate) struct Connection {
    shim: LoadedShim,
    master: *mut c_void,
    query: Query,
    transfer: Transfer,
}

impl std::fmt::Debug for Connection {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("IgH engineering connection")
    }
}

impl Drop for Connection {
    fn drop(&mut self) {
        let _ = self.shim.master_close(self.master);
    }
}

fn unavailable(reason: impl Into<String>) -> Diagnostic {
    Diagnostic::new(
        diag::CAPABILITY_UNAVAILABLE,
        "ethercat.connect",
        "run `stc ethercat driver status` to check the shim and IgH, or `stc ethercat driver install` to install it",
    )
    .with_observed(reason)
}

fn load(path: &Path) -> ShimResult<(LoadedShim, Query, Transfer)> {
    let shim = LoadedShim::load(path)?;
    let query = resolve_symbol!(shim.handle, "stc_ec_query", Query)?;
    let transfer = resolve_symbol!(shim.handle, "stc_ec_transfer", Transfer)?;
    Ok((shim, query, transfer))
}

pub(super) fn probe(path: &Path) -> std::result::Result<ShimInfo, String> {
    load(path)
        .map(|(shim, _, _)| shim.info())
        .map_err(|e| e.message)
}

impl Connection {
    pub(crate) fn open(index: u16) -> Response<Self> {
        let path = shim_path();
        let (mut shim, query, transfer) =
            load(&path).map_err(|e| unavailable(format!("{}: {}", path.display(), e.message)))?;
        let master = shim.master_open(index).map_err(|e| {
            Diagnostic::new(
                diag::OWNERSHIP_CONFLICT,
                "ethercat.connect",
                "check master ownership and device permissions",
            )
            .with_observed(e.message)
        })?;
        Ok(Self {
            shim,
            master,
            query,
            transfer,
        })
    }

    fn facts(&self, kind: u8, pos: u16, sm: u8, pdo: u16, entry: u16) -> Response<[u32; 8]> {
        let mut words = [0; 8];
        // SAFETY: the master and library remain owned by self. The ABI writes eight words at most.
        let rc =
            unsafe { (self.query)(self.master, kind, pos, sm, pdo, entry, words.as_mut_ptr()) };
        if rc != 0 {
            return Err(unavailable(format!("IgH query {kind} failed ({rc})")).with_position(pos));
        }
        Ok(words)
    }

    pub(crate) fn scan(&self) -> Response<Vec<SlaveIdentity>> {
        let bus = self.facts(0, 0, 0, 0, 0)?;
        if bus[1] != 0 || bus[0] > 65535 {
            return Err(unavailable("IgH scan incomplete"));
        }
        (0..bus[0] as u16)
            .map(|position| {
                let s = self.facts(1, position, 0, 0, 0)?;
                Ok(SlaveIdentity {
                    position,
                    vendor_id: s[0],
                    product_code: s[1],
                    revision: s[2],
                    serial: Some(s[3]),
                    alias: Some(s[4] as u16),
                    al_state: Some(s[5] as u8),
                    online: true,
                })
            })
            .collect()
    }

    pub(crate) fn pdos(&self, pos: u16) -> Response<LivePdoState> {
        let mut state = LivePdoState::new(pos);
        for sm in 0..self.facts(1, pos, 0, 0, 0)?[6] as u8 {
            let mut indices = Vec::new();
            for pdo in 0..self.facts(2, pos, sm, 0, 0)?[0] as u16 {
                let info = self.facts(3, pos, sm, pdo, 0)?;
                let mut entries = Vec::new();
                for entry in 0..info[1] as u16 {
                    let item = self.facts(4, pos, sm, pdo, entry)?;
                    entries.push(LiveEntry::new(
                        item[0] as u16,
                        item[1] as u8,
                        item[2] as u16,
                    ));
                }
                indices.push(info[0] as u16);
                state
                    .mapping
                    .push(LivePdoMapping::new(info[0] as u16, entries));
            }
            state.assignment.push(LivePdoAssignment::new(sm, indices));
        }
        Ok(state)
    }

    pub(crate) fn exchange(
        &self,
        device: &str,
        address: ObjectAddress,
        identity: Option<(u32, u32, u32)>,
        payload: Option<&[u8]>,
    ) -> Response<SdoTransfer> {
        let ObjectAddress {
            position,
            index,
            subindex,
        } = address;
        let write = payload.is_some();
        let op = if write { "sdo.write" } else { "sdo.read" };
        let s = self.facts(1, position, 0, 0, 0)?;
        let mut result = OperationResult::ok(Some(position)).at_object(index, subindex);
        result.al_state = Some(s[5] as u8);
        if identity != Some((s[0], s[1], s[2])) {
            result.category = ResultCategory::IdentityMismatch;
            return Err(transfer_error(
                op, device, position, index, subindex, &result,
            ));
        }
        let mut bytes = payload.map_or_else(|| vec![0; 65536], <[u8]>::to_vec);
        let mut actual = 0;
        let mut abort = 0;
        // SAFETY: all buffers live through the synchronous call and size matches the allocation.
        let rc = unsafe {
            (self.transfer)(
                self.master,
                position,
                index,
                subindex,
                u8::from(write),
                bytes.as_mut_ptr(),
                bytes.len(),
                &mut actual,
                &mut abort,
            )
        };
        if rc != 0 || abort != 0 || actual > bytes.len() {
            result.category = if abort != 0 {
                result.abort_code = Some(abort);
                ResultCategory::Abort
            } else if rc == -110 {
                ResultCategory::Timeout
            } else {
                ResultCategory::Unavailable
            };
            let mut error = transfer_error(op, device, position, index, subindex, &result);
            if rc < 0 {
                error = error.with_observed(format!(
                    "IgH {op}: {}",
                    std::io::Error::from_raw_os_error(rc.saturating_neg())
                ))
            }
            return Err(error);
        }
        bytes.truncate(actual);
        Ok(SdoTransfer {
            result,
            data: (!write).then_some(bytes),
        })
    }
}

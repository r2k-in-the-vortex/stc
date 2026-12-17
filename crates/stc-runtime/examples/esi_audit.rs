//! Offline audit of a user-supplied XML library. See USER-GUIDE.md.
use stc_runtime::ethercat::{
    api::EngineeringService as Service,
    authoring::{Edit, Product},
    config::EngineeringConfiguration as Config,
    projection::ProfileProjection,
};
use std::{
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
};

fn collect(dir: &Path, files: &mut Vec<PathBuf>) -> io::Result<()> {
    for e in fs::read_dir(dir)? {
        let e = e?;
        let ty = e.file_type()?;
        if ty.is_dir() {
            collect(&e.path(), files)?
        } else if ty.is_file()
            && e.path()
                .extension()
                .is_some_and(|s| s.eq_ignore_ascii_case("xml"))
        {
            files.push(e.path())
        }
    }
    Ok(())
}
fn csv(s: &str) -> String {
    format!("\"{}\"", s.replace('"', "\"\"").replace(['\n', '\r'], " "))
}

fn trial(
    svc: &Service,
    d: &stc_runtime::ethercat::esi::model::DeviceDescription,
) -> Result<usize, (&'static str, String)> {
    let id = d.identity();
    let (edit, objects) = if d.invisible {
        (
            Edit::AddInvisible(
                "dev".into(),
                d.vendor_id,
                d.type_name.clone(),
                Some(d.revision),
            ),
            0,
        )
    } else {
        let dict = svc
            .object_dictionary(0, Some(id), None)
            .map_err(|e| ("dictionary", e.message()))?;
        let product = Product {
            vendor: id.0,
            product: id.1,
            revision: Some(id.2),
            pdos: Vec::new(),
        };
        (Edit::Add("dev".into(), product), dict.objects.len())
    };
    let draft = svc
        .edit_configuration(&Config::new(0), &edit)
        .map_err(|e| ("add", e.message()))?;
    let parsed = Config::parse(&draft.to_text()).map_err(|e| ("reload", e.message()))?;
    let report = svc.validate_configuration(&parsed, &Default::default(), 1_000_000);
    if let Some(e) = report.diagnostics.first() {
        return Err(("validate", e.message()));
    }
    let profile =
        ProfileProjection::from_configuration(&parsed).map_err(|e| ("project", e.message()))?;
    if d.invisible
        && (parsed.invisible.len() != 1
            || !profile.devices.is_empty()
            || !parsed.topology().devices.is_empty())
    {
        return Err(("project", "invalid physical-only projection".into()));
    }
    let _ = profile.to_text();
    Ok(objects)
}
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args_os().skip(1);
    let root = PathBuf::from(args.next().ok_or("usage: esi_audit DIRECTORY [--strict]")?);
    let strict = match args.next() {
        None => false,
        Some(v) if v == "--strict" => true,
        _ => return Err("expected --strict".into()),
    };
    if args.next().is_some() {
        return Err("too many arguments".into());
    }
    let mut files = Vec::new();
    collect(&root, &mut files)?;
    files.sort();
    let mut out = io::BufWriter::new(io::stdout().lock());
    writeln!(
        out,
        "file,ordinal,device,vendor,product,revision,stage,objects,diagnostic"
    )?;
    let (mut pass, mut failed, mut rejected, mut companions) = (0, 0, 0, 0);
    for file in &files {
        let name = csv(&file.strip_prefix(&root)?.to_string_lossy());
        let service = Service::open(file).map_err(|e| e.message())?;
        let lib = service.library().ok_or("missing library")?;
        let Some(doc) = lib.documents().first() else {
            let msg = service
                .problems()
                .first()
                .ok_or("missing diagnostic")?
                .message();
            let stage = if ["EtherCATModule", "EtherCATDict", "EtherCATDiag"]
                .iter()
                .any(|tag| msg.contains(&format!("document root `{tag}`")))
            {
                companions += 1;
                "companion"
            } else {
                rejected += 1;
                "file"
            };
            writeln!(out, "{name},,,,,,{stage},,{}", csv(&msg))?;
            continue;
        };
        if doc.devices.is_empty() && doc.rejected.is_empty() {
            writeln!(out, "{name},,,,,,empty,,")?;
        }
        let mut good = doc.devices.iter();
        let mut errors = doc.rejected.iter().peekable();
        for ordinal in 0..doc.devices.len() + doc.rejected.len() {
            if let Some((_, e)) = errors.next_if(|(i, _)| *i == ordinal) {
                failed += 1;
                writeln!(
                    out,
                    "{name},{ordinal},{},,,,import,,{}",
                    csv(e.device.as_deref().unwrap_or("")),
                    csv(&e.message())
                )?;
                continue;
            }
            let d = good.next().ok_or("invalid device order")?;
            let id = d.identity();
            if d.invisible {
                write!(
                    out,
                    "{name},{ordinal},{},0x{:08x},,,",
                    csv(&d.type_name),
                    d.vendor_id
                )?;
            } else {
                write!(
                    out,
                    "{name},{ordinal},{},0x{:08x},0x{:08x},0x{:08x},",
                    csv(&d.type_name),
                    id.0,
                    id.1,
                    id.2
                )?;
            }
            match trial(&service, d) {
                Ok(n) => {
                    pass += 1;
                    writeln!(out, "pass,{n},")?
                }
                Err((stage, msg)) => {
                    failed += 1;
                    writeln!(out, "{stage},,{}", csv(&msg))?
                }
            }
        }
        out.flush()?;
    }
    out.flush()?;
    eprintln!(
        "{} files, {companions} companions, {rejected} file errors, {pass} devices passed, {failed} failed",
        files.len()
    );
    if pass + failed == 0 {
        return Err("no device declarations audited".into());
    }
    if strict && failed + rejected > 0 {
        return Err("compatibility failures".into());
    }
    Ok(())
}

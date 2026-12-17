//! Per-user shim installation. Does not open an EtherCAT master.
use stc_runtime::io_ethercat::{self, SHIM_ENV, SHIM_LIBRARY, probe_engineering_shim};
use std::fs;
use std::path::Path;

const SOURCE: &str = include_str!("../../../../tools/ethercat/stc_ec_shim.c");
const HEADER: &str = include_str!("../../../../tools/ethercat/stc_ec_shim.h");

fn build(dir: &Path, out: &Path) -> Result<(), String> {
    let (include,lib)=["/usr/local/etherlab","/opt/etherlab","/usr/local","/usr"]
        .iter().find_map(|prefix|{
            let prefix=Path::new(prefix);
            let include=prefix.join("include");
            if !include.join("ecrt.h").is_file(){return None}
            let lib=["lib","lib64","lib/x86_64-linux-gnu","lib/aarch64-linux-gnu"].iter()
                .map(|name|prefix.join(name)).find(|p|p.join("libethercat.so").is_file())?;
            Some((include,lib))
        }).ok_or("IgH development files missing. Install IgH 1.6 headers and libethercat.so or supply a prebuilt shim path.")?;
    let source = dir.join("stc_ec_shim.c");
    fs::write(&source, SOURCE).map_err(|e| e.to_string())?;
    fs::write(dir.join("stc_ec_shim.h"), HEADER).map_err(|e| e.to_string())?;
    let status = std::process::Command::new("cc")
        .args([
            "-std=c99",
            "-O2",
            "-shared",
            "-fPIC",
            "-Wl,--no-undefined",
            "-I",
        ])
        .arg(include)
        .arg(source)
        .arg("-L")
        .arg(&lib)
        .arg(format!("-Wl,-rpath,{}", lib.display()))
        .args(["-lethercat", "-o"])
        .arg(out)
        .status()
        .map_err(|e| format!("cannot run the C compiler cc: {e}"))?;
    if !status.success() {
        return Err(format!("compiling the IgH shim failed ({status})"));
    }
    Ok(())
}

fn install(source: Option<&str>) -> Result<(), String> {
    let destination =
        io_ethercat::user_shim_path().ok_or("no absolute home directory available")?;
    let dir = destination.parent().expect("user library directory");
    fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let staging = dir.join(format!(".install-{}", std::process::id()));
    fs::create_dir(&staging).map_err(|e| e.to_string())?;
    let result = (|| {
        let tmp = staging.join(SHIM_LIBRARY);
        match source {
            Some(path) => {
                fs::copy(path, &tmp).map_err(|e| format!("{path}: {e}"))?;
            }
            None => build(&staging, &tmp)?,
        }
        probe_engineering_shim(&tmp)?;
        fs::rename(tmp, &destination).map_err(|e| e.to_string())
    })();
    let _ = fs::remove_dir_all(staging);
    result?;
    if io_ethercat::shim_path() != destination {
        eprintln!(
            "installed {} but {SHIM_ENV} overrides it",
            destination.display()
        );
    }
    Ok(())
}

pub(super) fn run(install_from: Option<Option<&str>>, json: bool) -> Result<(), String> {
    if let Some(source) = install_from {
        install(source)?;
    }
    let path = io_ethercat::shim_path();
    let info=probe_engineering_shim(&path).map_err(|e|format!("{}: {e}. Run `stc ethercat driver install` with IgH 1.6 and cc installed. Check {SHIM_ENV} if overriding the driver.",path.display()))?;
    if json {
        println!(
            "{}",
            serde_json::json!({"path":path,"abi":info.abi_version,"version":info.shim_version,"override":std::env::var_os(SHIM_ENV).is_some_and(|v|!v.is_empty())})
        );
    } else {
        println!(
            "driver: {}\nABI: {}\nversion: {}",
            path.display(),
            info.abi_version,
            info.shim_version
        );
        println!("IgH shim loaded. Use `stc ethercat topology scan` to check master access.");
    }
    Ok(())
}

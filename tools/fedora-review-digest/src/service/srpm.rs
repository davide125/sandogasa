// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Read the packaged manifest without installing the SRPM or unpacking
//! archive paths into the filesystem.

use std::fs::File;
use std::path::Path;
use std::process::{Command, Stdio};

use super::download;

pub(super) fn license(dir: &Path, url: &str, name: &str, version: &str) -> Result<String, String> {
    let top = format!("{name}-{version}");
    if !top
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b"._+-".contains(&b))
    {
        return Err("invalid crate name or version".into());
    }
    let rpm = dir.join("source.src.rpm");
    eprintln!("Reading Cargo.toml from the SRPM linked on Bugzilla…");
    download(url, &rpm)?;
    let archive = dir.join("source.crate");
    let file = File::create(&archive).map_err(|e| e.to_string())?;
    let mut rpm2cpio = Command::new("rpm2cpio")
        .arg(rpm)
        .stdout(Stdio::piped())
        .spawn()
        .map_err(|e| format!("running rpm2cpio: {e}"))?;
    let output = Command::new("cpio")
        .args(["-i", "--to-stdout", "--quiet", "--"])
        .arg(format!("./{top}.crate"))
        .arg(format!("{top}.crate"))
        .stdin(rpm2cpio.stdout.take().unwrap())
        .stdout(file)
        .output();
    let status = rpm2cpio.wait().map_err(|e| e.to_string())?;
    let output = output.map_err(|e| format!("running cpio: {e}"))?;
    if !status.success()
        || !output.status.success()
        || archive.metadata().map_err(|e| e.to_string())?.len() == 0
    {
        return Err(format!("cannot read {top}.crate from the SRPM"));
    }
    let manifest = Command::new("tar")
        .arg("-xzOf")
        .arg(archive)
        .arg("--")
        .arg(format!("{top}/Cargo.toml"))
        .output()
        .map_err(|e| format!("running tar: {e}"))?;
    if !manifest.status.success() {
        return Err(format!("cannot read Cargo.toml from {top}.crate"));
    }
    manifest_license(&String::from_utf8_lossy(&manifest.stdout), name, version)
}

fn manifest_license(text: &str, name: &str, version: &str) -> Result<String, String> {
    let manifest = text
        .parse::<toml::Table>()
        .map_err(|e| format!("invalid Cargo.toml: {e}"))?;
    let field = |key: &str| manifest.get("package")?.get(key)?.as_str();
    if field("name") != Some(name) || field("version") != Some(version) {
        return Err("SRPM manifest does not match the Copr spec".into());
    }
    field("license")
        .filter(|s| !s.trim().is_empty())
        .map(str::to_owned)
        .ok_or_else(|| "no package license in Cargo.toml".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_matching_package_supplies_the_license() {
        let text = "[package]\nname='demo'\nversion='1.0.0'\nlicense='MIT'\n";
        assert_eq!(manifest_license(text, "demo", "1.0.0").unwrap(), "MIT");
        assert!(manifest_license(text, "other", "1.0.0").is_err());
        assert!(manifest_license(text, "demo", "2.0.0").is_err());
        assert!(
            manifest_license(&text.replace("license=", "license-file="), "demo", "1.0.0").is_err()
        );
    }
}

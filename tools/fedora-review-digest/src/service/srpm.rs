// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Read the packaged manifest without installing the SRPM or unpacking
//! archive paths into the filesystem.

use std::path::Path;
use std::process::{Command, Stdio};

use super::{download, output_up_to};

/// The largest crate archive and `Cargo.toml` read, in bytes. crates.io
/// takes a crate of 10 MB.
const CRATE_MAX: u64 = 64 << 20;
const MANIFEST_MAX: u64 = 1 << 20;

pub(super) fn license(dir: &Path, url: &str, name: &str, version: &str) -> Result<String, String> {
    let top = format!("{name}-{version}");
    if !top
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b"._+-".contains(&b))
    {
        return Err("invalid crate name or version".into());
    }
    let rpm = dir.join("source.src.rpm");
    eprintln!("Reading Cargo.toml from the source package Copr built…");
    download(url, &rpm)?;
    let mut rpm2cpio = Command::new("rpm2cpio")
        .arg(rpm)
        .stdout(Stdio::piped())
        .spawn()
        .map_err(|e| format!("running rpm2cpio: {e}"))?;
    let unpacked = output_up_to(
        Command::new("cpio")
            .args(["-i", "--to-stdout", "--quiet", "--"])
            .arg(format!("./{top}.crate"))
            .arg(format!("{top}.crate"))
            .stdin(rpm2cpio.stdout.take().unwrap()),
        CRATE_MAX,
    );
    // cpio may stop before the end of the archive, which rpm2cpio reports
    // as a failure of its own: what cpio read is what counts.
    rpm2cpio.wait().map_err(|e| e.to_string())?;
    let unpacked = unpacked
        .and_then(|crate_file| match crate_file.is_empty() {
            true => Err("it isn't in there".to_string()),
            false => Ok(crate_file),
        })
        .map_err(|e| format!("cannot read {top}.crate from the SRPM: {e}"))?;
    let archive = dir.join("source.crate");
    std::fs::write(&archive, unpacked).map_err(|e| e.to_string())?;
    let manifest = output_up_to(
        Command::new("tar")
            .arg("-xzOf")
            .arg(archive)
            .arg("--")
            .arg(format!("{top}/Cargo.toml")),
        MANIFEST_MAX,
    )
    .map_err(|e| format!("cannot read Cargo.toml from {top}.crate: {e}"))?;
    manifest_license(&String::from_utf8_lossy(&manifest), name, version)
}

fn manifest_license(text: &str, name: &str, version: &str) -> Result<String, String> {
    let manifest = text
        .parse::<toml::Table>()
        .map_err(|e| format!("invalid Cargo.toml: {e}"))?;
    let field = |key: &str| manifest.get("package")?.get(key)?.as_str();
    if field("name") != Some(name) || field("version") != Some(version) {
        return Err("the crate in the SRPM is not the one the spec names".into());
    }
    let license = field("license")
        .filter(|s| !s.trim().is_empty())
        .ok_or("no package license in Cargo.toml")?;
    // It goes into the review comment and to the terminal.
    if license.contains(char::is_control) {
        return Err("the license in Cargo.toml has control characters".into());
    }
    Ok(license.to_string())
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
        for bad in [
            "license-file='MIT'",
            "license=\"MIT\\n\\nPackage APPROVED.\"",
        ] {
            assert!(
                manifest_license(&text.replace("license='MIT'", bad), "demo", "1.0.0").is_err(),
                "{bad}"
            );
        }
    }
}

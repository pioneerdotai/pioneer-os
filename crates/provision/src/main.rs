use anyhow::{Context, Result, ensure};
use nix::unistd::{Gid, Group, Uid, fchown};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs::{self, File, Permissions},
    io::Write,
    os::unix::fs::{MetadataExt, PermissionsExt},
    path::Path,
};
use tempfile::{NamedTempFile, tempdir_in};

const KEYS: [&str; 4] = ["postgres", "postgres-reader", "kividb", "livekit"];

fn group(name: &str) -> Result<Gid> {
    Ok(Group::from_name(name)?
        .context("missing service group")?
        .gid)
}

fn check(path: &Path, gid: Gid, mode: u32) -> Result<()> {
    // Include the file type in the comparison. Never follow a credential symlink.
    let meta = path.symlink_metadata()?;
    ensure!(
        meta.uid() == 0 && meta.gid() == gid.as_raw() && meta.mode() == mode,
        "unexpected owner, type or mode at {}",
        path.display()
    );
    Ok(())
}

fn write(path: &Path, gid: Gid, value: &str) -> Result<()> {
    let mut file = NamedTempFile::new_in(path.parent().context("missing parent")?)?;
    writeln!(file, "{value}")?;
    fchown(file.as_file(), Some(Uid::from_raw(0)), Some(gid))?;
    file.as_file()
        .set_permissions(Permissions::from_mode(0o640))?;
    file.as_file().sync_all()?;
    file.persist(path).map_err(|err| err.error)?;
    Ok(())
}

fn validate(value: &str, previous: &BTreeMap<&str, String>) -> Result<()> {
    ensure!(
        value.len() == 64
            && value
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
            && !previous.values().any(|v| v == value),
        "invalid or reused credential"
    );
    Ok(())
}

fn credentials() -> Result<BTreeMap<&'static str, String>> {
    let root = Path::new("/etc/pioneer");
    let store = root.join("credentials");
    let gid = group("pioneer")?;
    check(&store, gid, 0o040750)?;
    if fs::read_dir(&store)?.next().is_none() {
        for dir in [
            "/var/lib/pioneer-postgres/data",
            "/var/lib/pioneer-kividb",
            "/var/lib/pioneer-livekit",
        ] {
            ensure!(
                fs::read_dir(dir)?.next().is_none(),
                "service data exists, restore the original credentials"
            );
        }
        // Publish the entire set in one rename. An incomplete set is never repaired by rotation.
        let staging = tempdir_in(root)?;
        for key in KEYS {
            let mut bytes = [0u8; 32];
            getrandom::fill(&mut bytes)?;
            write(&staging.path().join(key), gid, &hex::encode(bytes))?;
        }
        let dir = File::open(staging.path())?;
        fchown(&dir, Some(Uid::from_raw(0)), Some(gid))?;
        dir.set_permissions(Permissions::from_mode(0o750))?;
        dir.sync_all()?;
        fs::rename(staging.path(), &store)?;
        File::open(root)?.sync_all()?;
    }

    let mut values = BTreeMap::new();
    for key in KEYS {
        let path = store.join(key);
        check(&path, gid, 0o100640)?;
        let raw = fs::read_to_string(&path)?;
        let value = raw.strip_suffix('\n').unwrap_or(&raw);
        validate(value, &values).with_context(|| format!("check {}", path.display()))?;
        values.insert(key, value.to_owned());
    }
    Ok(values)
}

fn main() -> Result<()> {
    let keys = credentials()?;
    let digest = hex::encode(Sha256::digest(keys["kividb"].as_bytes()));
    write(
        Path::new("/run/pioneer-kividb/users.acl"),
        group("kividb")?,
        &format!("user default on #{digest} ~* &* +@all"),
    )?;
    let config = json!({
        "bind_addresses": ["127.0.0.1"], "port": 7880,
        "rtc": {
            "node_ip": "127.0.0.1", "udp_port": 7882, "tcp_port": 0,
            "use_external_ip": false, "use_ice_lite": true,
            "enable_loopback_candidate": true, "ips": {"includes": ["127.0.0.1/32"]}
        },
        "keys": {"pioneer-os": keys["livekit"]},
        "room": {"auto_create": false, "empty_timeout": 150, "departure_timeout": 150},
        "logging": {"level": "warn"}
    });
    write(
        Path::new("/run/pioneer-livekit/server.yaml"),
        group("livekit")?,
        &config.to_string(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_partial_malformed_and_duplicate_values_without_echoing_them() {
        let keys = BTreeMap::from([("postgres", "a".repeat(64))]);
        assert!(validate(&"0b".repeat(32), &keys).is_ok());
        for invalid in [
            "a".repeat(64),
            "B".repeat(64),
            "z".repeat(64),
            "0".repeat(63),
        ] {
            let error = validate(&invalid, &keys).unwrap_err();
            assert!(!error.to_string().contains(&invalid));
        }
    }
}

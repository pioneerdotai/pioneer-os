use anyhow::{Context, Result, ensure};
use serde_json::Value;
use std::{fs, os::unix::fs::MetadataExt, path::PathBuf, process::Command};

fn device(mount: &str) -> Result<PathBuf> {
    let dev = fs::metadata(mount)?.dev();
    Ok(fs::canonicalize(format!(
        "/sys/dev/block/{}:{}",
        libc::major(dev),
        libc::minor(dev)
    ))?)
}

fn confirm_last_partition(table: &Value, node: &str) -> Result<()> {
    ensure!(table["label"] == "gpt", "expected GPT");
    let entries = table["partitions"]
        .as_array()
        .context("missing partitions")?;
    let mut last = None;
    for entry in entries {
        let start = entry["start"].as_u64().context("missing partition start")?;
        let path = entry["node"].as_str().context("missing partition node")?;
        if last.is_none_or(|(previous, _)| start > previous) {
            last = Some((start, path));
        }
    }
    ensure!(
        last.is_some_and(|(_, path)| path == node),
        "refusing to grow a non-final partition"
    );
    Ok(())
}

fn main() -> Result<()> {
    // composefs covers /. Only grow the backing partition of the booted OS.
    let part = device("/var")?;
    ensure!(
        part == device("/sysroot")? && part.join("partition").is_file(),
        "expected /var and /sysroot on the same partition"
    );
    let parent = part.parent().context("missing parent disk")?;
    ensure!(
        device("/boot")?.parent() == Some(parent),
        "boot and data disks differ"
    );
    let fs_type = Command::new("findmnt")
        .args(["-rn", "-T", "/var", "-o", "FSTYPE"])
        .output()?;
    ensure!(
        fs_type.status.success() && fs_type.stdout.trim_ascii() == b"xfs",
        "expected XFS on /var"
    );

    let disk = format!(
        "/dev/{}",
        parent
            .file_name()
            .context("missing disk")?
            .to_string_lossy()
    );
    let node = format!(
        "/dev/{}",
        part.file_name()
            .context("missing partition")?
            .to_string_lossy()
    );
    let number: u32 = fs::read_to_string(part.join("partition"))?.trim().parse()?;
    let output = Command::new("sfdisk").args(["--json", &disk]).output()?;
    ensure!(
        output.status.success(),
        "sfdisk could not read the partition table"
    );
    let table: Value = serde_json::from_slice(&output.stdout)?;
    confirm_last_partition(&table["partitiontable"], &node)?;

    let result = Command::new("growpart")
        .env("LC_ALL", "C")
        .arg(disk)
        .arg(number.to_string())
        .stderr(std::process::Stdio::inherit())
        .output()?;
    print!("{}", String::from_utf8_lossy(&result.stdout));
    ensure!(
        result.status.success()
            || (result.status.code() == Some(1) && result.stdout.starts_with(b"NOCHANGE:")),
        "growpart failed with {}",
        result.status
    );
    // A reboot may have interrupted growth after updating GPT.
    ensure!(
        Command::new("xfs_growfs")
            .args(["-d", "/var"])
            .status()?
            .success(),
        "xfs_growfs failed"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn uses_physical_order_and_rejects_incomplete_tables() {
        let mut table = json!({"label":"gpt","partitions":[
            {"node":"/dev/nvme0n1p4","start":200}, {"node":"/dev/nvme0n1p3","start":100}
        ]});
        assert!(confirm_last_partition(&table, "/dev/nvme0n1p4").is_ok());
        assert!(confirm_last_partition(&table, "/dev/nvme0n1p3").is_err());
        table["label"] = json!("dos");
        assert!(confirm_last_partition(&table, "/dev/nvme0n1p4").is_err());
        table["label"] = json!("gpt");
        table["partitions"][1]["start"] = Value::Null;
        assert!(confirm_last_partition(&table, "/dev/nvme0n1p4").is_err());
    }
}

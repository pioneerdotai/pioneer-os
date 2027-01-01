# PioneerOS shared storage

PioneerOS uses XFS project 41001 on the filesystem behind /var. The service
account has HOME=/var/lib/pioneer-home and starts Gateway in
/var/lib/pioneer-workdir. Gateway keeps its private state in /var/lib/pioneer.
Only the subdirectories named by SHARED in src/lib.rs participate in the
same project as the home and working directories. Application packages and
their data share the limit, including data mounted at /data in a guest.

Run `/usr/libexec/pioneer/storage policy` for the exact list shipped in
capabilities.json. When adding a top-level Gateway directory, classify it
in SHARED or PRIVATE and review the inventory test. Doctor flags unknown
directories without exposing their names to agents.

## Boot and upgrades

After the filesystem grows, pioneer-storage.service migrates the previous
home and working directory. It stops if a destination already has content.
Existing files are charged before marking a directory complete. The kernel
assigns new children to the same project. A root-owned one-block file makes
it possible to enforce a zero user allowance because XFS interprets a zero
hard limit as unlimited. Reports subtract that block from usage and limit.

The refresh timer samples usage every 30 seconds. The budget in bytes is
`max(0, project usage + free filesystem space - 5 GiB)`, rounded down to
a filesystem block. Existing files remain in place even when the new limit
falls below current usage. Expand the volume and grow XFS, or free space
to resume writes. The OS grows the provisioned disk at boot.

The 5 GiB target applies to the shared writers. Unrestricted services,
including PostgreSQL and KiviDB, can consume space between samples or use
the reserve. Quotas limit block allocations. They do not prevent overwrites
of allocated blocks. Gateway's private /tmp is a separate tmpfs capped at
10% of RAM and is discarded on service restart.

Use `systemctl start pioneer-upgrade.service` to stage an update. The
bootc-fetch-apply-updates service uses the same guard with --apply when
enabled. The guard holds an unlinked 5 GiB allocation while bootc performs
its space check and stages data. Closing the descriptor releases it, even
after a crash. The periodic quota calculation sees less free space while
this file is open. A deferred update exits 75 and is logged by systemd.
A direct administrator invocation of bootc bypasses the PioneerOS guard.

## Diagnostics

`pioneer-os-doctor --json` reports filesystem capacity, free space, project
usage, effective availability, pressure, and covered paths under storage.
Warnings start at 80%, critical warnings at 95%, and full blocks new growth.
The privileged helper publishes aggregate counters atomically in
/run/pioneer-storage/status.json. Doctor checks the live directory flags
and rejects snapshots older than 90 seconds. Inspect pioneer-storage.service
and pioneer-storage-refresh.service in the journal if the report is stale.

# Pioneer OS

Stage 2 builds a bootable x86_64 system for Pioneer. It provides the host
and the service accounts. Gateway, PostgreSQL, KiviDB and LiveKit arrive in
the next integration stage. Desktop and Mobile cannot pair with this image yet.

## Get a disk

Open the [Pioneer OS workflow](https://github.com/pioneerdotai/pioneer-os/actions/workflows/image.yml).
Choose a successful main build, download its artifact while signed in to
GitHub and unzip it. Use the QCOW2 file directly with QEMU or unpack the RAW
file for an image importer. Keep enough free space for the expanded disk.

~~~sh
sha256sum -c SHA256SUMS
zstd -d --sparse pioneer-os.raw.zst -o pioneer-os.raw
sha256sum -c SHA256SUMS.raw
~~~

On macOS use shasum -a 256 -c in place of sha256sum -c. The OCI file records
the matching GHCR tag and digest. The platform.txt report identifies where
Microsandbox ran. Actions artifacts expire.

## First boot

Use an x86_64 machine with KVM, VirtIO disk and network devices, DHCP and a
cloud-init metadata source. A virtual server must expose hardware virtualization
to its guest. For a first trial use at least two CPUs, 4 GiB of RAM and a 10 GiB disk.
This build uses the partition layout from Image Builder. Extra capacity on a
larger disk stays unallocated. Cloud-init resizing is disabled because the
immutable composefs root does not map to a block device.

Supply an SSH **public** key in instance metadata, or use this cloud-init user
data with your own key. Keep your private key on your computer.

~~~yaml
#cloud-config
ssh_authorized_keys:
  - ssh-ed25519 REPLACE_WITH_YOUR_PUBLIC_KEY
~~~

Restrict inbound TCP 22 to your management network. Connect with
**ssh pioneer-admin@HOST**. The administrator has passwordless sudo. No default
password or private key ships in the disk. The hostname is pioneer-os. Serial
console output uses ttyS0 at 115200 baud.

~~~sh
sudo cloud-init status --long
sudo systemctl status pioneer-platform-check
sudo journalctl -b -u pioneer-platform-check
sudo bootc status
~~~

A failed platform check leaves SSH available for diagnostics and blocks the
future Gateway unit. A machine without working KVM is unsupported. For a
microVM probe on a fresh target, copy scripts/microvm and a static x86_64
BusyBox executable to a directory readable by pioneer and run the following
from that directory.

~~~sh
sudo -u pioneer -H bash ./microvm ./busybox
~~~

Look for pioneer-guest-ok. This check uses a local root filesystem and compares
the guest boot ID with the host boot ID. No container image pull is required.

## Build and verify

On a disposable Ubuntu 24.04 x86_64 builder with /dev/kvm, start from a clean
checkout. The build uses rootful Podman and a privileged image builder. Only
build trusted revisions. The workflow installs the same dependencies.

~~~sh
sudo apt-get update
sudo apt-get install podman qemu-system-x86 qemu-utils cloud-image-utils zstd busybox-static
image="localhost/pioneer-os:$(cat VERSION)-$(git rev-parse --short=12 HEAD)"
scripts/build "$image"
scripts/verify "$image"
~~~

The build pins the Fedora bootc base, bootc-image-builder and the downloaded
runtime assets. Fedora package updates come from the configured repositories,
so rebuilding the same commit need not produce byte-identical files. Publish
only the verified disks from the same run. The workflow on main also pushes
the OCI image to GHCR with a version and commit tag.

The RAW disk is the source for QCOW2. The build compares their virtual contents.
Verification boots a temporary overlay twice with a fresh NoCloud seed and an
ephemeral SSH key. It checks networking, login, storage permissions, XFS project
quota enforcement, SELinux, cgroup v2, Nono and state across reboot. Only the
overlay receives test data. Never run scripts/guest on a live installation.

When nested KVM is missing, CI verifies the expected rejection in the guest
and exercises Microsandbox against the runner's KVM using the same OCI
userspace. That result still requires a real KVM-enabled deployment check.
The production gate always requires successful VM creation by pioneer.

## Host contract

* Fedora 44 supplies the kernel and bootc. Keep the Fedora distribution ID
  for tooling. IMAGE_ID and IMAGE_VERSION identify Pioneer OS independently.
* The pioneer account belongs to kvm. Its home is /var/lib/pioneer-agents.
  /var/lib/pioneer-workspaces and /var/lib/pioneer hold working files and
  Gateway state. The service accounts have no interactive shell.
* /var/lib/pioneer-postgres permits filesystem statistics. Its data directory
  is private. KiviDB and LiveKit have separate private directories. The image
  reserves /etc/pioneer/credentials for provisioning and contains no secrets.
* XFS project quotas are enabled. Project IDs and per-workspace limits belong
  to the component that creates workspaces. No arbitrary limits ship here.
* The Nono probe checks native filesystem restrictions. Gateway supplies its
  own mandatory policy. The Microsandbox executable and firmware are host
  diagnostics for Apps and Workflow Code. Gateway owns its private SDK home.

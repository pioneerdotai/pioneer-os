#!/usr/bin/env python3
"""Import a matching PioneerOS RAW.ZST from private S3 or a local file as an EC2 AMI."""
import argparse
import base64
import hashlib
import sys
from collections import deque
from concurrent.futures import ThreadPoolExecutor
from contextlib import closing
from pathlib import Path
from urllib.parse import urlsplit

# The build embeds the digest of the exact, uncompressed disk in this file.
BUILD = None
GIB = 1024 ** 3
BLOCK = 512 * 1024
WORKERS = 8


def volume_gib(size):
    return (size + GIB - 1) // GIB


def read_blocks(stream, size, expected):
    digest = hashlib.sha256()
    # bootc can grow the disk beyond the layout minimum. Hash only RAW
    # bytes, but explicitly write the entire whole-GiB EBS snapshot.
    blocks = (size + BLOCK - 1) // BLOCK
    for index in range(blocks):
        length = min(BLOCK, size - index * BLOCK)
        data = stream.read(length)
        if len(data) != length:
            raise ValueError("Truncated PioneerOS disk")
        digest.update(data)
        # A hole in an encrypted EBS snapshot need not read back as zero.
        # XFS recovery depends on the zero-filled tail of its journal.
        yield index, data.ljust(BLOCK, b"\0")
    if stream.read(1) or digest.hexdigest() != expected:
        raise ValueError("Disk size or SHA-256 mismatch. Use the importer from the same build.")
    zero = bytes(BLOCK)
    for index in range(blocks, volume_gib(size) * GIB // BLOCK):
        yield index, zero


def write_block(ebs, snapshot, index, data):
    checksum = base64.b64encode(hashlib.sha256(data).digest()).decode("ascii")
    reply = ebs.put_snapshot_block(SnapshotId=snapshot, BlockIndex=index, BlockData=data,
                                   DataLength=BLOCK, Checksum=checksum, ChecksumAlgorithm="SHA256")
    if reply["Checksum"] != checksum:
        raise ValueError(f"EBS checksum mismatch on block {index}")


def upload(ebs, stream, name, size, digest):
    result = ebs.start_snapshot(VolumeSize=volume_gib(size), Encrypted=True, Timeout=180,
                                Description=name, Tags=[{"Key": "Name", "Value": name}])
    snapshot = result["SnapshotId"]
    print(f"Uploading to {snapshot}", flush=True)
    if result["BlockSize"] != BLOCK:
        raise ValueError("Unexpected EBS block size")
    count = 0
    with ThreadPoolExecutor(max_workers=WORKERS) as executor:
        pending = deque()
        for index, data in read_blocks(stream, size, digest):
            pending.append(executor.submit(write_block, ebs, snapshot, index, data))
            count += 1
            if len(pending) >= 2 * WORKERS:
                pending.popleft().result()
            if count % 512 == 0:
                print(f"{count // 2} MiB submitted", flush=True)
        for future in pending:
            future.result()
    # Never seal a partial snapshot or register an image with the wrong digest.
    if count * BLOCK != volume_gib(size) * GIB:
        raise ValueError("Incomplete EBS snapshot")
    completion = ebs.complete_snapshot(SnapshotId=snapshot, ChangedBlocksCount=count)
    if completion["Status"] == "error":
        raise RuntimeError(f"EBS failed to complete {snapshot}")
    return snapshot


def register(ec2, name, snapshot, size):
    ec2.get_waiter("snapshot_completed").wait(
        SnapshotIds=[snapshot], WaiterConfig={"Delay": 10, "MaxAttempts": 180})
    root = "/dev/sda1"
    result = ec2.register_image(
        Name=name, Description=f"PioneerOS x86_64 from {snapshot}",
        Architecture="x86_64", VirtualizationType="hvm", BootMode="uefi",
        EnaSupport=True, ImdsSupport="v2.0", RootDeviceName=root,
        BlockDeviceMappings=[{"DeviceName": root, "Ebs": {
            "SnapshotId": snapshot, "VolumeType": "gp3", "VolumeSize": max(30, volume_gib(size)),
            "DeleteOnTermination": True,
        }}])
    ami = result["ImageId"]
    print(f"Registered {ami}, waiting for availability", flush=True)
    ec2.get_waiter("image_available").wait(ImageIds=[ami])
    image = ec2.describe_images(ImageIds=[ami], Owners=["self"])["Images"][0]
    if (image["Public"] or image.get("PlatformDetails") != "Linux/UNIX" or
            image.get("BootMode") != "uefi" or not image.get("EnaSupport") or
            image.get("ImdsSupport") != "v2.0"):
        raise RuntimeError(f"Unexpected AMI attributes. Inspect {ami} before launching.")
    return ami


def open_source(session, path):
    if not path.startswith("s3://"):
        return Path(path).open("rb")
    uri = urlsplit(path)
    if not uri.netloc or not uri.path[1:] or uri.query or uri.fragment:
        raise ValueError("Provide s3://bucket/key without a query or fragment")
    return session.client("s3").get_object(Bucket=uri.netloc, Key=uri.path[1:])["Body"]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("source", nargs="?", help="s3://bucket/pioneer-os.raw.zst or a local .raw.zst")
    parser.add_argument("--region", help="AWS region (defaults to the session region)")
    parser.add_argument("--instance-type", default="m8i.large", help="Check this type before import")
    parser.add_argument("--create", action="store_true", help="Create a billable EBS snapshot and private AMI")
    parser.add_argument("--check-raw", action="store_true", help="Verify raw bytes on stdin offline")
    args = parser.parse_args()
    if BUILD is None:
        parser.error("Run import-aws.py from the PioneerOS build artifact")
    name, size, digest = BUILD
    if size < GIB:
        parser.error("Expected a PioneerOS disk of at least one GiB")
    if args.check_raw and not args.create and not args.source:
        count = sum(1 for _ in read_blocks(sys.stdin.buffer, size, digest))
        print(f"{name}: disk verified, {count} blocks")
        return
    if args.check_raw or not args.create or not args.source:
        parser.error("Specify --create and a .raw.zst source to import")

    import boto3
    import zstandard
    from botocore.config import Config

    session = boto3.Session(region_name=args.region)
    if not session.region_name:
        parser.error("Choose a region with --region")
    ec2 = session.client("ec2")
    info = ec2.describe_instance_types(InstanceTypes=[args.instance_type])["InstanceTypes"][0]
    if ("nested-virtualization" not in info["ProcessorInfo"].get("SupportedFeatures", [])
            or "uefi" not in info["SupportedBootModes"] or
            "x86_64" not in info["ProcessorInfo"]["SupportedArchitectures"]):
        parser.error(f"{args.instance_type} must support nested virtualization, UEFI and x86_64")
    if ec2.describe_images(Owners=["self"], Filters=[{"Name": "name", "Values": [name]}])["Images"]:
        parser.error(f"You already have an AMI named {name} in {session.region_name}")
    print(f"Creating {name} in {session.region_name}. No instance will be launched.")
    ebs = session.client("ebs", config=Config(retries={"mode": "standard", "total_max_attempts": 10}))
    with closing(open_source(session, args.source)) as source:
        with zstandard.ZstdDecompressor().stream_reader(source, read_across_frames=True) as stream:
            snapshot = upload(ebs, stream, name, size, digest)
    ami = register(ec2, name, snapshot, size)
    print(f"Private AMI {ami} ready in {session.region_name}. Snapshot {snapshot}.")
    print(f"Choose {args.instance_type} and enable Nested virtualization under Advanced details.")


if __name__ == "__main__":
    main()

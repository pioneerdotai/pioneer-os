"""Exercise the AWS importer offline, including the SDK's request schema."""
import base64
import hashlib
import io
import sys
from pathlib import Path
from unittest import TestCase, main

from unittest.mock import ANY, patch

import boto3
from botocore.stub import Stubber
import zstandard

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "aws"))
import import_image as image


SNAPSHOT = "snap-1234567890abcdef0"
AMI = "ami-1234567890abcdef0"
NAME = "pioneer-os-test"


class ImportTest(TestCase):
    def setUp(self):
        self.session = boto3.Session(region_name="us-east-1", aws_access_key_id="offline",
                                     aws_secret_access_key="offline")

    @patch.object(image, "WORKERS", 1)  # Stubber expects calls in order.
    def test_stream(self):
        self.check_stream(bytes(image.BLOCK) + b"x" * image.BLOCK)
        self.check_stream(bytes(2 * image.BLOCK) + b"tail")
        self.check_stream(bytes(3 * image.BLOCK))

    def check_stream(self, raw):
        gib = 2 * image.BLOCK
        volume = 1 if len(raw) == gib else 2
        padded = raw.ljust(volume * gib, b"\0")
        blocks = [padded[i:i + image.BLOCK] for i in range(0, len(padded), image.BLOCK)]
        packed = io.BytesIO(zstandard.ZstdCompressor().compress(raw))
        ebs = self.session.client("ebs")
        with Stubber(ebs) as stub:
            stub.add_response("start_snapshot", {"BlockSize": image.BLOCK, "SnapshotId": SNAPSHOT}, {
                "VolumeSize": volume, "Encrypted": True, "Timeout": 180, "Description": NAME,
                "Tags": ANY})
            for index, data in enumerate(blocks):
                checksum = base64.b64encode(hashlib.sha256(data).digest()).decode()
                stub.add_response("put_snapshot_block", {"Checksum": checksum}, {
                    "SnapshotId": SNAPSHOT, "BlockIndex": index, "BlockData": data,
                    "DataLength": image.BLOCK, "Checksum": checksum, "ChecksumAlgorithm": "SHA256"})
            stub.add_response("complete_snapshot", {"Status": "pending"},
                              {"SnapshotId": SNAPSHOT, "ChangedBlocksCount": len(blocks)})
            with zstandard.ZstdDecompressor().stream_reader(packed, read_across_frames=True) as source:
                with patch.object(image, "GIB", gib):
                    result = image.upload(ebs, source, NAME, len(raw), hashlib.sha256(raw).hexdigest())
                self.assertEqual(result, SNAPSHOT)
            stub.assert_no_pending_responses()

    def test_wrong_disk(self):
        zero = bytes(image.BLOCK)
        for data in (zero, zero[:-1], zero + b"x"):
            with self.assertRaises(ValueError):
                list(image.read_blocks(io.BytesIO(data), image.BLOCK, "0" * 64))

    def test_register(self):
        ec2 = self.session.client("ec2")
        with Stubber(ec2) as stub:
            stub.add_response("describe_snapshots", {"Snapshots": [{"SnapshotId": SNAPSHOT,
                              "State": "completed"}]}, {"SnapshotIds": [SNAPSHOT]})
            stub.add_response("register_image", {"ImageId": AMI}, {
                "Name": NAME, "Description": f"PioneerOS x86_64 from {SNAPSHOT}",
                "Architecture": "x86_64", "VirtualizationType": "hvm", "BootMode": "uefi",
                "EnaSupport": True, "ImdsSupport": "v2.0", "RootDeviceName": "/dev/sda1",
                "BlockDeviceMappings": [{"DeviceName": "/dev/sda1", "Ebs": {
                    "SnapshotId": SNAPSHOT, "VolumeType": "gp3", "VolumeSize": 30,
                    "DeleteOnTermination": True}}]})
            result = {"Images": [{"ImageId": AMI, "State": "available", "BootMode": "uefi",
                                  "ImdsSupport": "v2.0", "Public": False, "EnaSupport": True,
                                  "PlatformDetails": "Linux/UNIX"}]}
            stub.add_response("describe_images", result, {"ImageIds": [AMI]})
            stub.add_response("describe_images", result, {"ImageIds": [AMI], "Owners": ["self"]})
            self.assertEqual(image.register(ec2, NAME, SNAPSHOT, 10 * image.GIB), AMI)
            stub.assert_no_pending_responses()


if __name__ == "__main__":
    main()

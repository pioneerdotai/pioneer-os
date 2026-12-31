"""Minimal IMDSv2 fixture for cloud-init in an isolated QEMU network."""
import http.server
import json
from pathlib import Path
import secrets
import sys

token = secrets.token_hex(24)
instance = "i-0abcdef1234567890"
mac = "52:54:00:12:34:56"
metadata = {
    "meta-data": "instance-id\nlocal-hostname\nlocal-ipv4\nmac\nplacement/\npublic-keys/\nnetwork/",
    "meta-data/instance-id": instance,
    "meta-data/local-hostname": "ip-10-0-2-15.ec2.internal",
    "meta-data/local-ipv4": "10.0.2.15",
    "meta-data/mac": mac,
    "meta-data/placement": "availability-zone\nregion",
    "meta-data/placement/availability-zone": "us-east-1a",
    "meta-data/placement/region": "us-east-1",
    "meta-data/public-keys": "0=pioneer-ci",
    "meta-data/public-keys/0/openssh-key": Path(sys.argv[1]).read_text().strip(),
    "meta-data/network": "interfaces/",
    "meta-data/network/interfaces": "macs/",
    "meta-data/network/interfaces/macs": f"{mac}/",
    "dynamic/instance-identity": "document",
    "dynamic/instance-identity/document": json.dumps({
        "instanceId": instance, "region": "us-east-1", "availabilityZone": "us-east-1a",
        "privateIp": "10.0.2.15", "instanceType": "m8i.large", "architecture": "x86_64",
    }),
}
interface = {"device-number": "0", "interface-id": "eni-0abcdef1234567890",
             "local-ipv4s": "10.0.2.15", "subnet-ipv4-cidr-block": "10.0.2.0/24",
             "mac": mac, "vpc-id": "vpc-12345678"}
prefix = f"meta-data/network/interfaces/macs/{mac}"
metadata[prefix] = "\n".join(interface)
metadata.update({f"{prefix}/{key}": value for key, value in interface.items()})


class Metadata(http.server.BaseHTTPRequestHandler):
    def reply(self, code, value=""):
        body = value.encode()
        self.send_response(code)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def do_PUT(self):
        if self.path != "/latest/api/token" or not self.headers.get("X-aws-ec2-metadata-token-ttl-seconds"):
            return self.reply(400)
        self.reply(200, token)

    def do_GET(self):
        if self.headers.get("X-aws-ec2-metadata-token") != token:
            return self.reply(401)
        key = self.path.strip("/").partition("/")[2]
        if key == "user-data":
            return self.reply(200, "#cloud-config\nwrite_files:\n  - path: /run/pioneer-user-data\n    content: received\n")
        if key not in metadata:
            return self.reply(404)
        self.reply(200, metadata[key])


http.server.HTTPServer(("169.254.169.254", 80), Metadata).serve_forever()

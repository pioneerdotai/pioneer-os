"""Bind the standalone AWS importer to the release disk, without bundling secrets."""
from pathlib import Path
import subprocess

version = Path("VERSION").read_text().strip()
revision = subprocess.check_output(["git", "rev-parse", "--short=12", "HEAD"], text=True).strip()
size = Path("output/pioneer-os.raw").stat().st_size
digest = Path("dist/SHA256SUMS.raw").read_text().split()[0]
build = (f"pioneer-os-{version}-{revision}", size, digest)
template = Path("aws/import_image.py").read_text()
if template.count("BUILD = None") != 1:
    raise SystemExit("AWS importer template is missing its build marker")
Path("dist/import-aws.py").write_text(template.replace("BUILD = None", f"BUILD = {build!r}"))

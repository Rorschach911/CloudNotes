"""Export a single-platform, already built Docker image for offline installation.

This script never pulls, pushes, reads deployment secrets or creates credentials.
"""
import argparse
import hashlib
import json
from pathlib import Path
import re
import shutil
import subprocess
import tarfile
import tempfile
from zipfile import ZipFile, ZIP_DEFLATED

ROOT = Path(__file__).resolve().parents[1]


def offline_compose(image):
    # Keep hardening and volume settings in sync with the online template.
    # A visible env_file works in NAS GUIs that cannot upload a hidden .env.
    source = (ROOT / "compose.yaml").read_text()
    start = source.index("    environment:\n")
    end = source.index("    volumes:\n", start)
    source = source[:start] + "    env_file:\n      - ./cloudnotes.env\n" + source[end:]
    source, count = re.subn(r"(?m)^    image: .+$", f'    image: "{image}"', source)
    if count != 1:
        raise ValueError("Unexpected service layout in compose.yaml")
    return source


def sha256(path):
    digest = hashlib.sha256()
    with path.open("rb") as stream:
        for block in iter(lambda: stream.read(1024 * 1024), b""):
            digest.update(block)
    return digest.hexdigest()


def check_archive(path, image, arch):
    # A multi-platform manifest or an image with the wrong tag would either
    # fail on older NAS engines or make compose pull from a registry.
    with tarfile.open(path, "r:") as archive:
        manifest = json.load(archive.extractfile("manifest.json"))
        if len(manifest) != 1 or image not in (manifest[0]["RepoTags"] or []):
            raise ValueError("Use a single-platform, explicitly tagged local image")
        cfg = json.load(archive.extractfile(manifest[0]["Config"]))
        if (cfg["os"], cfg["architecture"]) != ("linux", arch):
            raise ValueError("Image architecture changed during export")
        settings = cfg["config"]
        if settings.get("Entrypoint") != ["/app/cloudnotes-server"] or not settings.get("Healthcheck"):
            raise ValueError("Expected the CloudNotes server image with a healthcheck")
        if any(v.startswith(("CLOUDNOTES_PASSWORD=", "CLOUDNOTES_KEY=")) for v in settings.get("Env", [])):
            raise ValueError("Image contains installation credentials")


def package(image, output):
    if not re.fullmatch(r"[a-z0-9][a-z0-9._/-]*:[a-zA-Z0-9_][a-zA-Z0-9_.-]*", image):
        raise ValueError("Provide a local name:tag, e.g. cloudnotes-server:20261226")
    platform = subprocess.check_output(
        ["docker", "image", "inspect", "--format", "{{.Os}}/{{.Architecture}}", image],
        text=True,
    ).strip()
    if platform not in ("linux/amd64", "linux/arm64"):
        raise ValueError(f"Unsupported server platform {platform}")
    arch = platform.split("/")[1]
    tag = image.split(":")[1]
    name = f"CloudNotes-Server-{tag}"
    if not tag.endswith("-" + arch):
        name += "-" + arch
    folder = output / name
    package_file = output / (name + ".zip")
    output.mkdir(parents=True, exist_ok=True)
    if folder.exists() or package_file.exists():
        raise FileExistsError(f"Use a new output folder or image tag. Already packaged {name}")
    with tempfile.TemporaryDirectory(dir=output) as tmp:
        stage = Path(tmp) / name
        stage.mkdir()
        tar = stage / f"cloudnotes-server-{arch}.tar"
        subprocess.run(["docker", "image", "save", "-o", str(tar), image], check=True)
        check_archive(tar, image, arch)
        (stage / "docker-compose.yml").write_text(offline_compose(image))
        shutil.copyfile(ROOT / "scripts/init-web.sh", stage / "init-web.sh")
        for doc in ("Docker.md", "Backups.md", "Email.md"):
            shutil.copyfile(ROOT / "docs" / doc, stage / doc)
        (stage / "SHA256SUMS").write_text("".join(
            f"{sha256(path)}  {path.name}\n" for path in sorted(stage.iterdir())
        ))
        bundle = Path(tmp) / package_file.name
        with ZipFile(bundle, "x", ZIP_DEFLATED) as archive:
            for path in sorted(stage.iterdir()):
                archive.write(path, f"{name}/{path.name}")
        stage.rename(folder)
        bundle.rename(package_file)
    print(f"{platform}  {image}\n{package_file}")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("image", help="Local Docker image with an explicit tag")
    parser.add_argument("--output", type=Path, default=ROOT / "target/deploy")
    args = parser.parse_args()
    package(args.image, args.output)

"""Check registry publication dates before building the locked dependency graph."""

import json
import os
import subprocess
import sys
import tomllib
from datetime import datetime, timedelta, timezone
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
CRATES_IO = "registry+https://github.com/rust-lang/crates.io-index"
COOLDOWN = timedelta(days=7)

# Reviewed for v0.1.71 only. See docs/security-advisories.md.
EXPIRES = datetime(2027, 1, 5, 11, 10, 25, tzinfo=timezone.utc)
SECURITY_PATCHES = {
    ("zbus", "5.19.2"): "ab2f4ff70bd33dde7eeb4f4cc8d227d919fdbb45227c26ea72e4e343fb9ffd7b",
    ("zbus_macros", "5.19.2"): "c7c03dd632319a517712c52b4839b3ea69b4fe702dc4d695886db808dc5307bd",
    ("zvariant", "5.15.2"): "e00fd8728c81d48b67a05acc60dae50faeefd3e22affd54593d1012f6d766346",
    ("zvariant_utils", "4.2.1"): "4ffb822eb6f6c1e6270fb5b36ed350e44ac6ae864ac333f9e055d72007b507da",
}


def index_path(name):
    name = name.lower()
    if len(name) < 3:
        return Path(str(len(name)), name)
    if len(name) == 3:
        return Path("3", name[0], name)
    return Path(name[:2], name[2:4], name)


def cached_record(index, package):
    # Cargo's sparse cache stores NUL-separated version / JSON pairs.
    version = package["version"].encode()
    for cache in index.glob("index.crates.io-*/.cache"):
        path = cache / index_path(package["name"])
        if not path.is_file():
            continue
        fields = path.read_bytes().split(b"\0")
        for i, field in enumerate(fields[:-1]):
            if field == version:
                return json.loads(fields[i + 1])
    return None


def check_record(package, record, now, release=None):
    if not record or not record.get("pubtime"):
        return "missing crates.io publication time"
    if (record["name"], record["vers"], record["cksum"]) != (
        package["name"], package["version"], package["checksum"]
    ):
        return "crates.io metadata does not match Cargo.lock"
    published = datetime.fromisoformat(record["pubtime"])
    if published.tzinfo is None:
        return "publication time has no time zone"
    eligible = published.astimezone(timezone.utc) + COOLDOWN
    if now < eligible:
        key = (package["name"], package["version"])
        if (release in {"0.1.70", "0.1.71"} and now < EXPIRES
                and eligible <= EXPIRES and not record.get("yanked")
                and SECURITY_PATCHES.get(key) == package["checksum"]):
            print(f"v0.1.71 security exception: {key[0]} {key[1]} until {eligible.isoformat()}")
            return None
        return f"too new, eligible {eligible.isoformat()}"
    return None


def check_packages(packages, index, now, fetch, release=None):
    errors = []
    fetched = False
    for package in packages:
        label = f"{package['name']} {package['version']}"
        if package["source"] != CRATES_IO:
            errors.append(f"{label}: unsupported dependency source")
            continue
        try:
            record = cached_record(index, package)
            if record is None and not fetched:
                fetch()
                fetched = True
                record = cached_record(index, package)
            error = check_record(package, record, now, release)
        except (KeyError, ValueError, TypeError, OSError) as exc:
            error = f"invalid registry metadata ({exc})"
        if error:
            errors.append(f"{label}: {error}")
    return errors


def fetch_locked():
    # Populate a fresh runner's index without executing dependency build scripts.
    subprocess.run(["cargo", "fetch", "--locked"], cwd=ROOT, check=True)


def main():
    with (ROOT / "Cargo.lock").open("rb") as lock:
        locked = tomllib.load(lock)["package"]
    release = next(p["version"] for p in locked if p["name"] == "rl-platform-overlay" and "source" not in p)
    packages = [p for p in locked if "source" in p]
    home = Path(os.environ.get("CARGO_HOME", Path.home() / ".cargo"))
    errors = check_packages(packages, home / "registry/index", datetime.now(timezone.utc), fetch_locked, release)
    if errors:
        print("Dependency cooldown failed:", *errors, sep="\n", file=sys.stderr)
        return 1
    print(f"Dependency cooldown passed for {len(packages)} locked registry packages.")
    return 0


if __name__ == "__main__":
    sys.exit(main())

#!/usr/bin/env python3
"""Assemble the Linux x64 release tarball (mikeyomi + translation models + bridge runtime + Linux JRE + docs).

Typical use:
  * On Linux (after bridge/build_bridge.sh and bridge/build_suwayomi.sh):
      python3 packaging/package_linux.py --binary target/release/mikeyomi --jre-from bridge/jre --skip-bridge-populate
  * Cross-packaging from Windows (bridge/ contains compiled Java classes and the runtime JAR):
      python3 packaging/package_linux.py --binary target-linux/x86_64-unknown-linux-gnu/release/mikeyomi \
          --suwayomi-tarball path/to/Suwayomi-Server-v2.4.2373-linux-x64.tar.gz

The script only needs Python 3; it sets executable bits (mikeyomi, run.sh, JRE java/jspawnhelper)
and writes dist/mikeyomi-linux-x64-<version>.tar.gz + -SHA256SUMS.txt.
"""

import argparse
import hashlib
import os
import shutil
import tarfile
import time

VERSION = "0.3.3"
NAME = "mikeyomi-linux-x64"
SUWAYOMI_PREFIX = "Suwayomi-Server-v2.4.2373-linux-x64/jre/"
EXEC_FILES = {"mikeyomi", "run.sh", "bridge/jre/bin/java", "bridge/jre/lib/jspawnhelper"}
DOCS = [
    "README.md",
    "README.en.md",
    "RELEASE_NOTES.md",
    "KURULUM.md",
    "KURULUM.en.md",
    "LICENSE",
    "THIRD_PARTY_NOTICES.md",
    "PAYLASIM.md",
]


def extract_jre(tarball, dest):
    if os.path.isdir(dest):
        shutil.rmtree(dest)
    os.makedirs(dest, exist_ok=True)
    count = 0
    with tarfile.open(tarball, mode="r|gz") as tf:
        for member in tf:
            if not member.name.startswith(SUWAYOMI_PREFIX):
                continue
            rel = member.name[len(SUWAYOMI_PREFIX):]
            if not rel or rel.startswith("/") or ".." in rel.split("/"):
                continue
            target = os.path.join(dest, *rel.split("/"))
            if member.isdir():
                os.makedirs(target, exist_ok=True)
            elif member.isfile():
                os.makedirs(os.path.dirname(target), exist_ok=True)
                with tf.extractfile(member) as src, open(target, "wb") as out:
                    shutil.copyfileobj(src, out, 1024 * 1024)
                count += 1
            else:
                print("warning: skipping unexpected JRE entry", member.name, member.type)
    if count == 0:
        raise SystemExit(f"no JRE files found under {SUWAYOMI_PREFIX} in {tarball}")
    print("extracted JRE files:", count)


def copy_tree(src, dst):
    if os.path.isdir(dst):
        shutil.rmtree(dst)
    shutil.copytree(src, dst)


def build_stage(root, stage, args):
    if os.path.isdir(stage):
        shutil.rmtree(stage)
    os.makedirs(stage, exist_ok=True)
    shutil.copy2(args.binary, os.path.join(stage, "mikeyomi"))
    shutil.copy2(os.path.join(root, "run.sh"), os.path.join(stage, "run.sh"))
    for doc in DOCS:
        path = os.path.join(root, doc)
        if os.path.isfile(path):
            shutil.copy2(path, os.path.join(stage, doc))
    with open(os.path.join(stage, "VERSION.txt"), "w", encoding="utf-8", newline="\n") as f:
        f.write(f"mikeyomi {VERSION}\nPlatform: Linux x64\n")
    lib = os.path.join(stage, "library")
    os.makedirs(lib, exist_ok=True)
    with open(os.path.join(lib, "OKUBENI.txt"), "w", encoding="utf-8", newline="\n") as f:
        f.write("Yerel manga klasorlerinizi buraya koyabilirsiniz / Put your local manga folders here.\n")
        f.write("Ornek: library/Manga Adi/Bolum 1/001.jpg veya library/Manga Adi/Bolum 1.cbz\n")

    models_src = os.path.abspath(args.models) if args.models else os.path.join(root, "models")
    for required in ("detection/detector-v4-s_int8.onnx", "inpainting/aot.onnx", "ocr"):
        if not os.path.exists(os.path.join(models_src, required)):
            raise SystemExit(f"missing translation model data under {models_src}: {required}")
    copy_tree(models_src, os.path.join(stage, "models"))

    bridge = os.path.join(stage, "bridge")
    os.makedirs(bridge, exist_ok=True)
    copy_tree(os.path.join(root, "bridge", "classes"), os.path.join(bridge, "classes"))
    copy_tree(os.path.join(root, "bridge", "libs"), os.path.join(bridge, "libs"))
    copy_tree(os.path.join(root, "bridge", "suwayomi-classes"), os.path.join(bridge, "suwayomi-classes"))
    copy_tree(os.path.join(root, "bridge", "suwayomi-overlay-classes"), os.path.join(bridge, "suwayomi-overlay-classes"))
    if args.skip_bridge_populate:
        # On Linux the bridge was built in-tree with the Linux JRE already in place.
        copy_tree(args.jre_from, os.path.join(bridge, "jre"))
        sw = os.path.join(bridge, "suwayomi")
        os.makedirs(sw, exist_ok=True)
        jar = os.path.join(root, "bridge", "suwayomi", "Suwayomi-Server-v2.4.2373.jar")
        shutil.copy2(jar, os.path.join(sw, "Suwayomi-Server-v2.4.2373.jar"))
        libs = os.path.join(root, "bridge", "suwayomi", "libs")
        if os.path.isdir(libs):
            copy_tree(libs, os.path.join(sw, "libs"))
        return
    if not args.suwayomi_tarball:
        raise SystemExit("--suwayomi-tarball is required unless --skip-bridge-populate is used")
    sw = os.path.join(bridge, "suwayomi")
    os.makedirs(sw, exist_ok=True)
    jar_source = os.path.join(root, "bridge", "suwayomi", "Suwayomi-Server-v2.4.2373.jar")
    if not os.path.isfile(jar_source):
        raise SystemExit(f"missing {jar_source}")
    shutil.copy2(jar_source, os.path.join(sw, "Suwayomi-Server-v2.4.2373.jar"))
    libs = os.path.join(root, "bridge", "suwayomi", "libs")
    if os.path.isdir(libs):
        copy_tree(libs, os.path.join(sw, "libs"))
    extract_jre(args.suwayomi_tarball, os.path.join(bridge, "jre"))


def build_tar(stage, out, sums):
    if os.path.exists(out):
        os.remove(out)
    now = int(time.time())
    entries = []
    for base, dirs, files in os.walk(stage):
        dirs.sort()
        files.sort()
        rel_base = os.path.relpath(base, stage).replace("\\", "/")
        rel_base = "" if rel_base == "." else rel_base
        if rel_base:
            entries.append((base, rel_base, True))
        for name in files:
            rel = (rel_base + "/" + name) if rel_base else name
            entries.append((os.path.join(base, name), rel, False))
    entries.sort(key=lambda entry: entry[1])
    with tarfile.open(out, "w:gz", compresslevel=6, format=tarfile.PAX_FORMAT) as tf:
        root_info = tarfile.TarInfo(NAME)
        root_info.type = tarfile.DIRTYPE
        root_info.mode = 0o755
        root_info.mtime = now
        tf.addfile(root_info)
        for full, rel, is_dir in entries:
            info = tarfile.TarInfo(NAME + "/" + rel)
            info.uid = 0
            info.gid = 0
            info.uname = "root"
            info.gname = "root"
            info.mtime = now
            if is_dir:
                info.type = tarfile.DIRTYPE
                info.mode = 0o755
                tf.addfile(info)
            else:
                info.type = tarfile.REGTYPE
                info.mode = 0o755 if rel in EXEC_FILES else 0o644
                info.size = os.path.getsize(full)
                with open(full, "rb") as f:
                    tf.addfile(info, f)
    digest = hashlib.sha256()
    with open(out, "rb") as f:
        while True:
            chunk = f.read(4 * 1024 * 1024)
            if not chunk:
                break
            digest.update(chunk)
    hexdigest = digest.hexdigest()
    with open(sums, "w", encoding="ascii", newline="\n") as f:
        f.write(f"{hexdigest}  {os.path.basename(out)}\n")
    print("wrote", out, os.path.getsize(out), "bytes")
    print("sha256", hexdigest)


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--binary", required=True, help="path to the Linux x86_64 mikeyomi executable")
    parser.add_argument("--models", help="translation models directory to bundle (default: ./models)")
    parser.add_argument("--suwayomi-tarball", help="official Suwayomi-Server-v2.4.2373-linux-x64.tar.gz (for the Linux JRE)")
    parser.add_argument("--jre-from", help="existing Linux JRE directory (used with --skip-bridge-populate)")
    parser.add_argument("--skip-bridge-populate", action="store_true", help="reuse in-tree bridge/ built on Linux")
    args = parser.parse_args()
    if args.skip_bridge_populate and not args.jre_from:
        parser.error("--jre-from is required with --skip-bridge-populate")
    root = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
    args.binary = os.path.abspath(args.binary)
    if not os.path.isfile(args.binary):
        raise SystemExit(f"missing Linux binary: {args.binary}")
    dist = os.path.join(root, "dist")
    stage_parent = os.path.join(dist, "linux")
    stage = os.path.join(stage_parent, NAME)
    os.makedirs(stage_parent, exist_ok=True)
    build_stage(root, stage, args)
    build_tar(stage, os.path.join(dist, f"{NAME}-{VERSION}.tar.gz"), os.path.join(dist, f"{NAME}-{VERSION}-SHA256SUMS.txt"))


if __name__ == "__main__":
    main()

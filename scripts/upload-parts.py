"""Puts a model folder on Projord's download server (builds.projord.com) the way Panoram's
parts downloader (src/fetch.rs) reads it: files over 256 MB in 256 MB parts, small files whole,
and manifest.json last, listing each file's size and SHA-256 and each part's.

    python scripts/upload-parts.py <folder> models/<name> [--name N --license L --source URL] [--dry]

Uploads with wrangler from c:/laragon/www/projord-accounts (its login reaches the projord-builds
bucket), one object at a time; wrangler takes up to about 300 MB per object, hence the parts.
"""

import argparse, hashlib, json, os, subprocess, sys, tempfile

PART = 256 * 1024 * 1024
WRANGLER_DIR = "c:/laragon/www/projord-accounts"


def sha256(path, start=0, size=None):
    h = hashlib.sha256()
    with open(path, "rb") as f:
        f.seek(start)
        left = size if size is not None else os.path.getsize(path) - start
        while left > 0:
            b = f.read(min(1 << 20, left))
            if not b:
                break
            h.update(b)
            left -= len(b)
    return h.hexdigest()


def put(key, path, dry, cache="public, max-age=86400"):
    print(f"  {key} ({os.path.getsize(path):,} bytes)")
    if dry:
        return
    # wrangler's own script run by node, with no window of its own.
    wrangler = os.path.join(WRANGLER_DIR, "node_modules", "wrangler", "bin", "wrangler.js")
    cmd = ["node", wrangler, "r2", "object", "put", f"projord-builds/{key}", "--file", os.path.abspath(path), "--remote", "--cache-control", cache]
    flags = subprocess.CREATE_NO_WINDOW if os.name == "nt" else 0
    subprocess.run(cmd, cwd=WRANGLER_DIR, check=True, creationflags=flags)


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("folder")
    ap.add_argument("prefix", help="e.g. models/kokoro-82m-panoram")
    ap.add_argument("--name")
    ap.add_argument("--license")
    ap.add_argument("--source")
    ap.add_argument("--dry", action="store_true")
    a = ap.parse_args()
    files = []
    tmp = tempfile.mkdtemp()
    for name in sorted(os.listdir(a.folder)):
        path = os.path.join(a.folder, name)
        if not os.path.isfile(path) or name == "manifest.json":
            continue
        size = os.path.getsize(path)
        entry = {"name": name, "size": size, "sha256": sha256(path), "parts": []}
        if size > PART:
            with open(path, "rb") as f:
                for i, start in enumerate(range(0, size, PART)):
                    pname = f"{name}.part-{i:03d}"
                    ppath = os.path.join(tmp, pname)
                    with open(ppath, "wb") as out:
                        out.write(f.read(PART))
                    entry["parts"].append({"name": pname, "size": os.path.getsize(ppath), "sha256": sha256(ppath)})
                    put(f"{a.prefix}/{pname}", ppath, a.dry)
                    os.remove(ppath)
        else:
            put(f"{a.prefix}/{name}", path, a.dry)
        files.append(entry)
    manifest = {k: v for k, v in (("name", a.name), ("license", a.license), ("source", a.source)) if v}
    manifest["files"] = files
    mpath = os.path.join(tmp, "manifest.json")
    with open(mpath, "w", newline="\n") as f:
        json.dump(manifest, f, indent=1)
        f.write("\n")
    # Last, so it never lists a file that isn't there. Cached for minutes, the files for a day:
    # a file swapped under the same name reaches everyone within a day (or purge the cache).
    put(f"{a.prefix}/manifest.json", mpath, a.dry, "public, max-age=300")
    print(json.dumps(manifest, indent=1))


if __name__ == "__main__":
    sys.exit(main())

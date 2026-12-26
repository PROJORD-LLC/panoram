"""Names that stay private (listed in the private docs repo, never here) don't appear in this public
repo's files, except licence and notice files and the private allowlist (path, or a folder ending in
/, then a tab and the reason).

    python scripts/private-names.py NAMES_FILE ALLOW_FILE

Plain Python, no packages. Does nothing where the private list isn't on this computer.
"""
import subprocess
import sys
from pathlib import Path

SKIP = ("LICENSE", "NOTICE", "THIRD-PARTY", "notices/")


def main(names_file: str, allow_file: str) -> int:
    try:
        names = [w.strip().lower() for w in Path(names_file).read_text(encoding="utf-8").splitlines()
                 if w.strip() and not w.startswith("#")]
    except OSError:
        return 0
    try:
        allow = [l.split("\t", 1)[0].strip() for l in Path(allow_file).read_text(encoding="utf-8").splitlines()
                 if l.strip() and not l.startswith("#")]
    except OSError:
        allow = []
    kw = {"creationflags": 0x08000000} if sys.platform == "win32" else {}  # no window (owner's rule)
    files = subprocess.run(["git", "ls-files", "-z"], capture_output=True, **kw).stdout.decode("utf-8", "replace").split("\0")
    found = []
    for f in filter(None, files):
        if any(s in f for s in SKIP) or any(f == a or (a.endswith("/") and f.startswith(a)) for a in allow):
            continue
        try:
            text = Path(f).read_text(encoding="utf-8").lower()
        except (OSError, UnicodeDecodeError):
            continue  # binary
        for n, line in enumerate(text.splitlines(), 1):
            if any(w in line for w in names):
                found.append(f"{f}:{n}")
    if found:
        print("These files name a word on the private names list (this repo is public):", file=sys.stderr)
        print("\n".join(f"  {x}" for x in found[:20]), file=sys.stderr)
        print("Reword them, or add the file to docs/private-names-allow.txt with the reason.", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main(*sys.argv[1:3]))

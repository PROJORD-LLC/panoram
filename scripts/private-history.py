"""Names that stay private (the private docs repo's list) aren't added by any commit a push sends,
not only absent from its last commit's files: a branch made before Panoram's history was rewritten
(Dec 26, 2026) would bring them back. Licence and notice files may name them.

    git's pre-push refs on stdin | python scripts/private-history.py NAMES_FILE

Plain Python, no packages. Does nothing where the private list isn't on this computer.
"""
import subprocess
import sys
from pathlib import Path

ZERO = "0" * 40
SKIP = (":!THIRD-PARTY-NOTICES.txt", ":!notices", ":!**/LICENSE*", ":!**/LICENCE*", ":!**/NOTICE*",
        ":!LICENSE*", ":!NOTICE*")
KW = {"creationflags": 0x08000000} if sys.platform == "win32" else {}  # no window (owner's rule)


def main(names_file: str) -> int:
    try:
        names = [w.strip().lower() for w in Path(names_file).read_text(encoding="utf-8").splitlines()
                 if w.strip() and not w.startswith("#")]
    except OSError:
        return 0
    if not names:
        return 0
    bad = []
    for line in sys.stdin.read().splitlines():
        parts = line.split()
        if len(parts) < 4 or parts[1] == ZERO:
            continue
        local, remote = parts[1], parts[3]
        rng = [local, "--not", "--remotes=origin"] if remote == ZERO else [f"{remote}..{local}"]
        out = subprocess.run(["git", "log", "-p", "--format=commit %h", *rng, "--", ".", *SKIP],
                             capture_output=True, **KW).stdout.decode("utf-8", "replace")
        commit = ""
        for row in out.splitlines():
            if row.startswith("commit "):
                commit = row[7:]
            elif row.startswith("+") and not row.startswith("+++") and any(n in row.lower() for n in names):
                bad.append(commit)
    if bad:
        seen = sorted(set(bad))
        print(f"Push refused: {len(seen)} commit(s) add a private name (docs/private-names.txt): {', '.join(seen[:10])}.\n"
              "If this branch was made before Panoram's history was rewritten (Dec 26, 2026), rebase your own commits\n"
              "onto the new origin/main: git rebase --onto origin/main <the old main it started from> <branch>.\n"
              "Otherwise take the name out of the change.", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1]))

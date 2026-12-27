"""Commit rules checked on every push (pre-push hook) and on GitHub, so they hold without anyone
remembering them. The same file runs in projord-ai and Panoram, set by its arguments:

- a subject line of at most 72 characters (detail goes in the body);
- no attribution lines (Co-Authored-By Claude, "Generated with Claude");
- a push whose commits touch the files that can make Panoram's legal pages wrong (--legal, a regex
  on paths) carries a `Legal-check:` line in one of its commits: the pages and versions changed, or
  "none" and why (--legal-only checks just that, for a release's range since the last tag);
- (--facts) a commit changing the open model's sentences (descriptions/, the look and sound facts)
  or CHECKED_TOOLS carries `Written-by: Gate's open model`, which only Gate's publish step writes;
- (--forbid WORD, or --forbid-file with one per line) no commit message names WORD (in a public
  repo, names that stay private; the list itself lives in a private repo).

    pre-push:  python commit_rules.py --pre-push [options] < (git's pre-push lines)
    GitHub:    python commit_rules.py --range BASE..HEAD [options]

Plain Python, no packages.
"""

from __future__ import annotations

import argparse
import re
import subprocess
import sys

ZERO = "0" * 40
SUBJECT_MAX = 72
ATTRIBUTION = re.compile(r"co-authored-by:.*(claude|anthropic)|generated with .*claude|\U0001F916", re.I)
LEGAL_LINE = re.compile(r"^Legal-check:\s*(\S.{2,})$", re.M)
WRITTEN_BY = "Written-by: Gate's open model"
FACTS = re.compile(r"^(descriptions/|assets/looks/facts\.json$|assets/sounds/facts\.json$)")


def git(*args) -> str:
    kw = {"creationflags": 0x08000000} if sys.platform == "win32" else {}  # no window (owner's rule)
    return subprocess.run(["git", *args], capture_output=True, text=True, encoding="utf-8", errors="replace", **kw).stdout


def commits(rng: str) -> list[str]:
    return [c for c in git("rev-list", "--no-merges", *rng.split()).split() if c]


def message(sha: str) -> str:
    return git("log", "-1", "--format=%B", sha)


def files(sha: str) -> list[str]:
    return [f for f in git("diff-tree", "--no-commit-id", "--name-only", "-r", sha).splitlines() if f]


def touches_checked_tools(sha: str) -> bool:
    diff = git("show", "--format=", sha, "--", "src/about.rs")
    return any(l[:1] in "+-" and "CHECKED_TOOLS" in l and not l.startswith(("+++", "---")) for l in diff.splitlines())


def problems(shas: list[str], legal: str | None, facts: bool, forbid: list[str], legal_only: bool = False) -> list[str]:
    bad, legal_hit, legal_ok = [], [], False
    legal_re = re.compile(legal) if legal else None
    for sha in shas:
        msg = message(sha)
        subject = msg.splitlines()[0] if msg.strip() else ""
        short = f"{sha[:7]} \"{subject[:60]}\""
        bare = re.sub(r"\s*\[platform-test\].*$", "", subject)  # Panoram's test marker isn't prose
        changed = files(sha)
        if legal_re and any(legal_re.search(f) for f in changed):
            legal_hit.append(short)
        if LEGAL_LINE.search(msg):
            legal_ok = True
        if legal_only:
            continue  # a release's range: each commit's own rules were checked when it was pushed
        if len(bare) > SUBJECT_MAX:
            bad.append(f"{short}: the subject is {len(bare)} characters; keep it to {SUBJECT_MAX} and put detail in the body")
        if ATTRIBUTION.search(msg):
            bad.append(f"{short}: has an attribution line; commits carry none")
        for w in forbid:
            if re.search(re.escape(w), msg, re.I):
                bad.append(f"{short}: names a word on the private names list; this repo is public")
        if facts and (any(FACTS.search(f) for f in changed) or ("src/about.rs" in changed and touches_checked_tools(sha))):
            if WRITTEN_BY not in msg:
                bad.append(f"{short}: changes the open model's sentences or CHECKED_TOOLS; only Gate's publish step does "
                           f"(its commits say \"{WRITTEN_BY}\"). Leave them to it: python -m steer.publish --dry-run in projord-ai")
    if legal_hit and not legal_ok:
        bad.append("these commits touch files that can make Panoram's legal pages wrong, and none carries a Legal-check line:\n"
                   + "\n".join(f"      {s}" for s in legal_hit[:10])
                   + "\n    Run the legal check (Panoram's CLAUDE.md, \"Legal check\"), then add a line to a commit in this push:\n"
                     "      Legal-check: privacy v7 updated (what changed)   or   Legal-check: none, <why>\n"
                     "    e.g. git commit --allow-empty -m \"Legal check for the commits above\" -m \"Legal-check: none, ...\"")
    return bad


def pre_push_ranges(lines) -> list[str]:
    out = []
    for line in lines:
        parts = line.split()
        if len(parts) != 4:
            continue
        local_ref, local_sha, remote_ref, remote_sha = parts
        if local_sha == ZERO:
            continue  # a deletion
        out.append(f"{local_sha} --not --remotes=origin" if remote_sha == ZERO else f"{remote_sha}..{local_sha}")
    return out


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--pre-push", action="store_true")
    ap.add_argument("--range")
    ap.add_argument("--legal", help="regex on changed paths that need a Legal-check line")
    ap.add_argument("--facts", action="store_true")
    ap.add_argument("--legal-only", action="store_true", help="check only the Legal-check line (a release's range)")
    ap.add_argument("--forbid", action="append", default=[])
    ap.add_argument("--forbid-file")
    a = ap.parse_args()
    if a.forbid_file:
        try:
            with open(a.forbid_file, encoding="utf-8") as f:
                a.forbid += [w.strip() for w in f if w.strip() and not w.startswith("#")]
        except OSError:
            pass  # the private list isn't on this computer
    ranges = pre_push_ranges(sys.stdin) if a.pre_push else [a.range] if a.range else []
    shas = list(dict.fromkeys(s for r in ranges for s in commits(r)))
    bad = problems(shas, a.legal, a.facts, a.forbid, a.legal_only)
    if bad:
        print("Commit rules failed:\n" + "\n".join(f"- {b}" for b in bad), file=sys.stderr)
        print("\nFix the commits (git commit --amend for the last one), then push again.", file=sys.stderr)
        return 1
    print(f"Commit rules passed ({len(shas)} commit(s)).")
    return 0


if __name__ == "__main__":
    sys.exit(main())

#!/usr/bin/env bash
# Builds the game widgets (src/games) alone for WebAssembly, as they'd ship as sandboxed modules,
# checks the module imports nothing (so it can reach no file, network, audio or clock: everything
# it gets comes through its exports' arguments), runs their tests natively on their own, and
# prints the module's size.
set -euo pipefail
cd "$(dirname "$0")/../games-wasm"
rustup target list --installed | grep -q wasm32-unknown-unknown || rustup target add wasm32-unknown-unknown
cargo build --release --target wasm32-unknown-unknown -j "${JOBS:-4}"
wasm=target/wasm32-unknown-unknown/release/panoram_games.wasm
py=python3; "$py" --version >/dev/null 2>&1 || py=python
"$py" - "$wasm" <<'PY'
import sys
b = open(sys.argv[1], "rb").read()
def leb(i):
    r = s = 0
    while True:
        x = b[i]; i += 1; r |= (x & 0x7F) << s; s += 7
        if x < 0x80:
            return r, i
assert b[:4] == b"\0asm", "not a wasm module"
i = 8
while i < len(b):
    sid = b[i]; n, i = leb(i + 1)
    if sid == 2:
        count, _ = leb(i)
        sys.exit(f"the games' module imports {count} things: it must import nothing")
    i += n
print("imports: none")
PY
cargo test --release -j "${JOBS:-4}" "$@"
ls -l "$wasm"

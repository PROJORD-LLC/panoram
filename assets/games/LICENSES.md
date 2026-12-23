# Game widgets: what they're made of

Solitaire and pool (src/games) carry no image or texture files: everything is drawn by Projord's
own code when the game runs. Their sounds are synthesized by Projord's own code too, and ship in
each game's first-use pack, not in Panoram:

| Part | Made by | Licence |
|---|---|---|
| Card faces, card back, suit shapes | `src/games/solitaire/draw.rs` | Projord's own |
| Court-card pictures (crown, sparkles, bolt) | Projord's icon set, `assets/projord-look.json` | Projord's own |
| Table cloth, wood grain, cushions, pockets | `src/games/pool/draw.rs` (procedural noise) | Projord's own |
| Balls, cue, aiming guide | `src/games/pool/draw.rs` | Projord's own |
| Colours | Projord's look, `assets/projord-look.json` | Projord's own |
| Solitaire's sounds: snap, flip, shuffle, win | Synthesized from sine waves and fixed-seed noise, `games-wasm/examples/sounds.rs` | Projord's own |
| Pool's sounds: cue, clack, cushion, pocket, win, lose | Synthesized the same way, `games-wasm/examples/sounds.rs` | Projord's own |
| Ranks, numbers, time and moves | Inter SemiBold, `assets/fonts/Inter-SemiBold.ttf`, drawn by Panoram | SIL Open Font License 1.1 (`assets/fonts/Inter-LICENSE.txt`) |

No asset was downloaded from the internet for them (checked Dec 23, 2026). If one is added, list
it here with its source address, licence and the date, and prefer CC0 (Poly Haven, ambientCG,
Kenney).

The game sounds are plain game sounds that belong to each game (owner, Dec 23, 2026), not
Panoram's sounds, so they aren't Daisy Bell pieces and aren't in src/chime.rs. They contain no
recordings or samples from anywhere. To remake them: `cd games-wasm && cargo run --release
--example sounds -- <folder>` (the same files every time), then upload `<folder>/solitaire/*` and
`<folder>/pool/*` to `widgets/solitaire/` and `widgets/pool/` on Projord's download server.

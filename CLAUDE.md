# CLAUDE.md

Guidance for Claude Code when working in this repository.

## Legal check

Panoram's legal pages live on projord.com, in the `projord` repo (`c:\laragon\www\projord`):

| Page | File in the projord repo | Accepted in Panoram through |
|---|---|---|
| projord.com/panoram/terms | `public/pages/panoram/terms.html` | `config::TERMS_VERSION`, `config::TERMS_URL` |
| projord.com/panoram/privacy | `public/pages/panoram/privacy.html` | `config::TERMS_VERSION`, `config::PRIVACY_URL` |
| projord.com/panoram/tester-terms | `public/pages/panoram/tester-terms.html` (source: `docs/tester-terms.md` here) | `tester::TERMS_VERSION` and `TERMS_VERSION` in `cloud/tester/src/index.js`, raised together |

projord.com/terms and projord.com/privacy cover the website only, not Panoram.

**Run a legal check on every change that might make any of these pages wrong or incomplete.** Don't
wait to be asked. Changes that need one include:

- what Panoram records, collects, sends or stores, where it goes (Projord, an AI service, any
  other company), and how long it's kept;
- how data is deleted, or what "Delete my data", leaving the Training Program or a setting does;
- a new service or provider Panoram or the trainer talks to (storage, training, downloads, analytics);
- what Panoram does on the computer beyond what the terms describe (for example, loading into
  other programs or games, or playing them on its own);
- who can use a feature (age, country), payment, or anything a page promises the user.

The files that usually carry such changes are `telemetry.rs`, `tester.rs`, `recorder.rs`,
`logs.rs`, `lessons.rs`, `usage.rs`, `updater.rs`, `llm.rs`, `screen.rs`, `ingame.rs`, `skill.rs`,
`whisper.rs`, `models.rs`, `config.rs`, `overlay-hook/`, `cloud/` and `training/`. The `legal check`
workflow warns when a push touches them, but the check is about the behaviour, wherever it changed.

The check:

1. Read the pages above and find each sentence the change makes wrong, and anything it adds that
   isn't covered.
2. Update the page in the projord repo (and `docs/tester-terms.md` for the Training Program),
   with the "Updated" date. Keep the wording plain, matching the rest of the page.
3. If the change is material (users would want to know before agreeing), raise the matching
   `TERMS_VERSION` so every copy asks again, in the same release as the change.
4. Publish the wording no later than the release that ships the behaviour, not before it.
5. Tell the user what changed and that it hasn't been reviewed by a lawyer.

If a change needs none of this, say so in one line when reporting the change.

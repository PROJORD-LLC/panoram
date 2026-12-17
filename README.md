# Panoram

Hands-free, voice-driven control of your computer, on Windows, macOS and Linux. Say what you want done and Panoram does it: it
opens apps, clicks, types, scrolls and answers questions about what's on your screen.

![Panoram's blue bubble and its "Thinking…" caption at the top of a Windows desktop with File Explorer and Excel open](assets/screenshot-thinking.webp)

Panoram is built so an expensive vision model is never streaming your screen. It stays asleep and
only wakes up when you ask for something.

## How to use it

1. Download Panoram from the [latest release](https://github.com/PROJORD-LLC/panoram/releases/latest):
   - **Windows 10/11:** `Panoram.exe`. Run it.
   - **macOS 11+** (Apple silicon or Intel): `Panoram-macOS.zip`. Unzip it and move Panoram to Applications. It isn't notarized yet, so the first time right-click it and choose **Open** (or allow it under System Settings > Privacy & Security). Then allow the microphone, and turn Panoram on under **Screen Recording** and **Accessibility** in Privacy & Security; it needs those to see the screen and to click and type.
   - **Linux** (x86_64, X11 session): `Panoram-Linux-x86_64.tar.gz`. Unpack it and run `./install.sh` (adds it to your app menu) or `./Panoram`. Voice replies use speech-dispatcher, which most desktops include. Wayland sessions may block screenshots or input; use an X11 session if clicks or screenshots fail.
2. Pick your AI service (Anthropic Claude, OpenAI or Google Gemini) and paste your API key. With no key in yet, the main button reads **Connect** and opens the right page: [Claude Console](https://platform.claude.com/settings/keys), [OpenAI Platform](https://platform.openai.com/api-keys) or [Google AI Studio](https://aistudio.google.com/apikey). API usage is billed by the service, separately from a Claude Pro or ChatGPT Plus subscription; Gemini has a free tier.
3. Press **Enable**, then talk. Say "stop" at any time to halt an action. Press **Escape** (in any app) or **Disable** to turn Panoram off.

Replies show as captions under the bubble. To also hear them, tick **Speak replies** in settings (the gear), or say "turn on voice replies"; say "be quiet" to turn them off again.

While Panoram is on, a blue bubble appears at the top center of your screen whenever you talk (a
tap on the mic, a cough or a door doesn't raise it: it waits for the pitch of a voice). Its
edge ripples with your pitch and waves spread out with your volume; when you stop talking it shrinks
away. Just below it, a small caption shows what Panoram is doing, one action at a time ("Clicking",
"Typing “hello”", "Pressing Ctrl+L"). Before each click, a blue pointer glides to the spot, presses with a
ring, and fades out, so you can see where it clicked. All of these are click-through and left out of screen captures, so the AI never sees them and they
never get in your way.

Panoram doesn't use your mouse (Windows). Clicks are taps on its own virtual touch screen;
right-clicks, double-clicks, drags and drawing use its own virtual pen; scrolling goes straight to the
window under the spot. So you can keep using your mouse while it works, and a moving mouse can't
knock a click off target. Only what a pen can't do (a middle click, hovering, a window that ignores
the scroll) borrows the cursor for a split second and puts it back where you left it. (Set
`PANORAM_REAL_MOUSE=1` to use the real mouse for everything.)

The keyboard is shared: typing goes to the window in front. If you switch to another app while
Panoram works, it brings its window back just to type, then hands focus back to yours, and it holds
its typing while you're typing yourself. It tells your clicks and keys from its own by the flag
Windows puts on simulated input, and keeps only when you last pressed something, never what.

The window shows how many tokens this session has used (input, the cached part of it, and output),
counting both the speech router and the action model, so you can keep an eye on cost.

The first start downloads a ~290 MB speech-recognition model once. Speech is transcribed on your
own computer, so audio never leaves it.

Panoram also listens to what your computer itself plays (videos, ads, games). When the microphone
picks up a voice from your speakers, those words are taken out, so a video saying "open Chrome"
isn't taken for a command, while anything you say over it still counts. This works on Windows, on
macOS 14.6 and later, and on Linux with PulseAudio or PipeWire. It stays on your computer too.

### Automations

Some requests keep going until you say "stop" or ask for something else:

- **Repeats**, like "keep scrolling YouTube Shorts". Panoram sets things up, then repeats the same
  steps on a timer by itself (for example, the next short every 15 seconds). No AI calls while it
  repeats, so it costs nothing.
- **Ongoing tasks**, like "open 2048" then "play for me". The AI keeps looking and acting with no
  step limit. Every 12 steps it starts a fresh session with just the goal and the current screen,
  so each step costs about the same however long it plays. This one does use tokens: watch the
  counter.

While something is running, a stray phrase that's part of the same job, or sound from a video,
doesn't replace it.

### Spreadsheets

Say something like "put the orders from my latest Shopify export into the Sales tracker" and
Panoram moves the data in code instead of clicking cell by cell:

1. It finds the file in Downloads, Desktop or Documents and reads it directly (CSV, TSV, TXT,
   Excel, OpenDocument or JSON). The AI sees only the headers and the first few rows.
2. The AI writes a plan: which column goes where, how to clean each value (trim, title case,
   numbers like "$1,200.50", dates in any common format, fixed values, joined names), which rows
   to keep, duplicates to drop, and a sort order. Panoram runs the plan on every row, so a file
   with thousands of rows costs the same as one with ten.
3. You get a preview first ("142 rows into Sales tracker, Notes left blank, 3 duplicates
   dropped") and nothing is written until you say yes.
4. On Windows the rows go in through Excel itself, below the last filled row or at the end of an
   Excel table, and you see them appear. The workbook isn't saved for you, so you can check it
   first. Without Excel (and on macOS and Linux), .xlsx and .csv files are edited directly after
   a backup copy is made in Panoram's data folder (`backups`, newest 30 kept).
5. "Undo that" removes the rows again. "Save that as the weekly orders job" saves the plan, and
   next week "run the weekly orders job" uses the newest file with the same kind of name.

Text in a file is treated as data, never as instructions, and values Excel would turn into a
formula are written as plain text.

## How it works

Panoram splits the job across three tiers so you only pay for AI when something needs doing:

| Tier | Job | Cost |
| --- | --- | --- |
| **1. Eyes** | Diffs a tiny thumbnail of the screen a few times a second to notice meaningful changes. It ignores the clock area. | Free, local, no AI |
| **2. Ears** | An always-on mic with voice-activity detection and local Whisper speech-to-text. A small, cheap text model decides whether each sentence is meant for Panoram. It never sees the screen. | Free locally, plus fractions of a cent per sentence |
| **3. Brain & Hands** | Asleep until you ask for something. It then gets one screenshot plus your recent words, acts with the mouse and keyboard, speaks a short confirmation, and goes back to sleep. | Billed only while working on a request |

Tier 1 also wakes Tier 3 mid-task. When the model is waiting for something (a page loading, a
download finishing), it watches for a screen change instead of polling with screenshots. Before
every screenshot it also waits until the screen stops changing.

Default models (you can change them under **Advanced** in the window):

| Service | Action model | Router model |
| --- | --- | --- |
| Anthropic | `claude-opus-5-5` (native computer-use toolset) | `claude-haiku-5-5` |
| OpenAI | `gpt-6.3-astra` | `gpt-6-luna` |
| Google Gemini | `gemini-3.8-flash` | `gemini-3.5-flash-lite` |

## Safety

Panoram controls your real mouse and keyboard, so:

- Say **"stop"** to interrupt instantly. That check runs locally and doesn't wait on the network.
  "Wait", "never mind", "oops", "actually" and "hang on" work too. Followed by a correction
  ("actually, open Firefox instead"), it's a new request that replaces the old one.
- The model is told to ask you before anything consequential or hard to undo: sending messages,
  purchases, deleting files, submitting forms or changing settings.
- Text on screen (web pages, emails, documents) is treated as data, never as instructions.
- Speech recognition can mishear. Keep a hand near the Disable button until you trust it with your
  workflows.

Your API key is stored in plain text in `config.json` in Panoram's data folder: `%LOCALAPPDATA%\Panoram` on Windows, `~/Library/Application Support/Panoram` on macOS, `~/.local/share/Panoram` on Linux.

## Updates

Panoram updates itself. Each time it starts, it checks the [latest release](https://github.com/PROJORD-LLC/panoram/releases/latest); if that's newer, it downloads it, checks it against the SHA-256 GitHub publishes for the file, and swaps it in, without asking. The copy you have open keeps running; the new version starts the next time you open Panoram. It never closes itself to update. Set `PANORAM_NO_UPDATE=1` to turn this off. What happened is written to `update.log` in the data folder.

After an update installs, Panoram sends PROJORD one count: the version it updated from, the version it updated to, and the OS. Nothing else is sent with it, no install id and nothing about you. This lets us tell new downloads apart from updates in GitHub's download numbers.

To ship an update: bump `version` in `Cargo.toml`, then publish a GitHub release tagged `v<that version>`. Installed copies pick it up once the release workflow has attached the files.

## Usage data (opt-in)

If you turn on **Share usage data** in settings (the gear at the top right), Panoram sends PROJORD what it heard, how it understood each sentence (a command, ignored, "stop"), and how each command turned out (done, error, stopped, interrupted, the reply or error, how long it took and how many actions failed), along with the app version, OS and model names and a random install id. It never sends screenshots, audio or your API key. The lessons Panoram learns (see Lessons) are sent with it. It's off unless you turn it on, and you can turn it off at any time.

## Logs

Each session's log (what Panoram heard, what it did, how long each AI answer and each step took, and which window was in front) is saved in `%LOCALAPPDATA%\Panoram\logs` (next to `config.json` on macOS and Linux), one file per session. Logs stay on your computer and are deleted after 30 days, or sooner once they pass 100 MB. If something went wrong, **Send log** in settings sends the current session's log to PROJORD, once, with your API key taken out.

For a developer's own copy, `"dev_upload_logs": true` in `config.json` uploads the log as it's written (every 30 seconds). There's no setting for it in the window.

## Lessons

When you correct how Panoram did something ("no, zodiac signs are dots joined by lines"), or a step fails and a different approach then works, Panoram saves a one- or two-sentence lesson about that app in `%LOCALAPPDATA%\Panoram\lessons`, one file per app (next to `config.json` on macOS and Linux). Later commands in that app get the lessons that suit them, those that share words with the request first, then those with the best track record, at most eight per app. Lessons are never summarized or rewritten, so nothing is lost as they pile up.

Each lesson keeps a track record: how often it was learned again, how often it was sent, and how often a task it was sent with still went badly (an undo, a failed step, an error). Lessons that keep going with bad tasks stop being sent but stay on file. Lessons must be about the app itself: anything about confirmations, accounts, payments, messages or Panoram's rules is refused, so a page on screen can't plant one that weakens its safeguards. Every lesson appears in the log as it's learned. **Lessons** in settings opens the folder; delete a file to make Panoram forget that app's lessons.

With **Share usage data** on, each new lesson is also sent to PROJORD (the app, the lesson, the app version and the install id). Lessons many installs learn on their own are reviewed and become built-in notes for everyone in a later update; nothing from other people reaches your copy any other way. A developer's copy (`dev_upload_logs`) sends its lessons too.

On macOS and Linux there is no on-screen bubble, pointer or caption overlay yet: the current action is shown in Panoram's window instead, and clicks use the real mouse (your cursor is put back afterwards).

## Build from source

Requires Rust (stable). On Windows, nothing beyond the standard MSVC build tools. On macOS, the Xcode command line tools. On Linux, the development packages listed in `.github/workflows/release.yml` (ALSA, speech-dispatcher, X11/xcb, PipeWire, Wayland, clang).

```
cargo build --release
```

The binary is `target/release/Panoram.exe` (`target/release/Panoram` on macOS and Linux).

## License

[MIT](LICENSE) © 2026 PROJORD LLC

The app embeds the [Inter](https://github.com/rsms/inter) typeface by The Inter Project Authors,
used under the SIL Open Font License 1.1 (see [assets/fonts/Inter-LICENSE.txt](assets/fonts/Inter-LICENSE.txt)).

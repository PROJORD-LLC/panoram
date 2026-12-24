# Panoram

Panoram is a free app that lets you use your computer by talking to it. Say what you want done and
Panoram does the clicking, typing and scrolling for you, and answers questions about what's on your
screen. It runs on Windows 10 and 11, Mac and Linux, and it's made by PROJORD.

![Panoram's blue bubble and its "Thinking…" caption at the top of a desktop with a folder of files and a spreadsheet open](assets/screenshot-thinking.webp)

## Get started

1. Download Panoram from the [latest release](https://github.com/PROJORD-LLC/panoram/releases/latest):
   - **Windows 10 or 11:** `Panoram.exe`. Open it.
   - **Mac** (macOS 11 or later, any Mac): `Panoram-macOS.zip`. Unzip it, move Panoram to
     Applications and open it. Allow the microphone when asked, then turn Panoram on under
     **Screen Recording** and **Accessibility** in System Settings > Privacy & Security, so it can
     see the screen, click and type.
   - **Linux** (64-bit PC): `Panoram-Linux-x86_64.tar.gz`. Unpack it, then run `./install.sh` to add
     it to your app menu, or `./Panoram` to start it. Spoken replies use speech-dispatcher, which
     most Linux desktops include. Panoram works best in an X11 session: if clicks or screenshots
     fail, log in with X11 in place of Wayland.
2. Open Panoram, accept the terms, and choose whether to share usage data. It starts switched off.
3. Pick the AI Panoram talks to:
   - **Claude, ChatGPT or Gemini.** Paste in a key from that company. A key (they call it an "API
     key") is a long code that lets Panoram use your account, and it's how the company bills you for
     what you use. Press **Connect** and Panoram opens the page where you make one:
     [Claude Console](https://platform.claude.com/settings/keys),
     [OpenAI Platform](https://platform.openai.com/api-keys) (for ChatGPT's maker) or
     [Google AI Studio](https://aistudio.google.com/apikey). A Claude Pro or ChatGPT Plus
     subscription is billed separately, so add credit or a payment method on that page. Gemini has a
     free tier.
   - **OpenRouter.** One key that reaches AI from many companies, from
     [OpenRouter](https://openrouter.ai/settings/keys). A few of its free choices work without
     credit, with a daily limit.
   - **On this computer (free).** Panoram offers to download a free AI (open-model 4B, about 3.4 GB)
     and the program that runs it, then starts it for you. If you already run Ollama, LM Studio or
     llama.cpp, it uses that instead. It costs nothing and keeps everything on your computer. It
     needs 8 GB of memory, it's slow without a graphics card of its own, and it's less accurate than
     the online services. Not on Intel Macs yet.
4. Press **Enable** and start talking. Press **Disable** when you're done.

The download from projord.com includes Pano's voice and its speech engine, so Panoram hears and
speaks from the first start, even offline. Updates leave them out, and Panoram downloads them again
only when they change.

## How to use it

Talk to it the way you'd talk to someone sitting at your desk: "open Spotify", "go to YouTube",
"scroll down", "click the first result", "type hello", "what does this error say?". "Hey Panoram",
"please" and "can you" are all optional. Follow-ups work for as long as you stay on the same
topic: "a little more", "and what about tomorrow?", "do the same for the other window". One request
can mix asking and doing: "open Spotify and tell me what's playing".

Replies show as short captions. To hear them out loud, tick **Speak replies** in settings (the
gear) or say "turn on voice replies"; say "be quiet" to switch them off again. The chat button next
to the gear shows the whole conversation.

On Windows, a blue bubble appears at the top center of your screen while you talk and ripples with
your voice. A small caption under it shows what Panoram is doing ("Clicking", "Typing “hello”"), and
a blue pointer glides to each spot just before Panoram clicks there. Your clicks pass straight
through all of these, and they're left out of the screenshots the AI sees. On Mac and Linux, what
Panoram is doing shows in its window.

On Windows, Panoram clicks with its own virtual touch screen and pen, so you can keep using your
mouse while it works. For the few things a pen can't do (a middle click, hovering), it borrows your
pointer for a split second and puts it back. The keyboard is shared: Panoram types into the window
it's working in, and holds its typing while you're typing yourself. On Mac and Linux, Panoram moves
your mouse pointer to click.

Panoram also hears what your computer plays (videos, games, its own voice) and takes those words
out, so a video saying "open Chrome" goes right past it while what you say still counts. This works
on Windows, on macOS 14.6 and later, and on Linux with PulseAudio or PipeWire.

### Ongoing jobs

Some requests keep going until you say "stop" or ask for something else:

- **Repeats**, like "keep scrolling YouTube Shorts". Panoram sets things up, then repeats the same
  steps on a timer by itself, which costs nothing.
- **Games and other ongoing tasks**, like "play 2048 for me". The AI keeps looking and acting until
  you say stop, so this one costs as it goes: keep an eye on the counter. In fast games, Panoram's own
  quick player presses the keys many times a second while the AI coaches it.

Every other request stops after at most 40 steps.

### Spreadsheets

Say something like "put the orders from my latest Shopify export into the Sales tracker". Panoram
finds the file in Downloads, Desktop or Documents (CSV, Excel, OpenDocument, JSON and text files),
works out which column goes where and how to tidy each value, then fills every row itself, so a file
with thousands of rows costs the same as one with ten. The AI sees only the column names and the
first few rows.

You get a preview first ("142 rows into Sales tracker, 3 duplicates dropped"), and nothing is
written until you say yes. On Windows with Excel, the rows go in through Excel and the workbook is
left unsaved so you can check it. Otherwise, .xlsx and .csv files are changed directly, after a
backup copy goes into the `backups` folder in Panoram's data folder (the newest 30 are kept).
Anything that Excel would turn into a formula goes in as plain text. "Undo that" takes the rows out
again, and "save that as the weekly orders job" lets you say "run the weekly orders job" next week.

### Coding with Claude Code

If you use Claude Code (Anthropic's coding assistant) and have a Claude key in Panoram, ask for
coding work ("fix the login bug in my project") and Panoram hands it to Claude Code, which works in
the background and is billed to your Claude key. Panoram tells you when it's done, and asks you first
before anything that deletes files, runs a program or gives something access.

## What it costs

Panoram is free. With Claude, ChatGPT, Gemini or OpenRouter, you pay that company for what you use;
an AI on your own computer costs nothing.

- Listening costs almost nothing. Your words are turned into text on your computer, and a small,
  cheap AI reads each sentence to decide whether it was meant for Panoram (plain commands like
  "scroll down" go straight through).
- Doing things costs a little. Each step of a task sends one screenshot to the AI.
- The Panoram window shows how much this session has used, with a dollar estimate for Claude and
  OpenRouter.

## Safety

Panoram works your real computer, so:

- Say **"stop"** to stop it at once. "Wait", "cancel", "never mind" and "hang on" work too. Panoram
  catches these on your computer, so they work instantly, even on slow internet. Followed by a
  correction ("actually, open Firefox"), it's a new request that replaces the old one.
- Press a key or click while it's working, and the task stops so you can take over; say "keep going"
  to let it carry on. Mouse movement, scrolling, Shift, Ctrl or Alt alone and volume keys leave it
  running. You can switch this off in settings ("Stop when I use the keyboard or mouse").
- Press **Escape** in any app, or **Disable**, to turn Panoram off.
- It asks you first before anything big or hard to undo: sending messages, posting, buying, deleting
  files, submitting forms, changing settings or accepting terms.
- It takes orders only from what you say. Text on screen or in files (web pages, emails, documents)
  is treated as information; if a page asks it to do something, Panoram tells you about it.
- Speech recognition can mishear. Keep a hand near **Disable** until you trust it with your work.

## Privacy: what stays on your computer and what's sent

- **Your voice stays on your computer.** Speech is turned into text there.
- **A voice print** is made only if you ask Pano to answer only your voice, and only where the law
  allows it: four sentences you read become a voice print in `voiceprint.json` on your computer,
  encrypted with a key in your computer's credential store, and never sent anywhere. Ask Pano to
  forget your voice and it's deleted at once.
- **Your screen:** while Panoram is on, it checks a tiny, low-detail copy of your screen a few times a
  second to notice changes, and that stays on your computer. Screenshots go only to the AI you
  picked, and only while it's working on something you asked for.
- **What you say, as text,** goes to the AI you picked when Panoram needs to tell whether a sentence
  was meant for it, and with each request, along with a list of your open windows and the lessons
  for the app you're using. With an AI on your own computer, all of this stays there.
- **Your key** is kept in your computer's credential store: Windows Credential Manager, the macOS
  Keychain, or your Linux system's keyring. On a Linux computer without a keyring, it's stored as
  plain text in `config.json` in `~/.local/share/Panoram`. Either way, anything running under your
  account can get to it, so protect that computer as you would a password.
- **Copy counts:** once you've accepted the terms, Panoram tells PROJORD when a copy runs for the first
  time and once on each day it's open. Each message carries only the app version and the operating
  system, with no ID, so they can't be linked to each other or to you.
- **Update counts:** after an update installs, Panoram tells PROJORD the old and new version numbers
  and the operating system, and nothing about you.
- **Share usage data** is your choice and starts switched off. Turned on (in settings), Panoram sends
  PROJORD what it heard, how it understood each sentence (a command, ignored, "stop"), and how each
  command turned out (done, error, stopped, the reply, how long it took and how many actions failed),
  with the app version, operating system, AI service and model names, and a random install ID. It
  also sends the lessons Panoram learns. Screenshots,
  audio and your key are never sent. **Delete my data** in settings deletes everything your copy sent.
- **Logs:** each session's log (what Panoram heard, what it did, how long each step took, and which
  window was in front) is saved in a `logs` folder in Panoram's data folder, and is deleted after 30
  days, or sooner once all the logs pass 100 MB. If something went wrong, **Send log** in settings
  sends the current session's log to PROJORD, once, with your key taken out.
- **Lessons:** when you correct how Panoram did something ("no, zodiac signs are dots joined by
  lines"), or a step fails and another way works, it saves a one- or two-sentence lesson about that
  app, one file per app, and uses the ones that fit later requests. Lessons are about using the app
  itself: any about confirmations, payments, passwords or Panoram's own rules are refused, so a page
  on screen can't weaken its safeguards. **Lessons** in settings opens the folder; delete a file to
  make Panoram forget that app's lessons.
- **The Training Program** is opt-in, for adults outside the EU, the UK and Switzerland. Members let
  Panoram record the window in front and the keys and mouse that go with it, and send the recordings
  to PROJORD to train Panoram. Password fields, password managers, private browser windows and
  programs you block are skipped. See the
  [Training Terms](https://www.projord.com/panoram/training-terms).

The full details are in the [Privacy Policy](https://www.projord.com/panoram/privacy) and the
[Terms of Use](https://www.projord.com/panoram/terms).

## Updates

Panoram keeps itself up to date. Each time it starts, it checks for a newer version, downloads it in
the background, checks that it's exactly the file PROJORD published, and puts it in place. The copy
you have open keeps running, and the new version starts the next time you open Panoram.

## For developers

### How it works

Panoram splits the work into three parts, so the expensive vision model runs only when there's a
request:

| Part | Job | Cost |
| --- | --- | --- |
| **Eyes** | Diffs a tiny grayscale thumbnail of the screen a few times a second to notice changes (`eyes.rs`). | Local, no AI |
| **Ears** | Always-on mic with energy-based voice-activity detection and local Whisper (`base.en`, on the processor through candle) speech-to-text. A small text-only router model decides whether each utterance is meant for Panoram; obvious commands skip it (`router.rs`). | Local, plus a cheap router call per non-obvious utterance |
| **Brain & Hands** | Wakes on a request with one screenshot plus the recent transcript, acts with mouse and keyboard, and goes back to sleep (`agent.rs`, `brain.rs`, `hands.rs`). While waiting for a page or download, it waits on an Eyes screen change in place of polling with screenshots. | Billed per step while working |

Default models (changeable under **Advanced settings**; "Auto" picks the fast action model for quick
commands and the strong one for the rest, and steps up when the fast one gets stuck):

| Service | Action model (strong) | Action model (fast) | Router model |
| --- | --- | --- | --- |
| Anthropic | `claude-opus-5-5` (native computer-use toolset) | `claude-sonnet-5-5` | `claude-haiku-5-5` |
| OpenAI | `gpt-6.3-astra` | `gpt-6.1-terra` | `gpt-6-luna` |
| Google Gemini | `gemini-4-carbon` | `gemini-3.8-flash` | `gemini-3.5-flash-lite` |
| OpenRouter | `anthropic/claude-opus-5.5` | `anthropic/claude-sonnet-5.5` | `anthropic/claude-haiku-5.5` |
| On this computer | whatever model the local server has loaded | (none) | the action model |

The local option talks to any OpenAI-compatible server (Ollama, LM Studio, llama.cpp), found
automatically (`local.rs`), or to the llama.cpp server Panoram downloads and runs itself
(`free_model.rs`). All downloads go through `fetch.rs`; the full build's files are in `bundle.rs`.

### Settings for developers

- `PANORAM_NO_UPDATE=1` turns off self-updates. An update installs only from a release list signed
  with PROJORD's update key (`scripts/sign-release.mjs`), whose public half is built in
  (`UPDATE_KEYS` in `src/updater.rs`); a build without one doesn't update. Each install or failure is
  written to `update.log` in the data folder.
- `PANORAM_REAL_MOUSE=1` (Windows) uses the real mouse for everything in place of the virtual touch
  screen and pen.
- `"dev_upload_logs": true` in `config.json` marks a developer's own copy: it uploads its log as it's
  written and sends its lessons. There's no setting for it in the window.

### Build from source

Requires Rust (stable). On Windows, the standard MSVC build tools. On macOS, the Xcode command line
tools. On Linux, the development packages listed in `.github/workflows/release.yml` (ALSA,
speech-dispatcher, X11/xcb, PipeWire, Wayland, clang).

```
cargo build --release
```

The binary is `target/release/Panoram.exe` (`target/release/Panoram` on macOS and Linux).

### Ship an update

Bump `version` in `Cargo.toml`, then push a matching tag (`git tag v<version> && git push origin
v<version>`). The release workflow builds Windows, macOS and Linux, attaches the files, and only then
publishes the release, so installed copies and the projord.com download buttons pick it up once all
the files are there. The workflow signs the release list with the `UPDATE_SIGNING_KEY` secret.

## License

[MIT](LICENSE) © 2026 PROJORD LLC

The app embeds the [Inter](https://github.com/rsms/inter) typeface by The Inter Project Authors,
used under the SIL Open Font License 1.1 (see [assets/fonts/Inter-LICENSE.txt](assets/fonts/Inter-LICENSE.txt)).

Pano's voice runs the Kokoro-82M model, and `src/neural/kokoro.rs` is a port of its code, both by
hexgrad under the Apache License 2.0 (see [src/neural/LICENSE-kokoro](src/neural/LICENSE-kokoro)).
The voice print model is WeSpeaker's ResNet34 trained on VoxCeleb, by the
[WeSpeaker](https://github.com/wenet-e2e/wespeaker) authors under CC BY 4.0, changed by PROJORD
(`projord-ai/training/voiceprint/export.py`).
The speech detector (`src/speaking.rs`, `assets/speaking.bin`) runs the 16 kHz half of
[Silero VAD](https://github.com/snakers4/silero-vad) by the Silero Team (MIT, see
[src/LICENSE-silero-vad](src/LICENSE-silero-vad)), stored at half precision by PROJORD
(`projord-ai/training/speaking/export.py`).
Pronunciation (`src/pronounce`) is a fork of misaki-rs by Michele Yin (MIT, see
[src/pronounce/LICENSE-misaki-rs](src/pronounce/LICENSE-misaki-rs)), with misaki's dictionaries by
hexgrad (Apache 2.0) and spaCy's `en_core_web_sm` tagger by ExplosionAI (MIT).
Japanese pronunciation reads a dictionary built from UniDic 3.1.0 by the UniDic Consortium (BSD,
see [src/pronounce/LICENSE-UniDic](src/pronounce/LICENSE-UniDic)) and misaki's Japanese word list
(Apache 2.0); Mandarin's is built from jieba's word list and pypinyin's readings (both MIT).

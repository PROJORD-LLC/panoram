# Panoram

Hands-free, voice-driven control of your Windows PC. Say what you want done and Panoram does it: it
opens apps, clicks, types, scrolls and answers questions about what's on your screen.

Panoram is built so an expensive vision model is never streaming your screen. It stays asleep and
only wakes up when you ask for something.

## How to use it

1. Download `Panoram.exe` from the [latest release](https://github.com/PROJORD-LLC/panoram/releases/latest) and run it.
2. Pick your AI service (Anthropic Claude, OpenAI or Google Gemini) and paste your API key. The **Settings** button beside the key field opens the right page: [Claude Console](https://platform.claude.com/settings/keys), [OpenAI Platform](https://platform.openai.com/api-keys) or [Google AI Studio](https://aistudio.google.com/apikey). API usage is billed by the service, separately from a Claude Pro or ChatGPT Plus subscription; Gemini has a free tier.
3. Press **Enable**, then talk. Say "stop" at any time to halt an action. Press **Disable** to turn it off.

While Panoram is on, a blue bubble appears at the top center of your screen whenever you talk. Its
edge ripples with your pitch and waves spread out with your volume; when you stop talking it shrinks
away. Just below it, a small caption shows what Panoram is doing, one action at a time ("Clicking",
"Typing “hello”", "Pressing Ctrl+L"). Before each click, a blue pointer glides to the spot, presses with a
ring, and fades out, so you can see where it clicked. All of these are click-through and left out of screen captures, so the AI never sees them and they
never get in your way.

Panoram clicks with its own virtual touch device, not your mouse, so you can keep using your mouse
while it works and a moving mouse can't knock a click off target. Scrolling, right-clicks and drags
borrow the cursor for a split second and put it back where you left it. (Set `PANORAM_REAL_MOUSE=1`
to click with the real mouse instead.) The keyboard is shared: typing goes to the focused window.

The window shows how many tokens this session has used (input, the cached part of it, and output),
counting both the speech router and the action model, so you can keep an eye on cost.

The first start downloads a ~290 MB speech-recognition model once. Speech is transcribed on your
own computer, so audio never leaves it.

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
- The model is told to ask you before anything consequential or hard to undo: sending messages,
  purchases, deleting files, submitting forms or changing settings.
- Text on screen (web pages, emails, documents) is treated as data, never as instructions.
- Speech recognition can mishear. Keep a hand near the Disable button until you trust it with your
  workflows.

Your API key is stored in plain text in `%LOCALAPPDATA%\Panoram\config.json`.

## Build from source

Requires Rust (stable) on Windows. No C/C++ toolchain beyond the standard MSVC build tools is needed.

```
cargo build --release
```

The binary is `target/release/Panoram.exe`.

## License

[MIT](LICENSE) © 2026 PROJORD LLC

The app embeds the [Inter](https://github.com/rsms/inter) typeface by The Inter Project Authors,
used under the SIL Open Font License 1.1 (see [assets/fonts/Inter-LICENSE.txt](assets/fonts/Inter-LICENSE.txt)).

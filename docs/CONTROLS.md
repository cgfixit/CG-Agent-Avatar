# Controls

Left-click the menu-bar icon (top toolbar). Typing does **not** require Harness or Ollama; those are only needed for a model reply.

| Input | Action |
|---|---|
| **Talk** | Show the strip, focus the text field (works offline) |
| **⇧⌘Space** in any app (the shortcut chosen in Settings) | Same as Talk, from whatever app is in front: Avatar comes forward with the field focused. Pressed again while the chat is open and Avatar is in front, it closes the chat and returns you to the app you were in, unless you have switched apps since or Settings is open. macOS sends Avatar only this one key combination, so it needs no Accessibility permission |
| **Stop** in the toolbar / **Stop Reply** in the menu / **⌘.** while chat is active | Available while a reply is pending (Send turns into Stop). A message still queued returns to the field at once. A reply in progress ends at the next piece the backend sends: the connection closes, Ollama stops generating, and Harness abandons the turn. Before the first words arrive, Stop greys out until then. What arrived stays on screen, ending with `[You stopped this reply here.]`; with nothing yet, the bubble says `Stopped before the reply started.` Either way your message goes back in the field, unless you typed a new draft meanwhile. Return in the field never stops a reply |
| **Copy Reply** in the menu / **⇧⌘C** while chat is active | Copy the whole finished reply as plain text: past the 8,000-character view, without escape sequences, bidi overrides, or other hidden controls; tabs, line breaks, and any `[via web: …]` note kept. A stopped reply counts as finished, its note included. Unavailable while a reply is pending or the bubble shows a status message. The copy is current-host-only, so Universal Clipboard does not send it to your other devices |
| **New Chat** in the menu / **⌘N** while Avatar is active | Forget Direct Ollama's earlier exchanges, so the next message starts a fresh conversation. The bubble says `New chat. Earlier messages are forgotten.`; during a reply, that reply still shows but is not remembered. Unavailable when there is nothing to forget or Harness is selected |
| **Harness (127.0.0.1:8790)** | Optional. Launches or activates the installed `CG Agent Harness.app` by bundle identifier, then checks the configured port and desktop sidecar for a confirmed status response; HTTPS with a pinned certificate on fresh homes, plain HTTP only on legacy homes with no `tls/server.pem` |
| **Direct Ollama (qwen3.8:27b-mlx)** | Default. Sends the bundled Soul prompt as a system message via `http://127.0.0.1:11434/v1/chat/completions` |
| **Harness Login…** | Prompts for a harness account username and password (native secure text entry), then logs in for later Harness chats |
| **Open Harness** | Brings the installed `CG Agent Harness.app` forward (launching it if needed) by bundle identifier, without changing the selected backend or restarting setup. Use it when the bubble sends you to Harness to fix something |
| **Harness Password Reset…** | After logging in with a bootstrap password, securely replaces only that authenticated account's password |
| **Style** in the toolbar / **Ollama Output Style** in the menu | Choose Default, Concise, Detailed, or Custom for the next Direct Ollama message |
| **Settings…** in the toolbar or menu / **⌘,** while Avatar is active | Open the native settings window for output style, the chat shortcut, and three macOS preferences |
| **Quit CG-Agent-MacOS-Avatar** | Terminate |
| Click the creature | Same as Talk |
| Type, Return or **Send** | Send. Reply appears in the bubble **above** the avatar; while a request is busy, Return leaves the next draft in the field and the button reads **Stop** |
| **↑** / **↓** in the field | Step through the messages you've sent since launch, newest first, as in a shell; **↓** past the newest brings back what you were typing. A recalled message only fills the field: edit it, or press Return to send it again. Once you edit one, **↓** leaves your edit alone and **↑** starts over from the newest, keeping the edit as your draft. Works with either backend. The last 50 messages are kept in memory only, never saved, and are gone when Avatar quits |
| A turn ends without an answer | The message you sent goes back in the field (it was cleared on Send) and the bubble shows the reason; press Return to send it again. Applies to every error below, to Harness login or setup prompts, and to switching backends mid-reply. If you typed a new draft while waiting, that draft stays and the old message is dropped. Nothing is resent on its own |
| **Close** | Hide the chat and let the creature roam again. If ⇧⌘Space or **Talk** opened the chat from another app, you return to that app, unless you have switched apps since or Settings is open. Reopening preserves the draft, reply, and expansion state |
| `search the web for …`, `please look up …`, `google: …` | Direct Ollama runs one web search first, then answers from the results. See [Web lookups](#web-lookups-direct-ollama) |
| `read <link>`, `summarize <link>` | Direct Ollama reads that one public page first, then answers from it |
| **See More** | Expand a reply into a scrollable pane; **See Less** collapses it |
| Harness/Ollama down | Field still types. Bubble says `waiting for Harness on loopback…` / `ollama asleep` |
| Harness found, not logged in | Bubble says `Harness ready — use Harness Login… in the menu` |
| Harness needs a password change | Bubble says `bootstrap password must be changed — use Harness Password Reset…` |
| Harness model, provider, or key unavailable | Bubble asks you to configure them in Harness; Return leaves the typed text in the field |
| Harness has a cloud model without a key, or with cloud chat off | Bubble says `Harness cannot use its cloud model (<provider>): the key is missing or cloud chat is off. Choose Open Harness in the menu to fix that, or pick a local model there.` Return leaves the typed text in the field |
| Harness has a cloud model you have not approved | Bubble says `Cloud chat with <provider> is not approved yet. Choose Open Harness in the menu, then confirm "/model use <provider>" there, or pick a local model.` Harness refuses these chats itself and only Harness can approve a provider, so Avatar cannot do it for you. The next status check (within 5 seconds) unlocks chat. Return leaves the typed text in the field |
| Harness status usable | Bubble says `Harness ready — type below, Return to send` |
| Harness model confirmed | The panel label names it: `Harness · <model>` for a local model, `Harness · cloud · <model>` when messages leave this Mac. Hover for the provider. The name is clipped to 24 characters; while a reply is pending the label reads `Harness · cloud · Thinking…`, keeping the cloud marker |
| Harness certificate changed | Bubble says `harness certificate changed — verify it, then re-check trust`; the confirmed endpoint is cleared, so sending and authentication remain unavailable until pinned HTTPS status succeeds |
| Harness asks to confirm a link | During a reply, the bubble says `Harness wants to read a link on <site> that the model wrote itself. Avatar cannot approve reads, so Harness will decline it within 120 seconds. To have it read, put the full link in your message.` Avatar never answers that question |
| `Harness stopped before finishing that reply — send it again` | The reply stream ended, stalled past 12 minutes, or broke before Harness finished. Nothing partial is kept as the answer. Your message is back in the field; Return resends it (Harness may already have recorded the first attempt in its session) |
| `ollama: ollama stopped before finishing that reply; send it again` | Ollama's reply stream ended or broke before it finished. Nothing partial is kept as the answer. Your message is back in the field; Return resends it |
| Reply ends with `[Reply stopped at Avatar's length limit. Ask for a shorter or narrower answer.]` | A Direct Ollama reply reached its 4,096-token limit (about 16,000 characters of English). The text up to there is kept, and **Copy Reply** copies all of it |
| Harness rate limit hit | Bubble says `harness is rate limiting — wait a few seconds` (Harness allows 60 API requests per minute per address by default, shared with its console) |
| A reply used the web | Direct Ollama appends `[via web: searched "…"]` or `[via web: read host/path…]`, naming what was sent (clipped to 60 characters). Harness appends `[via web ×N]`, counting its own web tool calls. Avatar never fetches pages itself |

While a turn is in flight the bubble says `…thinking`. The reply then appears
as it is written, from either backend, and the creature talks while it arrives;
the finished reply replaces the preview. A Direct Ollama web lookup runs before
the first words, so `…thinking` covers it. **Stop**, or choosing another backend
mid-reply, ends the turn: Avatar closes the connection, and Harness or Ollama
stops generating.
While a message is queued or being answered the Send button reads **Stop**;
you can keep typing the next draft, and Return will not send it until the
reply ends. The panel identifies the selected backend
and, for Harness, the model it reports and whether that model is a cloud one.
Direct Ollama sends the current message plus the bundled system prompt and selected output style,
the results of one lookup when you ask for one, and up to six earlier exchanges of this chat:
your messages and the model's answers, without lookup results or Avatar's notes. The label
reads `Direct Ollama · N earlier` while follow-ups carry them; **New Chat**, switching
backends, or quitting forgets them. A stopped or failed reply is not remembered. It asks for a direct answer
with no hidden reasoning pass (`reasoning_effort: "none"`) and Qwen's published
non-thinking sampling, so replies arrive sooner. Harness uses a server-side session. The input accepts up to 32,768 characters
after trimming, rejects NUL characters, and leaves invalid input unsent. A draft over the limit also shows a short notice in the bubble and stays in the field.
This is a character limit, not a token-context setting.

Harness Login and Password Reset do not select a chat backend. Select
**Harness (127.0.0.1:8790)** and wait for the bubble's login prompt before
entering credentials. If Harness requires a bootstrap password change, use
**Harness Password Reset…** after login. The reset requires the current password;
the new-password prompt's **OK** submits the change. **Cancel** leaves it
unchanged. Avatar checks status again before enabling chat. Account sessions
last only for the running Avatar process.

The creature roams while chat is closed. Opening chat holds the panel still so
the field and reply do not move while you type, select text, or scroll. The panel
fits within the screen's usable area, clear of the menu bar and Dock. Closing
chat resumes the creature's movement unless Reduce motion is enabled. Empty overlay space passes clicks through
to the app underneath.

Replies have padded text and a separate toolbar for **See More** / **See Less**
and **Close**, so controls do not cover the answer. Expanded replies remain
selectable plain text and scroll when longer than the available height. The
preview caps at 400 characters and the expanded text at 8,000, with an ellipsis
at the limit. Classic expansion caps at 420 points; Fable Protocol caps at 480,
with a smaller viewport when screen space requires it.

## Settings

**Settings…** opens a 560 × 574-point native window. **Save** applies changes and
remembers them on this Mac across launches. **Cancel**, Escape, or closing the
window discards unsaved changes. Standard ⌘A, ⌘C, ⌘X, and ⌘V work in text fields.

| General preference | Default | Effect |
|---|---|---|
| Reduce motion | Off | Stops roaming and bobbing. macOS Reduce Motion also stops them even when this checkbox is off. |
| Show avatar on all Spaces | On | Keeps the avatar available across Spaces, including full-screen apps. Turn off to keep it on its current Space. |
| Keep avatar above other windows | On | Keeps the companion visible over other windows. Turn off to let ordinary windows cover it. |
| Open chat from anywhere | ⇧⌘Space | The shortcut that opens the chat from any app: ⇧⌘Space, ⌃⌥⌘Space, ⌥Space, or Off. While Avatar holds it, other apps don't receive it (with ⌥Space, that includes typing a non-breaking space). If another app already holds it, **Save** keeps your other changes, and the window stays open saying `<shortcut> is taken by another app. Pick another shortcut.` |

Direct Ollama styles are **Default** (the existing Soul prompt), **Concise**
(one to three short sentences), **Detailed** (explanations and examples), and
**Custom** (your instructions). Style is a model preference, not a guaranteed
format. A message keeps the style selected when you press Send. Harness uses its
own style; its toolbar style selector is disabled.

Choosing Custom without saved instructions opens Settings. Custom text accepts
1–2,048 characters, excluding control characters other than tabs and newlines.
Switching presets preserves saved custom text. Instructions remain in local
macOS preferences and are sent to local Ollama only when Custom is selected;
avoid putting secrets in them. They do not trigger web lookups or add tools.
Output still uses plain text and the existing display limits.

## Web lookups (Direct Ollama)

A Direct Ollama message reaches the web only when it is a command: it starts with
one of these phrases and what follows reads like a request. Case doesn't matter,
and a leading "please", "pls", "hey", "ok", "okay", "can you", "could you",
"would you", or "will you" is ignored.

| Start the message with | Lookup |
|---|---|
| `search the web for`, `search the internet for`, `search online for`, `search the web`, `search the internet`, `search online`, `web search for`, `web search`, `search for`, `look up`, `google` | One web search for the rest of the message (up to 5 results). The query is clipped to 300 characters |
| `read`, `open`, `fetch`, `summarize`, `summarise`, `visit`, followed by an `http://` or `https://` link within four plain words ("the article at", "the contents of") in the same clause | Reads that one page |

A search runs only on an unmistakable command. Three rules keep ordinary
sentences local:

- **Command evidence.** A search needs one of: a named venue plus `for`
  (`search the web for …`, `search online for …`), a colon after the verb
  (`google: rust`, `look up : rust`, `web search: can X do Y?`), or a polite
  prefix (`please look up …`, `can you google …`, `ok google …`). Whatever
  follows is then the query, even if it starts like a statement
  (`please google is Rust memory safe?`). `look up` stays filtered after
  "please" when it reads as a phrasal verb ("look up to", "look up at").
- **Bare verbs only offer.** `google …`, `look up …`, `search for …`,
  `search the web …` and `web search …` with no `for`, colon or `please` can be
  a company, a phrasal verb, a noun, or the start of a statement ("Google Chrome
  keeps crashing", "Search for meaning is a universal concern", "Web search
  results expose bias"). They are answered locally with the offer line below.
  A first word like `is`, `to`, `at` or `and` marks a plain statement, which
  gets no offer.
- **Links.** A link has to sit within four plain words of the read verb, in the
  same clause: "read more at https://…" fetches, "open question: why does
  https://… fail" does not.

A request the rules stop short of ("google rust", "look up rust 1.90 release
date", "search for meaning") is answered locally, and the reply ends with
`Answered on this Mac only. To look it up online, say: search the web for
rust`; nothing is sent until you do. Anything else, including a message that
starts with just `search` or `research`, stays a local chat. The lookup runs through the local Ollama service's
experimental web routes, which need Ollama 0.18.1 or newer and `ollama signin`.
Ollama sends the query or link to its cloud service under your account; see
[README](../README.md#web-lookups-direct-ollama) for the privacy boundary.

## Design system

All layout sizes, motion (walk speed, bob, frame rate), and bubble color/type come from a `Theme` in `src/theme.rs`, chosen once at launch via `CG_AGENT_THEME` (case-insensitive):

| Value | Look |
|---|---|
| `classic` (default) | A translucent-white bubble with fixed dark reply text, readable in either system Appearance, at 30fps |
| `fable-protocol` (or `fable`) | A second design system: a larger stage, a fixed dark-ink bubble with warm parchment text (does not follow system Appearance), and a calmer 24fps gait |

```sh
CG_AGENT_THEME=fable-protocol ./dist/CG-Agent-MacOS-Avatar.app/Contents/MacOS/cg-agent
```

## Troubleshooting

| Observation | Check |
|---|---|
| `ollama asleep` | Start the local service on `127.0.0.1:11434`; Avatar does not launch it. Confirm it lists the exact fixed model tag. |
| `pull qwen3.8:27b-mlx` | The service is running, but its model list has no entry named exactly `qwen3.8:27b-mlx`. Other `qwen3.8:27b` variants don't count. Install that tag in the service (Ollama older than v0.32.12 doesn't offer it, so update first); the model is not configurable in the menu. |
| `ollama: ollama took too long to answer…` | The service accepted the request but didn't finish within 12 minutes, often a first load of the ~18 GB model on a busy Mac. Once it has loaded, press Return: your message is back in the field. |
| `ollama: ollama http N: <reason>` | The service rejected the turn and gave its reason. `…not found, try pulling it first` means the tag is listed but its files are missing: pull it again. `server busy` (503) means its queue is full. A 500 about the MLX runner usually means the model couldn't load (memory). |
| `ollama: ollama returned an empty reply` | The model answered with no text. Send the message again. |
| `ollama: ollama stopped before finishing that reply…` | The reply stream ended early: the model runner stopped (often memory), or Ollama was quit or restarted. The words already shown are not kept. Check Ollama's log, then send the message again. |
| `ollama: response too large` | The reply stream passed Avatar's 1 MiB response limit, which the 4,096-token limit normally prevents. Ask for a shorter answer; if it repeats, update Ollama. |
| `ollama: web lookup unavailable (http 404)…` | This Ollama predates the web routes. Update Ollama. |
| `ollama: web lookup unavailable (http 401)…` | Run `ollama signin`. |
| `ollama: web lookup unavailable (http 403)…` | Ollama's cloud features are turned off (`OLLAMA_NO_CLOUD` or its settings). Turn them on to allow lookups. |
| `ollama: web lookup unavailable (http 429)…` or `(http 5xx)…` | Ollama's web service is rate limiting, or Ollama couldn't reach it. Check the connection and try again later. |
| `ollama: can't read that link…` | Only public `http(s)` pages can be read. Refused: `localhost`, private or link-local IPs, `.local` names, single-word hosts, and links with embedded passwords. |
| A search was answered without looking anything up | Start the message with a command from [Web lookups](#web-lookups-direct-ollama) ("search the web for rust", "please look up rust 1.90 release date", or "google: rust"). Plain questions stay local, and a bare request is answered locally with an offer to search; say it the way the offer reads. |
| The chat shortcut does nothing | Open **Settings…**. `<shortcut> is taken by another app` means another app registered it first: pick another, or quit that app and Save again. A macOS system shortcut with the same keys (System Settings › Keyboard › Keyboard Shortcuts) wins without any message; change one of the two. |
| `harness asleep` | Confirm Harness is running and Avatar uses the same home. The desktop sidecar's port may differ from the menu label. |
| Harness desktop app not found | Install/register the desktop app, or run a headless server for the selected home. |
| Login succeeds but a chat goes to Ollama | Select Harness explicitly; the login action does not change the backend. |
| `harness asleep` on a home you switched to plain HTTP | A leftover `tls/server.pem` keeps the home on pinned HTTPS and Avatar never falls back to HTTP. Delete that file (and restart Avatar if you also saw a certificate mismatch). |
| Certificate mismatch | Verify Harness's certificate and home. Status polls read the certificate fresh and recover after pinned HTTPS succeeds. After a rejection, missing certificates and plain HTTP cannot restore readiness; intentionally switching that home to legacy HTTP requires restarting Avatar. Avatar does not offer a certificate bypass or change Keychain trust. |
| Bubble ends in `…` | The preview shows the first six wrapped lines (at most 400 characters) and collapses runs of blank lines. **See More** shows the whole reply. |
| `harness error: …` | Harness returned an error Avatar has no specific message for; the text after the colon is the harness's own, clipped and sanitized. |
| `Harness is finishing another reply…` | A previous chat turn is still running; wait a moment and send again. |
| Long response appears cut off | Expand with See More, then scroll; the expanded display still has an 8,000-character limit, and **Copy Reply** (⇧⌘C) copies the whole reply. A Direct Ollama reply that ends with `[Reply stopped at Avatar's length limit…]` reached its 4,096-token limit; ask a narrower question. A reply that would fill it is trimmed (ending in `…`) so the `[via web …]` note or the offer line is never the part that is cut. The 400-character preview can still hide the note; See More shows it. |

For fresh native examples, see the [README screenshots](../README.md) and
[capture provenance](screenshots/README.md). For build errors, see
[BUILD.md](BUILD.md).

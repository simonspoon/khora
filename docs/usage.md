# Usage Guide

## Installation

### Homebrew

```bash
brew install simonspoon/tap/khora
```

### From source

```bash
git clone https://github.com/simonspoon/khora.git
cd khora
cargo install --path crates/khora-cli
```

### Identifying a build

`khora --version` reports the release version plus, on any build made past that
release's tag, a marker naming how far past and which commit:

```bash
khora --version
# khora 0.3.17              <- a release build, exactly on tag v0.3.17
# khora 0.3.17+13.g6114093  <- 13 commits past v0.3.17, built at 6114093
```

The marker exists so a version read cannot understate the binary. Without it, a
source build carrying commands added after the last release still reported only
that release, and the only way to see the real surface was `khora --help`.

A build with no git checkout behind it — the Homebrew bottle, a crates.io
install, a release tarball — reports the bare version, which is accurate there
because those are cut from a tag.

`--version` dates a build; it does not enumerate it. For the exact commands and
flags a binary has, `khora --help` and `khora <cmd> --help` remain authoritative.

## Chrome setup

Khora auto-detects Chrome/Chromium:

| Platform | Search locations |
|----------|-----------------|
| macOS | `/Applications/Google Chrome.app`, Chromium, Brave, Edge |
| Linux | `/usr/bin/google-chrome`, `/usr/bin/chromium`, snap |
| Windows | Program Files (Chrome, Edge, Brave) |

Override with `CHROME_PATH=/path/to/chrome`.

## Session workflow

Every interaction starts with `launch` and ends with `kill`:

```bash
SESSION=$(khora --format json launch | jq -r .id)
khora navigate "$SESSION" "https://your-app.com"
# ... interact and verify ...
khora kill "$SESSION"
```

### Headed mode

```bash
khora launch --visible
```

### Window size

The launched Chrome window defaults to `1920x1080`. Override with `--window-size`:

```bash
khora launch --window-size 1366x768
khora launch --visible --window-size 800x600
```

Dimensions must be `WxH` with positive integers.

### Phone-width viewports

Headless Chrome clamps the window to a ~500px minimum inner width, so
`launch --window-size 390x844` can't produce a phone-width page. Use
`set-viewport` instead — it overrides the page's viewport metrics directly
(CDP `Emulation.setDeviceMetricsOverride`):

```bash
khora set-viewport "$S" 390x844              # iPhone 14 Pro sized viewport
khora set-viewport "$S" 390x844 3 --mobile   # + device pixel ratio 3, mobile emulation
khora eval "$S" "window.innerWidth"          # → 390
khora set-viewport "$S" --reset              # back to the real window's metrics
```

The whole override — size, `dpr` and `--mobile` alike — sticks for the life of
the Chrome session, across later khora commands and navigations, and applies
before each navigation rather than after it. So a page that reads its
breakpoint once at mount (`useState(isPhone)`, a constructor-time `matchMedia`)
mounts at the tier you asked for:

```bash
khora set-viewport "$S" 390x844
khora navigate "$S" "https://app.com"
khora eval "$S" "window.innerWidth"          # → 390, not 1920
```

That works because Chrome drops a device-metrics override when the CDP client
that set it disconnects — which khora does after every command — so khora
records the override on the session and re-applies it on each connect, the same
way it handles [media](#media-features-dark-mode-reduced-motion-print) and
[touch](#touch-feature-detection) emulation.

Before that (khora ≤ 0.3.17) the loss was staged and easy to miss: the loaded
document kept rendering at the emulated width, and only the *next* document
came up at the real window size. Since a fresh `launch` sits on
`chrome://new-tab-page/`, the first `navigate` of every run crossed renderer
processes and silently reset the viewport — while a same-origin navigation kept
it, which is why the failure looked intermittent. `dpr` and `--mobile` never
survived even one disconnect, so a "phone" session was really running at phone
width with mobile emulation off.

Two consequences of `--mobile` now actually reaching your page, both of them
real phone behaviour rather than khora quirks:

- A page with no `<meta name="viewport">` lays out at Chrome's **980px** mobile
  default rather than at the width you asked for.
- Content wider than the viewport makes the layout viewport **shrink-to-fit**
  it, so `innerWidth` comes back larger than you asked for — a 421px-wide
  element in a 390px viewport reads back as 429.

In both cases `innerWidth` is telling you something true about the page. If you
only want the dimensions and not mobile layout semantics, drop `--mobile`.

### Media features (dark mode, reduced motion, print)

`emulate-media` overrides what CSS media queries report (CDP
`Emulation.setEmulatedMedia`), so a system-following theme can be exercised
without touching the OS setting:

```bash
khora emulate-media "$S" --color-scheme dark
khora eval "$S" 'matchMedia("(prefers-color-scheme: dark)").matches'   # → true
khora emulate-media "$S" --color-scheme light                          # flip it back
khora emulate-media "$S" --reset                                       # Chrome's own defaults
```

| Flag | Values |
|------|--------|
| `--color-scheme` | `light`, `dark`, `no-preference` |
| `--reduced-motion` | `reduce`, `no-preference` |
| `--forced-colors` | `active`, `none` |
| `--media` | `screen`, `print` |
| `--reset` | clears every override above |

Flags accumulate across calls, so setting one feature never silently drops
another. `--reset` is the only way to clear them, and can't be combined with
the others:

```bash
khora emulate-media "$S" --color-scheme dark
khora emulate-media "$S" --media print        # still dark, now also print
```

**Why this fires real change events.** A page's own
`matchMedia('(prefers-color-scheme: dark)')` subscription can't be driven from
`eval`: `matchMedia()` returns a *fresh* `MediaQueryList` on every call, so a
`change` event dispatched from page JS never reaches the object the app
registered its listener on. Emulating the feature changes the real media state,
so the app's own listener fires and re-renders — which is what makes a
theme-switching UI testable end to end:

```bash
khora emulate-media "$S" --color-scheme dark
# the app's change handler has re-rendered by the time the next command lands
khora eval "$S" 'document.body.dataset.theme'    # → dark
khora screenshot "$S" -o dark.png
```

Assert the *result* of the flip (a class, a computed style, a screenshot)
rather than the event itself — delivery is a task on the page's event loop, so
an assertion in the same breath as the flip can outrun the re-render.

Media emulation is **not** something Chrome keeps on its own: it is reverted the
moment the CDP client that set it disconnects, which khora does at the end of
every command. khora therefore records the state on the session and re-applies
it on each connect — the same treatment `set-viewport` and `emulate-touch` get,
for the same reason. The practical consequence is
that between two khora commands the page is momentarily back on Chrome's
defaults, so a page that *logs* or *counts* scheme changes will see extra
transitions; the state observed by any khora command is always the one you set.

`@media print` rules are covered by the same command — `--media print` applies
the print cascade to the live page, so `getComputedStyle` reports printed
values without exporting a PDF.

### Attaching to your own Chrome

`attach` joins a Chrome you already started, instead of launching one — useful
for driving a logged-in browser or a page you have open. khora never owns that
browser: it records no PID, `kill` and `reap` only disconnect and delete the
session file (no `Browser.close`, no signal, no profile cleanup), and the
browser keeps running afterwards.

Start Chrome with a debugging port. Chrome 136 and later ignore
`--remote-debugging-port` on the default profile, so a non-default
`--user-data-dir` is required:

```bash
# macOS
"/Applications/Google Chrome.app/Contents/MacOS/Google Chrome" \
  --remote-debugging-port=9222 --user-data-dir=$HOME/.chrome-khora
```

Then attach and use the session id like any other:

```bash
S=$(khora --format json attach | jq -r .id)       # localhost:9222
khora attach --port 9333                           # another port
khora attach 192.168.1.20:9222                     # host:port
khora attach ws://127.0.0.1:9222/devtools/browser/<id>
khora navigate "$S" https://example.com
khora kill "$S"                                    # disconnects; Chrome stays up
```

The endpoint is resolved through `http://host:port/json/version`
(`webSocketDebuggerUrl`). If nothing answers, `attach` exits 5. An `attach`
to a browser with no open page fails with `target not found` rather than
opening a tab in your browser.

Chrome's DevTools HTTP server only accepts an IP address or `localhost` as the
host (a hostname gets a 500), so use an IP, or an SSH tunnel to localhost
(`ssh -L 9222:localhost:9222 host`, then `attach 9222`), for a remote Chrome.

**Tabs.** A session drives one tab. `attach` pins the most recently active
page; `attach --target <id>` picks another. `khora targets <session>` lists
every target with its id (the trailing `[id]`), and `khora use-target
<session> <id>` re-pins an existing session — every later command follows. If
the pinned tab is closed, commands fail with `target not found` until you
`use-target` another. Pinning does not bring the tab to the front; a
background tab can degrade trusted key input (see `targets`).

**Emulation affects your real tab.** `set-viewport`, `emulate-media`,
`emulate-touch` and `emulate-keyboard` apply to the tab you are looking at, and
khora also injects its console/network capture hooks into it. Clear them (e.g.
`set-viewport --reset`) before you detach if you want the tab back as it was.

### Multiple sessions

```bash
SESSION1=$(khora --format json launch | jq -r .id)
SESSION2=$(khora --format json launch | jq -r .id)
khora navigate "$SESSION1" "https://app1.com"
khora navigate "$SESSION2" "https://app2.com"
khora status "$SESSION1"   # check a single session (alive/degraded/dead)
khora status               # lists all sessions
khora kill --all           # kill every active session at once
```

Each session uses its own Chrome user data directory (a unique temp dir), so concurrent sessions can't corrupt each other's profile.

`status` also reports the session's CDP WebSocket URL, which carries the
browser's debugging port:

```bash
khora --format json status "$SESSION1" | jq -r .ws_url
# ws://127.0.0.1:53421/devtools/browser/8f2c...
```

That is what you need when a check calls for a CDP method khora has no command
for — connect to it directly rather than parsing
`~/.khora/sessions/<id>.json`. Chrome reverts emulation overrides
(`setTouchEmulationEnabled`, `setDeviceMetricsOverride`) the moment a client
disconnects, so do the whole sequence on one connection.

### Health: a session can be alive and unusable

`alive` only says the Chrome process is still there. A browser can keep running
while parts of it stop answering — the incident this was built for had `eval`,
`click-at` and `wait-for` all working while `wheel` timed out at 5s *and* 15s.
Without a health check that state is discovered one command timeout at a time,
and any assert made in between is quietly wrong.

`status <session>` therefore round-trips three probes, ordered by how much of
the browser each needs:

```
$ khora status "$SESSION"
Session a2d6f84a is alive
  protocol     ok            2ms
  renderer     ok            0ms
  compositor   ok            38ms
WebSocket: ws://127.0.0.1:64796/devtools/browser/1a6adb...
```

| Layer | Probe | Fails when |
|---|---|---|
| `protocol` | `Browser.getVersion` | the browser process is gone or hung |
| `renderer` | the driven page answers JS | the page's main thread is blocked |
| `compositor` | a 1x1 `Page.captureScreenshot` | frames have stopped — the state that hangs `wheel` |

A healthy session answers all three in well under 100ms. Each is bounded by
`--timeout` independently, so only a genuinely wedged browser makes you wait —
which is the diagnosis you asked for. A layer reported `-` was not applicable
(a browser with no page open is idle, not sick) and never counts against the
session.

Add `--check` to turn the verdict into an exit code, for scripts:

```bash
khora status "$SESSION" --check || SESSION=$(khora -f json launch | jq -r .id)
```

```
$ khora status "$SESSION" --check; echo "exit=$?"
Session a2d6f84a is degraded
  protocol     ok            0ms
  renderer     UNRESPONSIVE  2003ms (resolving a page timed out after 2000ms)
  compositor   UNRESPONSIVE  2003ms (resolving a page timed out after 2000ms)
WebSocket: ws://127.0.0.1:64796/devtools/browser/1a6adb...
error: session is degraded: a2d6f84a: renderer unresponsive (...)
exit=4
```

Exit 4 is the same code as a dead session, deliberately: both mean *stop
driving this session and relaunch it*. Without `--check` the degraded state is
reported and the command still exits 0, so existing callers are unaffected.
`--format json` adds a flat `healthy` boolean alongside the per-layer `health`
object, for `jq -e .healthy`.

**Reading a failure.** `renderer` failing means the renderer could not be
*reached*, not that `evaluate` specifically was tried and refused — resolving a
page already reaches into the renderer, so a page busy-looping its main thread
fails both page-scoped layers at once. The `detail` string says which call
actually timed out. A degrading browser does not recover: kill and relaunch
rather than debugging the app.

### Reaping stale sessions

Sessions whose Chrome process exited (crash, manual kill, `pkill chrome`) leave a stale session file behind. Khora auto-reaps these on every CLI invocation, but you can also clean up explicitly:

```bash
# Remove all sessions whose Chrome process is dead
khora reap

# Remove all sessions older than a duration (s/m/h)
khora reap --older-than 2h
khora reap --older-than 0s   # remove every session

# Also close live sessions (same as kill --all, but also reaps dead ones)
khora reap --all

# Also delete orphaned Chrome profiles left in the temp dir by earlier launches
khora reap --purge-data-dirs
```

`--older-than` accepts suffixes `s`, `m`, `h` (e.g. `30s`, `15m`, `24h`).

### Reclaiming leaked Chrome profiles

Every `launch` gets a private Chrome user data directory under the system temp
dir (`khora-chrome-<nanos>`), typically 8-45MB by the time the session ends. It
is removed when the session ends — but khora up to and including 0.3.17 only
did so on the *failure* paths, so a normal `kill` or `reap` left it behind. A
QA run that launches in a loop could accumulate gigabytes.

`--purge-data-dirs` sweeps what those versions left behind:

```bash
khora reap --purge-data-dirs
# reaped 0 sessions:
# purged 283 orphaned data dirs (12.4 GB)
```

It only considers directories named `khora-chrome-*` in the system temp dir,
skips any that a current session record still names, and skips any modified in
the last minute — a `launch` creates its data dir before writing the session
file that names it, so a very fresh directory may belong to a session that is
still starting up. Concurrent khora sessions are therefore safe.

In `--format json` the sweep adds `purged_data_dirs` and `freed_bytes`; without
the flag neither key appears.

## Common patterns

### Verify page content

```bash
khora navigate "$S" "https://app.com/dashboard"
khora text "$S" "h1"  # Check heading
khora wait-for "$S" ".data-loaded"  # Wait for dynamic content
khora text "$S" ".user-count"  # Read a value
```

### Fresh assets after a rebuild

Chrome's cache can keep serving an old `index.html` (and its old hashed
bundles) after you rebuild your app. Pass `--no-cache` to bypass the browser
cache for that navigation (CDP `Network.setCacheDisabled`) instead of
resorting to `?bust=$RANDOM` query params:

```bash
khora navigate "$S" "http://localhost:5173" --no-cache
```

### Form interaction

```bash
khora navigate "$S" "https://app.com/login"
khora type "$S" "input[name=email]" "test@example.com"
khora type "$S" "input[name=password]" "password123"
khora click "$S" "button[type=submit]"
khora wait-for "$S" ".dashboard"
```

### Drag interactions

`drag` dispatches trusted native mouse events (CDP `Input.dispatchMouseEvent`):
press at the start point, evenly spaced moves along the line, release at the
end point. Use it for interactions that JS-synthesized events can't drive —
crop marquees, sliders, drag handles — because pages can check `isTrusted`.
Coordinates are viewport CSS pixels; get them from `find`'s bounding box or
`eval` with `getBoundingClientRect()`.

```bash
khora find "$S" ".crop-area"            # read the bounding box
khora drag "$S" 100,150 300,400          # marquee-select from 100,150 to 300,400
khora drag "$S" 50,200 250,200 --steps 25 --delay 30   # slower, finer drag
```

`--steps` (default 10) sets how many intermediate move events fire; `--delay`
(default 16 ms, one frame) is the pause between events so frameworks that
batch on animation frames see the motion.

For inspecting mid-gesture state — e.g. screenshotting a marquee halfway
through a drag — `drag` isn't enough: it runs the whole press-move-release
sequence in one call, so there's no way to pause it without backgrounding the
process and racing a separate `screenshot` against it. `mouse-down`,
`mouse-move`, and `mouse-up` expose the same trusted CDP mouse events as
individual steps so a script can interleave a `screenshot` between them:

```bash
khora mouse-down "$S" 100,150
khora mouse-move "$S" 200,275
khora screenshot "$S" -o mid-drag.png    # inspect state with the button still down
khora mouse-move "$S" 300,400
khora mouse-up "$S" 300,400
```

### Point clicks

`click` resolves a CSS selector; `click-at`/`dblclick-at` instead hit
whatever is actually at a raw viewport point, using the same trusted mouse
events as `drag`. Use them for pixel-precise hit-target verification a
selector can't express — overlapping elements, canvas-drawn UI, confirming
the topmost element at a point is the one that receives the click.

```bash
khora click-at "$S" 150,220
khora dblclick-at "$S" 150,220
```

`dblclick-at` fires two press/release pairs at the point, the second pair
carrying `clickCount: 2` — the signal Chromium needs to dispatch `dblclick`
instead of two independent `click` events.

### Key shortcuts

`key` dispatches a trusted native key event to the page (CDP
`Input.dispatchKeyEvent`: rawKeyDown then keyUp, modifier bits set on both).
Use it for a page's own modifier-key shortcuts — `e.metaKey`/`e.ctrlKey`
listeners a web app defines itself — that page-level `KeyboardEvent` dispatch
can't simulate as trusted. This targets the page's event handlers, not
Chrome's own accelerators (bookmark dialog, devtools) — those live in the
browser process, outside what `Input.dispatchKeyEvent` reaches.

The combo is `+`-separated; the last segment is the key (a single
letter/digit/punctuation character such as `/`, a punctuation code name
(`Slash`, `Period`, `Comma`, `Minus`, `Equal`, `Semicolon`, `Quote`,
`Backquote`, `BracketLeft`, `BracketRight`, `Backslash`), or a named key: `Enter`, `Escape`, `Tab`, `Backspace`,
`Delete`, `Space`, `ArrowUp`/`Down`/`Left`/`Right`, `Home`, `End`,
`PageUp`/`PageDown`), everything before it a modifier (`Cmd`/`Meta`/`Command`,
`Ctrl`/`Control`, `Alt`/`Option`, `Shift`). `Shift+/` reports `key: "/"` with the Shift modifier and `code: "Slash"`; to send the shifted character itself pass it directly (`?`). The `+` key cannot be passed (it is the separator).

```bash
khora key "$S" "Cmd+S"           # app's own save handler (page calls preventDefault)
khora key "$S" "Cmd+Shift+D"     # app-defined shortcut
khora key "$S" "Escape"          # no modifier — just the key, e.g. dismiss a modal
```

### When `type` isn't enough — `type-keys`

`type` sets the target element's `.value` via its native setter and fires
`input`/`change`. That covers ordinary form fields, including
React-controlled inputs (the native setter defeats React's value tracker, so
`onChange` does fire). It does **not** reproduce a real keystroke, and two
classes of target need one:

**1. Widgets that never read `.value`.** Canvas/WebGL-rendered widgets that
manage their own key handling off a hidden textarea (xterm.js and similar
terminal emulators) don't look at `.value` at all: `type` silently no-ops on
them — no error, no visible effect.

**2. Anything gated on focus or blur.** On a page nothing has interacted with
yet, `document.hasFocus()` is false — and in that state the JS `el.focus()`
that `type` performs moves `activeElement` **without the browser dispatching
a focus event**, so a later `blur()` dispatches nothing either. A
commit-on-blur or validate-on-blur handler never runs: the edit is never
saved and no request goes out. This one is nasty to diagnose, because the DOM
`.value` and the framework's own state both read back *correctly* — it looks
like an application bug rather than a harness artifact.

Worse, it's **stateful**. Any trusted input event — a `click`, a `key`, a
`type-keys` — gives the document focus, and from then on `type` *does* fire
focus/blur. So the identical `type` call works or silently doesn't depending
on what the session happened to do earlier. `navigate` resets `hasFocus` to
false again.

```
# fresh page (document.hasFocus() === false)
khora type      → ["input", "change"]                       (synthetic only)

# same call, after any trusted click/key
khora type      → ["focus", "focusin", "input", "change",
                   "blur", "focusout"]

# type-keys, either way
khora type-keys → ["focus", "focusin", "keydown", "input",
                   ..., "blur", "focusout"]                 (all trusted)
```

If a field's save-on-blur seems broken, check `khora eval "$S"
'document.hasFocus()'` before concluding it's the app.

`type-keys` dispatches the same trusted keydown/keypress/keyup sequence a real
keyboard produces (CDP `Input.dispatchKeyEvent`, one rawKeyDown + char + keyUp
per character), driving the browser's real input pipeline — which establishes
real focus, so both the keystrokes and a subsequent blur behave as they would
for a user.

```bash
khora type-keys "$S" ".xterm-helper-textarea" "ls -la"
khora key "$S" "Enter"           # or embed a newline in the text
```

Each character is sent with the `code` and virtual-key code of the physical
US-layout key that produces it — `-` is `Minus`/189, `!` is `Digit1`/49, a
newline is `Enter`/13. That matters for terminal emulators specifically:
xterm.js decides what to write to the PTY from `keyCode`, not `key`, so a
character carrying the wrong virtual key is delivered as an escape sequence
rather than as itself. (Up to khora 0.3.17, unmapped characters reported
their Unicode codepoint as the virtual key, which put `-` on 45 = Insert;
`stty -echo` reached the shell as `stty <ESC>[2~echo`.) Characters with no
US-layout key — accented letters, CJK, emoji — still arrive as text via the
`char` event.

Verifying a field that saves on blur — type with `type-keys`, then `blur` and
check the app actually committed:

```bash
khora type-keys "$S" "#title" "New title" --clear
khora blur "$S"
khora network "$S" | grep PATCH  # the commit-on-blur request should be there
```

See [`blur`](#blur) for why that beats the older `key Tab` recipe.

`type-keys` inserts at the caret rather than replacing, so typing into a field
that already has a value appends to it — pass `--clear` to wipe the field
first, which is what you want when editing an existing value (renaming a
title, correcting a form). `--clear` selects the current content and deletes it
with a trusted Backspace, so the clear goes through the same real-input path as
the typing; it is a no-op on an already-empty field, and on canvas-backed
widgets that own their own buffer (xterm.js), which have no value to select.

It doesn't handle control characters (Enter, Tab, Backspace, arrows, ...) —
send those individually with `key`.

### Pasting instead of typing — `insert-text`

`insert-text` focuses the element and commits the whole string in a single CDP
`Input.insertText`, the way a paste or an IME commit arrives:

```bash
khora insert-text "$S" "#card-number" "4242424242424242"
```

It fires **no key events at all** — not `keydown`, not `keypress`, not
`keyup`, and no per-character `beforeinput`. A field that reads `input`
events (the common case) sees the text; anything driven by key handling —
a keystroke-counting masked input, an xterm.js-style widget, a keydown-gated
autocomplete — does not, and needs `type-keys`. In exchange it is one round
trip rather than three per character, which is what makes it usable for long
values and for fields inside a cross-origin iframe.

Like `type-keys` it inserts at the caret, so it appends to an existing value;
there is no `--clear`, so clear the field with `type-keys --clear` (or an
empty `type`) first if you need to replace.

### Driving elements inside an iframe

`find`, `click`, `type`, `type-keys` and `insert-text` all take
`--frame <match>`, which runs the command inside the frame whose URL contains
`<match>` instead of against the main page:

```bash
khora find  "$S" "#cardNumber" --frame "plaid.com"
khora type  "$S" "#cardNumber" "4242424242424242" --frame "plaid.com"
khora click "$S" "button[type=submit]"            --frame "plaid.com"
```

`khora targets` lists the frames available to match against — a cross-origin
iframe shows up there as a target of its own, with its URL:

```
$ khora targets "$S"
page    http://localhost:3000/checkout   Checkout
iframe  https://link.plaid.com/...       Plaid Link
```

Without `--frame` there is no way to reach these elements. A main-frame
selector doesn't see into the iframe; focusing the `<iframe>` element itself
focuses the frame, not the field inside it, so `key` and `type-keys` insert
nothing; and a trusted `click-at` at coordinates over a cross-origin frame
does not activate what's under it. `--frame` addresses the frame directly, so
all of the above work normally once scoped.

The match is a plain substring against the frame's URL, so anything
distinctive works — the origin (`plaid.com`), the path (`/inner.html`), or a
query parameter. A match that fits more than one frame takes the first, the
way `querySelector` takes the first matching element, so narrow it if a page
embeds several frames from the same origin. A `--frame` that matches no frame is an error
(`frame not found: ...`, exit 1), distinct from a selector that matches no
element, so a typo in the match doesn't read as a missing field.

The mechanism differs by origin and that difference is invisible from the CLI,
but one consequence isn't: a cross-origin frame is a separate browser process,
and khora opens a second connection to reach it, so a `--frame` command
against one costs an extra connection setup. Same-origin frames are reached
through the page and cost nothing extra. Nested frames are searched
recursively.

### Blur

`blur` fires `blur`/`focusout` on the focused element, which is what a
commit-on-blur or validate-on-blur handler is waiting for:

```bash
khora blur "$S"            # blurs document.activeElement
khora blur "$S" "#title"   # blurs that element specifically
```

The two older ways of getting there both have a catch. `khora key "$S" Tab`
blurs the field but *also* moves focus onto the next element in the tab order,
firing whatever handlers it owns — so a failure downstream is hard to attribute
to the field you were testing. `khora eval "$S" 'document.activeElement.blur()'`
avoids that but reaches past the CLI into raw JS, and silently succeeds when
nothing was focused.

`blur` errors instead of no-opping when the target isn't the focused element —
either because nothing is focused, or because the selector names some other
element:

```
$ khora blur "$S" "#some-other-field"
nothing to blur: #some-other-field is not the focused element (focused: input#title)
```

That's deliberate. `el.blur()` on a non-focused element dispatches no events at
all, so reporting success would read as "the commit fired" when nothing
happened — the exact misdiagnosis this command exists to prevent.

The same document-focus caveat as `type` applies: on a page nothing has
interacted with, the browser dispatches no focus events, so there is nothing
focused to blur. Establish real focus first with `click`, `key`, or `type-keys`
(not `type` — see above).

### Scrolling

`wheel` dispatches a trusted native wheel event (CDP `Input.dispatchMouseEvent`,
type `mouseWheel`). Use it instead of `eval`-based scrolling (e.g.
`element.scrollTop = ...` or a synthetic `WheelEvent`) to verify scroll
chaining and `overscroll-behavior` — a synthetic `WheelEvent` never reaches
Chromium's scroll pipeline, so it fires listeners but never actually scrolls
or chains between containers.

```bash
khora wheel "$S" 100,150 0,300     # scroll down 300px at 100,150
khora wheel "$S" 100,150 0,-150    # scroll up
```

`wheel` force-warms the compositor before dispatching (a capped, best-effort
1x1 screenshot, ~30ms), because `mouseWheel` is the one trusted input event
with no fallback when the page has no pending compositor frame — it can fail
to ack at all rather than merely slow down. If a `wheel` still times out, the
page being cold is no longer a likely explanation; suspect the browser itself
and relaunch the session.

### Touch gestures

`touch`, `swipe`, `pinch` and `long-press` dispatch trusted touch events (CDP
`Input.dispatchTouchEvent`). They are not a stylistic alternative to the mouse
commands — they reach behavior the mouse path structurally cannot:

- **`touch-action` is a touch-only property.** It governs which panning
  gestures the compositor may take over, and only ever consults *touch*. A
  trusted `wheel` therefore cannot verify it, and a synthetic `TouchEvent`
  dispatched from `eval` never enters the scroll pipeline at all — it fires
  listeners while `scrollTop` stays put.
- **Touch-only handlers.** A component listening for `touchstart`/`touchmove`
  (mobile carousels, pull-to-refresh, dnd-kit's `TouchSensor`) sees nothing
  from a click.
- **`pointerType`.** Pointer events derived from a tap report
  `pointerType: "touch"`; the mouse path reports `"mouse"`, which gesture
  libraries routinely branch on.

- **Two contacts at once.** `pinch` is the only command that dispatches more
  than one, so pinch-zoom — defined by the *distance between* two fingers — is
  unreachable from every other command including `swipe`.

```bash
khora touch "$S" 150,220                        # tap
khora swipe "$S" 200,600 200,200                # swipe up (--steps, --delay)
khora pinch "$S" 400,300 --from 100 --to 300    # spread 3x (--steps, --delay)
khora pinch "$S" 400,300 --from 300 --to 100    # squeeze back
khora long-press "$S" 150,220 --duration 800    # press and hold, then release
```

`pinch` places the two fingers `gap / 2` either side of the point on the
horizontal axis and interpolates the gap from `--from` to `--to` across
`--steps` moves, so the ratio of the two is the zoom factor a handler keying
off `Math.hypot` of the touches will compute. Both gaps are required and must
be `>= 0`. Horizontal placement is only a constraint for a handler that
discriminates by axis rather than by distance — the usual pan/zoom canvas does
not.

A tap produces the full sequence a phone does — `touchstart`/`touchend`,
`pointerdown`/`pointerup`, the compatibility `mousedown`/`mouseup`, then
`click` — all trusted. `long-press` holds for real time, so it trips the
`setTimeout` armed on `touchstart` that drag-activation delays and context
menus use, which a tap cancels.

Verifying a phone layout end to end usually means pairing these with
`set-viewport`:

```bash
khora set-viewport "$S" 390x844 3 --mobile
khora swipe "$S" 200,600 200,200
khora eval "$S" 'document.querySelector(".board").scrollTop'
```

**Coordinates are raw viewport points**, so a target below the fold receives a
dispatch into empty space — and that still exits 0, leaving the page untouched
while every later assertion reads as a silent failure. Scroll the element into
view and measure it in the *same* `eval`, since a later scroll invalidates an
earlier measurement:

```bash
P=$(khora eval "$S" '(function(){var e=document.querySelector(".card");
  e.scrollIntoView({block:"center"});var r=e.getBoundingClientRect();
  return Math.round(r.x+r.width/2)+","+Math.round(r.y+r.height/2)})()')
khora touch "$S" "$P"
```

These commands do not turn on touch *emulation* themselves, because it buys
nothing for dispatch: the events, native panning and `pointerType` are
identical with and without it. What it changes is what the page *believes*
about the device — see below.

### Touch feature detection

By default a page's feature detection reports a non-touch device:
`'ontouchstart' in window` is `false`, `navigator.maxTouchPoints` is `0`, and
`(pointer: coarse)` does not match. An app that registers touch handlers only
behind such a check has none for a trusted tap to reach. (Apps that always
attach touch listeners — the common case, including dnd-kit — are unaffected.)

`emulate-touch` makes Chrome report a touch device (CDP
`Emulation.setTouchEmulationEnabled`):

```bash
khora emulate-touch "$S"                    # maxTouchPoints=5, pointer: coarse
khora emulate-touch "$S" --max-points 1     # single-touch device
khora emulate-touch "$S" --off              # back to the real device
```

**Run it before `navigate`.** The three signals do not arrive together:

| signal | when it changes |
|---|---|
| `navigator.maxTouchPoints` | immediately |
| `(pointer: coarse)`, `(any-pointer: coarse)`, `(hover: none)` | immediately |
| `'ontouchstart' in window` | only on the next document |

`ontouchstart` is installed on the window when the document is created, so an
already-loaded page keeps reporting the old value until it navigates or
reloads — and that is precisely the value load-time detection reads. So the
working order is emulate, then navigate:

```bash
khora emulate-touch "$S"
khora navigate "$S" "https://app.com"       # detection now sees a touch device
khora touch "$S" 150,220                    # ...so the gated handler exists
```

Note that no device-metrics override is needed for the pointer and hover
queries — touch emulation alone moves them. Pair it with `set-viewport` only
when you also want phone dimensions.

Like media emulation and `set-viewport`, this sticks to the session: Chrome
reverts the override when the CDP client that set it disconnects, which khora
does after every command, so khora persists the state and re-applies it on each
connect. That re-apply runs before the navigation in the same invocation, which
is what makes the load-time value land.

### Emulating an on-screen keyboard

A mobile keyboard shrinks the **visual** viewport and leaves the **layout**
viewport alone. That asymmetry is the whole problem:

| | shrinks with a browser toolbar | shrinks with a keyboard |
|---|---|---|
| layout viewport (`vh`, `dvh`, `%`, `position: fixed`) | `dvh` yes, `vh` no | **no** |
| visual viewport (`window.visualViewport`) | yes | **yes** |

So a `100dvh` app shell keeps believing it is full height while its bottom sits
behind the keyboard, and every layout unit CSS offers agrees with it. It bites
when the bottom of the shell is functional and not scrollable — a chat
composer, a fixed action bar, a terminal whose last row is the prompt.

```bash
khora emulate-keyboard "$S" 336     # iOS-sized keyboard; Android ≈ 300
khora emulate-keyboard "$S" --off   # retract it
```

**Do not reach for `set-viewport` instead.** It shrinks *both* viewports, so
`dvh` follows, the shell resizes itself correctly, and the bug you are testing
for disappears into a green result:

```bash
khora set-viewport "$S" 390x508     # innerHeight 508 AND visualViewport 508
khora emulate-keyboard "$S" 336     # innerHeight 844, visualViewport 508  ← real
```

The dispatched `resize` reaches the app's own listener. Unlike `matchMedia()`,
which hands back a fresh `MediaQueryList` per call — the reason media
emulation needs real CDP support — `window.visualViewport` is a singleton, so
it is the very object the page subscribed to.

Assert a **geometric** consequence rather than a class or a state flag:

```bash
khora emulate-keyboard "$S" 336
khora eval "$S" 'Math.round(document.querySelector(".composer").getBoundingClientRect().bottom)'
khora eval "$S" 'window.innerHeight'   # unchanged — confirms the layout viewport held
```

Like media, touch and viewport emulation this sticks to the session and is
re-applied on each connect, so it also lands ahead of a following `navigate`
and is visible to an app that reads `visualViewport.height` at mount.

**Not emulated: `visualViewport.offsetTop`.** A real browser makes it non-zero
when it scrolls the layout viewport to keep a focused input above the keyboard.
Nothing here is focused and nothing scrolls, so an `offsetTop`-based translate
remains unverified even after a fully green run — say so in the report rather
than letting the green imply otherwise.

### Screenshot comparison

```bash
khora navigate "$S" "https://app.com"
khora screenshot "$S" -o before.png
# ... make changes ...
khora screenshot "$S" -o after.png
```

Shots cover the whole scrollable page by default, however far it extends below
the fold. `--full-page` names that default explicitly; `--viewport` opts out and
captures only the visible area.

```bash
khora screenshot "$S" -o whole-page.png --full-page   # same as no flag
khora screenshot "$S" -o above-the-fold.png --viewport
```

Whole-page capture clips to the document's content size and renders beyond the
viewport in place (CDP `captureBeyondViewport`), so it neither reflows the page
nor disturbs a viewport set earlier by [`set-viewport`](#phone-width-viewports).
`position: fixed`, `sticky` and `vh`-sized elements therefore appear at the size
they have on screen, anchored to the top of the shot.

Content that overflows a viewport-sized document — a tall `position: fixed`
overlay on a page pinned to `height: 100vh` — is *not* part of that content size
and gets cut off. Crop to the overlay with `--selector` to capture it whole, or
name the region directly with `--clip X,Y,WxH` when no single element wraps it:

```bash
khora screenshot "$S" -o overlay.png --clip 0,0,1920x2500
```

`--clip` takes page CSS pixels (the same coordinate space as `window.scrollX +
getBoundingClientRect()`) and captures exactly that rectangle, whatever the
document content size says. Measure the region first when you don't know it:

```bash
khora eval "$S" "var r=document.querySelector('.drawer').getBoundingClientRect(); \
  [r.x+scrollX, r.y+scrollY, r.width, r.height].join()"
```

Pass `--selector` to crop the shot to a single element's bounding box instead of
the page. The element is scrolled into view first, and the crop covers its full
bounding box even when that is taller than the viewport. If the selector matches
nothing (or the element has no visible area) the command errors with exit code 1
rather than silently falling back to a whole-page shot.

```bash
khora screenshot "$S" -o submit-button.png --selector "#submit"
khora screenshot "$S" -o tall-modal.png --selector "[role=dialog]"
```

### JavaScript evaluation

```bash
# Get computed values
khora eval "$S" "window.innerWidth"
khora eval "$S" "document.querySelectorAll('li').length"

# Check application state
khora eval "$S" "JSON.stringify(window.__APP_STATE__)"
```

### Element inspection

```bash
# Find all matching elements (JSON for parsing)
khora --format json find "$S" "button"

# Get specific attributes
khora attribute "$S" "img.logo" "src"
khora attribute "$S" "a.nav-link" "href"
```

### Network request tracking

```bash
# After navigating and interacting, check what requests were made
khora network "$S"
# METHOD STATUS TYPE         URL
# GET    200    fetch        https://api.example.com/users
# POST   201    xhr          https://api.example.com/submit
```

Captures `fetch()` and `XMLHttpRequest` calls made by page JavaScript. Useful for verifying that API calls happened and returned expected status codes.

**What it captures:** programmatic requests (`fetch`, `XMLHttpRequest`) with method, status code, and URL.

**What it doesn't capture:** browser-initiated resource loads (images, stylesheets, scripts, fonts). For those, use `eval` with the Performance API:

```bash
khora eval "$S" "JSON.stringify(performance.getEntriesByType('resource').map(e => ({url: e.name, type: e.initiatorType})))"
```

### Console messages

```bash
khora console "$S"
# [error] Uncaught TypeError: cannot read property 'foo' of undefined
# [log] user clicked submit
```

Captures `console.log/warn/error/info` calls via a page-installed shim, buffered from page load. Useful for catching JS errors a UI test wouldn't otherwise surface.

### Open targets

```bash
khora targets "$S"        # `pages` is an alias
# TYPE             STATE          TITLE                          URL
# page             active,driven  My App                         http://localhost:3000/
```

Lists every open browser target (tabs, workers) with two independent flags:

- **`active`** — Chrome's foreground tab, read from `document.visibilityState`.
- **`driven`** — the target every *other* khora command operates on. Exactly one.

They normally coincide. When they don't, khora is driving a background tab —
clicks and `type` still "succeed" against an invisible page, and trusted `key`
dispatch silently arrives as `key:Unidentified` with an empty `code`. That
split is the first thing to check when a command reports success but the page
you're looking at didn't change:

```bash
khora targets "$S" | grep -q 'active,driven' || echo "khora is driving a background tab"
```

`targets` is read-only — unlike every other command it never creates a tab when
the browser has none, since manufacturing the thing you asked it to report
would defeat the point. Use `--format json` for `target_id`, `type`, `url`,
`title`, `active` and `driven` per target; `active` is `null` for targets that
can't be probed (workers, or a page whose evaluate timed out).

### Wait patterns

```bash
# Wait for element to appear (default 5s timeout)
khora wait-for "$S" ".success-banner"

# Custom timeout
khora wait-for "$S" ".slow-content" --timeout 15000

# Wait for element to disappear
khora wait-gone "$S" ".loading-spinner"
```

## JSON output

All commands support `--format json`. Set `KHORA_FORMAT=json` for agent workflows:

```bash
export KHORA_FORMAT=json
khora find "$S" "button"
# Returns structured JSON with tag_name, text, bounding_box, etc.
```

## Timeouts

Default: 5000ms. Override per-command with `--timeout` or globally with `KHORA_TIMEOUT`:

```bash
khora --timeout 10000 wait-for "$S" ".slow-element"
# or
export KHORA_TIMEOUT=10000
```

`--timeout` also bounds reconnecting to an existing session (used by every command, including `kill`/`status`), so a wedged Chrome fails fast instead of hanging indefinitely.

## Exit codes

| Code | Meaning |
|------|---------|
| 0 | Success |
| 1 | General error |
| 2 | Chrome not found |
| 3 | Timeout |
| 4 | Session not found, dead, or (under `status --check`) degraded |
| 5 | `attach` could not reach the Chrome debugging endpoint |

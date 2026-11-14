use clap::{Parser, Subcommand};
use khora_cdp::CdpClient;
use khora_core::error::KhoraError;
use khora_core::session::SessionInfo;
use khora_core::OutputFormat;
use std::path::PathBuf;
use std::process::ExitCode;

#[derive(Clone, Debug, PartialEq, Eq)]
struct WindowSize {
    width: u32,
    height: u32,
}

impl std::str::FromStr for WindowSize {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let (w, h) = s
            .split_once('x')
            .ok_or_else(|| format!("expected WxH (e.g. 1920x1080), got: {s}"))?;
        let width: u32 = w.parse().map_err(|_| format!("invalid width: {w}"))?;
        let height: u32 = h.parse().map_err(|_| format!("invalid height: {h}"))?;
        if width == 0 || height == 0 {
            return Err(format!("dimensions must be > 0, got: {width}x{height}"));
        }
        Ok(WindowSize { width, height })
    }
}

impl std::fmt::Display for WindowSize {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}x{}", self.width, self.height)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Point {
    x: f64,
    y: f64,
}

impl std::str::FromStr for Point {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let (x, y) = s
            .split_once(',')
            .ok_or_else(|| format!("expected X,Y (e.g. 100,250), got: {s}"))?;
        let x: f64 = x.trim().parse().map_err(|_| format!("invalid x: {x}"))?;
        let y: f64 = y.trim().parse().map_err(|_| format!("invalid y: {y}"))?;
        if !x.is_finite() || !y.is_finite() {
            return Err(format!("coordinates must be finite, got: {s}"));
        }
        Ok(Point { x, y })
    }
}

impl std::fmt::Display for Point {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{},{}", self.x, self.y)
    }
}

/// A finger separation for `pinch`, in CSS pixels.
///
/// Negative is rejected rather than normalized: it would put the left finger
/// to the right of the right one, which is a crossed-hands gesture nobody
/// means to ask for.
fn parse_gap(s: &str) -> Result<f64, String> {
    let gap: f64 = s.trim().parse().map_err(|_| format!("invalid gap: {s}"))?;
    if !gap.is_finite() || gap < 0.0 {
        return Err(format!("gap must be finite and >= 0, got: {s}"));
    }
    Ok(gap)
}

/// A screenshot clip region in page CSS pixels: `X,Y,WxH`.
#[derive(Clone, Copy, Debug, PartialEq)]
struct ClipRect {
    x: f64,
    y: f64,
    width: f64,
    height: f64,
}

impl std::str::FromStr for ClipRect {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let bad = || format!("expected X,Y,WxH (e.g. 0,0,1920x2500), got: {s}");
        let (x, rest) = s.split_once(',').ok_or_else(bad)?;
        let (y, size) = rest.split_once(',').ok_or_else(bad)?;
        let (w, h) = size.split_once('x').ok_or_else(bad)?;
        let x: f64 = x.trim().parse().map_err(|_| format!("invalid x: {x}"))?;
        let y: f64 = y.trim().parse().map_err(|_| format!("invalid y: {y}"))?;
        let width: f64 = w
            .trim()
            .parse()
            .map_err(|_| format!("invalid width: {w}"))?;
        let height: f64 = h
            .trim()
            .parse()
            .map_err(|_| format!("invalid height: {h}"))?;
        if !x.is_finite() || !y.is_finite() {
            return Err(format!("coordinates must be finite, got: {s}"));
        }
        if !(width.is_finite() && height.is_finite()) || width <= 0.0 || height <= 0.0 {
            return Err(format!("dimensions must be > 0, got: {width}x{height}"));
        }
        Ok(ClipRect {
            x,
            y,
            width,
            height,
        })
    }
}

impl std::fmt::Display for ClipRect {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{},{},{}x{}", self.x, self.y, self.width, self.height)
    }
}

#[derive(Parser)]
#[command(
    name = "khora",
    about = "Web app QA automation via Chrome DevTools Protocol",
    // Not clap's default `version` (the bare `CARGO_PKG_VERSION`): a build made
    // past the release tag carries a `+<commits>.g<sha>` marker so a version
    // read cannot understate the binary's command surface. See `build.rs`.
    version = env!("KHORA_BUILD_VERSION")
)]
struct Cli {
    #[arg(
        short,
        long,
        default_value = "text",
        global = true,
        env = "KHORA_FORMAT"
    )]
    format: OutputFormat,

    #[arg(
        short,
        long,
        default_value = "5000",
        global = true,
        env = "KHORA_TIMEOUT"
    )]
    timeout: u64,

    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Start Chrome and create a new session
    Launch {
        /// Show browser window (default is headless)
        #[arg(long)]
        visible: bool,
        /// Chrome window size as WxH (e.g. 1920x1080)
        #[arg(long, default_value_t = WindowSize { width: 1920, height: 1080 })]
        window_size: WindowSize,
    },

    /// Join a Chrome you already started, without launching or owning one
    ///
    /// Start Chrome yourself with `--remote-debugging-port` (on Chrome 136+ a
    /// non-default `--user-data-dir` is required too), e.g. on macOS:
    ///   "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome" \
    ///     --remote-debugging-port=9222 --user-data-dir=$HOME/.chrome-khora
    ///
    /// ENDPOINT is a port, `host:port`, or a full `ws://` browser URL; without
    /// it, --port (default 9222) on localhost is used. The session drives one
    /// tab: the most recently active page by default, or --target. Change it
    /// later with `use-target`. `kill` only disconnects and forgets the
    /// session — the browser is never closed. Emulation (set-viewport,
    /// emulate-media, ...) applies to your real, visible tab.
    Attach {
        /// Port, host:port, or ws:// browser endpoint (default: localhost:--port)
        #[arg(conflicts_with = "port")]
        endpoint: Option<String>,
        /// Remote-debugging port on localhost
        #[arg(long, default_value_t = khora_cdp::attach::DEFAULT_PORT)]
        port: u16,
        /// Target ID of the tab to drive (see `khora targets`); default is the
        /// most recently active page
        #[arg(long)]
        target: Option<String>,
    },

    /// Pin a session to a different tab (target ID from `targets`)
    ///
    /// Every later command drives that tab. Works on launched sessions too.
    UseTarget {
        /// Session ID
        session: String,
        /// Target ID of a page, as listed by `khora targets`
        target: String,
    },

    /// Navigate to a URL
    Navigate {
        /// Session ID
        session: String,
        /// URL to navigate to
        url: String,
        /// Bypass the browser cache for this navigation (CDP Network.setCacheDisabled)
        #[arg(long)]
        no_cache: bool,
    },

    /// Override the viewport size (CDP Emulation.setDeviceMetricsOverride)
    ///
    /// The override sticks to the session and is re-applied on every later
    /// command, because Chrome drops device-metrics emulation when the CDP
    /// client that set it disconnects — which khora does after each invocation.
    /// Without that re-apply the next `navigate` created its document at the
    /// real window width, so the viewport survived being read but not being
    /// used. --reset drops the override and restores the real metrics.
    #[command(group = clap::ArgGroup::new("viewport_target").required(true).multiple(true))]
    SetViewport {
        /// Session ID
        session: String,
        /// Viewport size as WxH (e.g. 390x844)
        #[arg(group = "viewport_target")]
        size: Option<WindowSize>,
        /// Device pixel ratio (0 keeps the current value)
        #[arg(default_value_t = 0.0, value_parser = parse_dpr)]
        dpr: f64,
        /// Emulate a mobile device (meta-viewport handling, mobile UA hints)
        #[arg(long)]
        mobile: bool,
        /// Drop the viewport override and restore the real window's metrics
        #[arg(long, group = "viewport_target", conflicts_with_all = ["size", "dpr", "mobile"])]
        reset: bool,
    },

    /// Emulate CSS media features (CDP Emulation.setEmulatedMedia)
    ///
    /// Overrides stick to the session and are re-applied on every later
    /// command, because Chrome drops media emulation when the CDP client that
    /// set it disconnects — which khora does after each invocation. Flags
    /// accumulate; --reset clears everything.
    #[command(group = clap::ArgGroup::new("media_flags").required(true).multiple(true))]
    EmulateMedia {
        /// Session ID
        session: String,
        /// prefers-color-scheme value
        #[arg(long, group = "media_flags", value_parser = ["light", "dark", "no-preference"])]
        color_scheme: Option<String>,
        /// prefers-reduced-motion value
        #[arg(long, group = "media_flags", value_parser = ["reduce", "no-preference"])]
        reduced_motion: Option<String>,
        /// forced-colors value
        #[arg(long, group = "media_flags", value_parser = ["active", "none"])]
        forced_colors: Option<String>,
        /// Media type to emulate
        #[arg(long, group = "media_flags", value_parser = ["screen", "print"])]
        media: Option<String>,
        /// Drop all media overrides and restore Chrome's own defaults
        #[arg(long, group = "media_flags",
              conflicts_with_all = ["color_scheme", "reduced_motion", "forced_colors", "media"])]
        reset: bool,
    },

    /// Emulate a touch device (navigator.maxTouchPoints, pointer: coarse)
    ///
    /// Run this BEFORE `navigate`: 'ontouchstart' in window is decided when the
    /// document is created, so a page that feature-detects touch at load time
    /// only sees it on the next navigation. maxTouchPoints and the pointer
    /// media queries change immediately.
    ///
    /// The override sticks to the session and is re-applied on every later
    /// command, because Chrome drops touch emulation when the CDP client that
    /// set it disconnects — which khora does after each invocation.
    EmulateTouch {
        /// Session ID
        session: String,
        /// Value navigator.maxTouchPoints should report
        #[arg(long, default_value_t = 5, value_parser = clap::value_parser!(u32).range(1..=16))]
        max_points: u32,
        /// Stop emulating touch and report the real device's capabilities
        #[arg(long, conflicts_with = "max_points")]
        off: bool,
    },

    /// Emulate an on-screen keyboard by shrinking the visual viewport only
    ///
    /// Shrinks window.visualViewport.height by PX and fires `resize` on the
    /// VisualViewport object the page subscribed to. The LAYOUT viewport is
    /// left untouched, which is the whole point: a real mobile keyboard does
    /// not resize it either, so vh/dvh/% and `position: fixed` keep reporting
    /// the full height while the bottom of the shell sits behind the keyboard.
    ///
    /// Do NOT reach for `set-viewport` instead — it shrinks both viewports, so
    /// `dvh` follows, the shell resizes itself, and the bug under test vanishes
    /// into a green result.
    ///
    /// The override sticks to the session and is re-applied on every later
    /// command, so it also lands ahead of a following `navigate` and is visible
    /// to an app that reads visualViewport.height at mount.
    ///
    /// Not emulated: visualViewport.offsetTop (a real browser scrolls the
    /// layout viewport to keep a focused input above the keyboard). Nothing is
    /// focused and nothing scrolls here, so an offsetTop-based translate stays
    /// unverified.
    #[command(group = clap::ArgGroup::new("keyboard_target").required(true).multiple(false))]
    EmulateKeyboard {
        /// Session ID
        session: String,
        /// Keyboard height in CSS pixels (iOS ~336, Android ~300)
        #[arg(group = "keyboard_target", value_parser = clap::value_parser!(u32).range(1..=10_000))]
        px: Option<u32>,
        /// Retract the keyboard and restore the real visual viewport
        #[arg(long, group = "keyboard_target")]
        off: bool,
    },

    /// Find elements by CSS selector
    Find {
        /// Session ID
        session: String,
        /// CSS selector
        selector: String,
        /// Run against the frame whose URL contains this substring, instead
        /// of the main page (for elements inside an iframe)
        #[arg(long)]
        frame: Option<String>,
    },

    /// Click an element by CSS selector
    Click {
        /// Session ID
        session: String,
        /// CSS selector
        selector: String,
        /// Run against the frame whose URL contains this substring, instead
        /// of the main page (for elements inside an iframe)
        #[arg(long)]
        frame: Option<String>,
    },

    /// Type text into an element
    Type {
        /// Session ID
        session: String,
        /// CSS selector for the input element
        selector: String,
        /// Text to type
        text: String,
        /// Run against the frame whose URL contains this substring, instead
        /// of the main page (for elements inside an iframe)
        #[arg(long)]
        frame: Option<String>,
    },

    /// Type text with trusted per-character key events (CDP Input.dispatchKeyEvent)
    ///
    /// For canvas/WebGL-rendered widgets that manage their own key handling
    /// off a hidden textarea and never read `.value` (xterm.js and similar
    /// terminal emulators) — `type` silently no-ops on them since nothing
    /// listens to the `input`/`change` events it dispatches. This sends the
    /// same trusted keydown/keypress/keyup sequence a real keyboard
    /// produces. Doesn't handle control characters (Enter, Tab, ...); send
    /// those individually with `key`.
    TypeKeys {
        /// Session ID
        session: String,
        /// CSS selector for the element to focus
        selector: String,
        /// Text to type
        text: String,
        /// Clear the field before typing (text inserts at the caret, so an
        /// existing value is appended to otherwise)
        #[arg(long)]
        clear: bool,
        /// Run against the frame whose URL contains this substring, instead
        /// of the main page (for elements inside an iframe)
        #[arg(long)]
        frame: Option<String>,
    },

    /// Insert text in one CDP Input.insertText call (paste/IME-style)
    ///
    /// Focuses the element, then commits the whole string at once. Fires no
    /// key events at all — not even `keydown` — so anything gated on key
    /// handling won't see it; use `type-keys` there. One round trip instead
    /// of three per character, which is what makes it practical for long
    /// values and for fields inside a cross-origin iframe.
    InsertText {
        /// Session ID
        session: String,
        /// CSS selector for the element to focus
        selector: String,
        /// Text to insert
        text: String,
        /// Run against the frame whose URL contains this substring, instead
        /// of the main page (for elements inside an iframe)
        #[arg(long)]
        frame: Option<String>,
    },

    /// Blur the focused element, firing blur/focusout
    ///
    /// For verifying commit-on-blur and validate-on-blur fields. `key Tab`
    /// is the usual stand-in, but it also moves focus onto the next element
    /// in the tab order, firing unrelated handlers. Errors if the target
    /// isn't actually focused — blurring a non-focused element dispatches
    /// nothing, and a silent success there reads as a commit that fired.
    Blur {
        /// Session ID
        session: String,
        /// CSS selector of the element to blur (default: document.activeElement)
        selector: Option<String>,
    },

    /// Drag from one point to another with trusted mouse events (CDP Input.dispatchMouseEvent)
    Drag {
        /// Session ID
        session: String,
        /// Start point as X,Y in viewport CSS pixels (e.g. 100,250)
        #[arg(allow_hyphen_values = true)]
        from: Point,
        /// End point as X,Y in viewport CSS pixels
        #[arg(allow_hyphen_values = true)]
        to: Point,
        /// Number of intermediate mouse-move events along the path
        #[arg(long, default_value_t = 10, value_parser = clap::value_parser!(u32).range(1..))]
        steps: u32,
        /// Delay between mouse events in milliseconds
        #[arg(long, default_value_t = 16)]
        delay: u64,
    },

    /// Press the left mouse button at a point without releasing it
    ///
    /// Pairs with `mouse-move` and `mouse-up` to script a drag as separate
    /// steps, so mid-gesture state can be screenshotted between them instead
    /// of racing a backgrounded `drag`.
    MouseDown {
        /// Session ID
        session: String,
        /// Point as X,Y in viewport CSS pixels (e.g. 100,250)
        #[arg(allow_hyphen_values = true)]
        at: Point,
    },

    /// Move the mouse to a point, carrying over button state from `mouse-down`
    MouseMove {
        /// Session ID
        session: String,
        /// Point as X,Y in viewport CSS pixels
        #[arg(allow_hyphen_values = true)]
        at: Point,
    },

    /// Release the left mouse button at a point, completing a `mouse-down` gesture
    MouseUp {
        /// Session ID
        session: String,
        /// Point as X,Y in viewport CSS pixels
        #[arg(allow_hyphen_values = true)]
        at: Point,
    },

    /// Click at a raw viewport point with a trusted mouse event
    ///
    /// Unlike `click`, which resolves a CSS selector, this hits whatever is
    /// actually at the point — for pixel-precise hit-target verification
    /// (overlapping elements, canvas-drawn UI, z-order) a selector can't
    /// express.
    ClickAt {
        /// Session ID
        session: String,
        /// Point as X,Y in viewport CSS pixels (e.g. 100,250)
        #[arg(allow_hyphen_values = true)]
        at: Point,
    },

    /// Double-click at a raw viewport point with trusted mouse events
    DblclickAt {
        /// Session ID
        session: String,
        /// Point as X,Y in viewport CSS pixels (e.g. 100,250)
        #[arg(allow_hyphen_values = true)]
        at: Point,
    },

    /// Scroll with a trusted native wheel event (CDP Input.dispatchMouseEvent)
    ///
    /// Unlike `eval`-based scrolling, this drives Chromium's real scroll
    /// pipeline — needed to verify scroll chaining and `overscroll-behavior`,
    /// which a synthetic WheelEvent dispatch never reaches.
    Wheel {
        /// Session ID
        session: String,
        /// Point as X,Y in viewport CSS pixels (e.g. 100,250)
        #[arg(allow_hyphen_values = true)]
        at: Point,
        /// Scroll delta as dX,dY in CSS pixels (e.g. 0,300 scrolls down)
        #[arg(allow_hyphen_values = true)]
        delta: Point,
    },

    /// Tap at a raw viewport point with trusted touch events (CDP Input.dispatchTouchEvent)
    ///
    /// Unlike `click-at`, this produces real TouchEvents — for touch-only
    /// handlers and the pointer sequence a phone generates, which the mouse
    /// path never takes.
    Touch {
        /// Session ID
        session: String,
        /// Point as X,Y in viewport CSS pixels (e.g. 100,250)
        #[arg(allow_hyphen_values = true)]
        at: Point,
    },

    /// Swipe between two points with trusted touch events (CDP Input.dispatchTouchEvent)
    ///
    /// The only way to exercise `touch-action`, which governs touch panning
    /// exclusively: a trusted `wheel` can't reach it, and synthetic
    /// TouchEvents from `eval` never enter Chromium's scroll pipeline.
    Swipe {
        /// Session ID
        session: String,
        /// Start point as X,Y in viewport CSS pixels (e.g. 200,600)
        #[arg(allow_hyphen_values = true)]
        from: Point,
        /// End point as X,Y in viewport CSS pixels
        #[arg(allow_hyphen_values = true)]
        to: Point,
        /// Number of intermediate touch-move events along the path
        #[arg(long, default_value_t = 10, value_parser = clap::value_parser!(u32).range(1..))]
        steps: u32,
        /// Delay between touch events in milliseconds
        #[arg(long, default_value_t = 16)]
        delay: u64,
    },

    /// Pinch two fingers around a point, spreading or squeezing the gap
    /// between them (CDP Input.dispatchTouchEvent)
    ///
    /// `swipe` dispatches a single contact, so pinch-zoom — defined by the
    /// distance between two — is out of its reach. The fingers sit `gap / 2`
    /// either side of the point on the horizontal axis.
    Pinch {
        /// Session ID
        session: String,
        /// Center point as X,Y in viewport CSS pixels (e.g. 400,300)
        #[arg(allow_hyphen_values = true)]
        at: Point,
        /// Starting gap between the two fingers, in CSS pixels
        #[arg(long, value_parser = parse_gap)]
        from: f64,
        /// Ending gap between the two fingers, in CSS pixels
        #[arg(long, value_parser = parse_gap)]
        to: f64,
        /// Number of intermediate touch-move events across the gap change
        #[arg(long, default_value_t = 10, value_parser = clap::value_parser!(u32).range(1..))]
        steps: u32,
        /// Delay between touch events in milliseconds
        #[arg(long, default_value_t = 16)]
        delay: u64,
    },

    /// Press and hold at a point with trusted touch events, then release
    ///
    /// For press-and-hold gestures a tap can't reach (context menus, drag
    /// activation delays), which start a timer on `touchstart` that an early
    /// `touchend` cancels — so the hold has to be a real wait.
    LongPress {
        /// Session ID
        session: String,
        /// Point as X,Y in viewport CSS pixels (e.g. 100,250)
        #[arg(allow_hyphen_values = true)]
        at: Point,
        /// How long to hold the touch down, in milliseconds
        #[arg(long, default_value_t = 600)]
        duration: u64,
    },

    /// Press a key combo with a trusted key event (CDP Input.dispatchKeyEvent)
    ///
    /// For modifier shortcuts (Cmd+D, Cmd+S, Ctrl+Shift+I, ...) that
    /// page-level KeyboardEvent dispatch can't simulate as trusted. Combo is
    /// `+`-separated; the last segment is the key (a single letter/digit/
    /// punctuation character such as `/`, a punctuation code name such as
    /// Slash/Period/Comma, or a named key like Enter/Escape/Tab/Backspace/Delete/Space/ArrowUp),
    /// everything before it a modifier (Cmd/Meta/Command, Ctrl/Control,
    /// Alt/Option, Shift).
    Key {
        /// Session ID
        session: String,
        /// Key combo, e.g. `Cmd+D`, `Ctrl+Shift+I`, `Escape`
        combo: String,
    },

    /// Capture a screenshot
    Screenshot {
        /// Session ID
        session: String,
        /// Output file path (default: khora-screenshot.png)
        #[arg(long, short)]
        output: Option<String>,
        /// CSS selector to crop the shot to; errors if it matches nothing
        #[arg(long, short)]
        selector: Option<String>,
        /// Capture an explicit page region as X,Y,WxH in CSS pixels
        /// (e.g. 0,0,1920x2500) — reaches content the document content size
        /// does not cover, such as a tall fixed overlay on a non-scrolling page
        #[arg(long, conflicts_with_all = ["selector", "viewport", "full_page"])]
        clip: Option<ClipRect>,
        /// Capture the whole scrollable page (the default)
        #[arg(long, conflicts_with_all = ["viewport", "selector"])]
        full_page: bool,
        /// Capture only the visible viewport instead of the whole page
        #[arg(long, conflicts_with = "selector")]
        viewport: bool,
    },

    /// Get text content of matching elements
    Text {
        /// Session ID
        session: String,
        /// CSS selector
        selector: String,
    },

    /// Get attribute value of an element
    Attribute {
        /// Session ID
        session: String,
        /// CSS selector
        selector: String,
        /// Attribute name
        attr: String,
    },

    /// Wait for an element to appear
    WaitFor {
        /// Session ID
        session: String,
        /// CSS selector
        selector: String,
        /// Timeout in milliseconds
        #[arg(long)]
        timeout: Option<u64>,
    },

    /// Wait for an element to disappear
    WaitGone {
        /// Session ID
        session: String,
        /// CSS selector
        selector: String,
        /// Timeout in milliseconds
        #[arg(long)]
        timeout: Option<u64>,
    },

    /// List the browser's open targets (tabs, workers) for a session
    ///
    /// Shows type, url and title per target, plus two independent flags:
    /// `active` (Chrome's foreground tab) and `driven` (the one every other
    /// khora command operates on). A `driven` target that isn't `active` is
    /// the background-tab state that silently corrupts trusted key input —
    /// the failure mode behind mesa task 551. Read-only: unlike the other
    /// commands it never creates a tab when the browser has none.
    #[command(alias = "pages")]
    Targets {
        /// Session ID
        session: String,
    },

    /// Read console messages
    Console {
        /// Session ID
        session: String,
    },

    /// List captured network requests (fetch and XHR)
    Network {
        /// Session ID
        session: String,
    },

    /// Execute JavaScript and return the result
    Eval {
        /// Session ID
        session: String,
        /// JavaScript expression
        js: String,
    },

    /// Close browser and clean up session
    Kill {
        /// Session ID (omit with --all to kill every session)
        #[arg(required_unless_present = "all", conflicts_with = "all")]
        session: Option<String>,
        /// Kill all active sessions
        #[arg(long)]
        all: bool,
    },

    /// Check if a session is still alive, and whether its browser still responds
    Status {
        /// Session ID (omit to list all sessions)
        session: Option<String>,
        /// Exit non-zero (4) when the browser is running but unresponsive,
        /// for `khora status $S --check || relaunch` in scripts. Without it
        /// the degraded state is reported and the command still exits 0, so
        /// existing callers are unaffected.
        #[arg(long)]
        check: bool,
    },

    /// Reap stale (dead-process) sessions; optionally kill live or old sessions
    Reap {
        /// Also kill live sessions (same as kill --all)
        #[arg(long)]
        all: bool,
        /// Kill sessions older than this duration (e.g. 30m, 2h, 24h, 0s)
        #[arg(long)]
        older_than: Option<String>,
        /// Also delete orphaned Chrome user data directories left in the temp
        /// dir by earlier launches whose session record is already gone
        #[arg(long)]
        purge_data_dirs: bool,
    },
}

#[tokio::main]
async fn main() -> ExitCode {
    // Diagnostics go to stderr: stdout is the command's result, and callers
    // pipe it (`khora eval ... | jq`). tracing_subscriber's default writer is
    // stdout, which silently corrupts that output whenever RUST_LOG is set.
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .with_writer(std::io::stderr)
        .init();

    let cli = Cli::parse();

    match run(&cli).await {
        Ok(output) => {
            if !output.is_empty() {
                use std::io::Write;
                let mut stdout = std::io::stdout().lock();
                if let Err(e) = writeln!(stdout, "{output}").and_then(|()| stdout.flush()) {
                    // Reader of our pipe exited (e.g. `khora ... | jq -r .id`):
                    // not our error, exit quietly instead of panicking.
                    if e.kind() == std::io::ErrorKind::BrokenPipe {
                        return ExitCode::SUCCESS;
                    }
                    eprintln!("error: {e}");
                    return ExitCode::FAILURE;
                }
            }
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::from(e.exit_code() as u8)
        }
    }
}

/// Write a command's report to stdout on a path that then returns an error.
///
/// `main` only prints the `Ok` arm, but `status --check` has to do both: the
/// per-layer detail *is* the justification for the exit code. Errors are
/// ignored — a broken pipe or a full disk cannot change the verdict, and the
/// process is about to exit non-zero regardless.
fn emit_report(output: &str) {
    use std::io::Write;
    let mut stdout = std::io::stdout().lock();
    let _ = writeln!(stdout, "{output}").and_then(|()| stdout.flush());
}

/// The health of a browser khora could not connect to at all: every layer
/// failed, for the one reason. Reporting `None` here instead would read as
/// "not probed", which is the one thing an unreachable browser is not.
fn unreachable_health(reason: &str) -> khora_core::element::SessionHealth {
    let check = || khora_core::element::HealthCheck {
        ok: Some(false),
        ms: 0,
        detail: Some(reason.to_string()),
    };
    khora_core::element::SessionHealth {
        protocol: check(),
        renderer: check(),
        compositor: check(),
    }
}

/// Parse a Go-style duration string into a `std::time::Duration`.
/// Supported suffixes: `s` (seconds), `m` (minutes), `h` (hours).
fn parse_duration(s: &str) -> Result<std::time::Duration, String> {
    if s.is_empty() {
        return Err("empty duration".to_string());
    }
    let (num_str, secs_per_unit) = if let Some(n) = s.strip_suffix('s') {
        (n, 1u64)
    } else if let Some(n) = s.strip_suffix('m') {
        (n, 60u64)
    } else if let Some(n) = s.strip_suffix('h') {
        (n, 3600u64)
    } else {
        return Err(format!("unsupported unit in {s:?} — use s, m, or h"));
    };
    let n: u64 = num_str
        .parse()
        .map_err(|_| format!("invalid number {num_str:?} in duration {s:?}"))?;
    Ok(std::time::Duration::from_secs(n * secs_per_unit))
}

/// Parse a device pixel ratio argument: a non-negative float (0 = keep current).
fn parse_dpr(s: &str) -> Result<f64, String> {
    let dpr: f64 = s.parse().map_err(|_| format!("invalid dpr: {s}"))?;
    if !dpr.is_finite() || dpr < 0.0 {
        return Err(format!("dpr must be >= 0, got: {s}"));
    }
    Ok(dpr)
}

/// Text-mode suffix naming the frame a command ran in, empty when it ran
/// against the main page.
fn in_frame(frame: &Option<String>) -> String {
    match frame {
        Some(f) => format!(" (frame {f})"),
        None => String::new(),
    }
}

async fn run(cli: &Cli) -> Result<String, KhoraError> {
    // Auto-reap dead sessions on every invocation — best effort.
    // Skip for `reap` itself: it handles cleanup and must report what it reaped.
    if !matches!(cli.command, Command::Reap { .. }) {
        khora_cdp::reap_stale_sessions();
    }

    match &cli.command {
        Command::Launch {
            visible,
            window_size,
        } => {
            let (client, session) =
                CdpClient::launch(!visible, (window_size.width, window_size.height)).await?;
            session.save()?;

            // Install console and network hooks for this session
            if let Err(e) = client.install_console_hook().await {
                tracing::warn!("failed to install console hook: {e}");
            }
            if let Err(e) = client.install_network_hook().await {
                tracing::warn!("failed to install network hook: {e}");
            }

            // Keep the browser alive by leaking the client
            // (the handler task keeps Chrome running)
            std::mem::forget(client);

            Ok(khora_core::output::format_session(&session, cli.format))
        }

        Command::Attach {
            endpoint,
            port,
            target,
        } => {
            let endpoint = match endpoint {
                Some(e) => khora_cdp::attach::parse_endpoint(e)?,
                None => khora_cdp::attach::Endpoint::HostPort(format!("127.0.0.1:{port}")),
            };
            let ws_url = khora_cdp::attach::resolve_ws_url(&endpoint)?;
            let pages = khora_cdp::attach::list_page_ids(&ws_url)?;
            let target_id = match target {
                Some(t) if pages.contains(t) => Some(t.clone()),
                Some(t) => return Err(KhoraError::TargetNotFound(t.clone())),
                // /json/list is most-recently-active first; pin that tab so
                // later commands keep driving it as the user switches around.
                None => match pages.first() {
                    Some(first) => Some(first.clone()),
                    // Storing no pin would let a later command open a new tab
                    // in the user's browser.
                    None => {
                        return Err(KhoraError::TargetNotFound(
                            "browser has no page targets to attach to".into(),
                        ))
                    }
                },
            };
            let created_at = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs();
            let session = SessionInfo {
                id: SessionInfo::generate_id(),
                ws_url,
                pid: 0,
                headless: false,
                created_at,
                data_dir: None,
                media: None,
                touch: None,
                viewport: None,
                keyboard: None,
                attached: true,
                target_id,
            };
            let client = CdpClient::connect(&session, cli.timeout).await?;
            session.save()?;
            if let Err(e) = client.install_console_hook().await {
                tracing::warn!("failed to install console hook: {e}");
            }
            if let Err(e) = client.install_network_hook().await {
                tracing::warn!("failed to install network hook: {e}");
            }
            // Dropping only disconnects; the browser belongs to the user.
            drop(client);

            Ok(khora_core::output::format_session(&session, cli.format))
        }

        Command::UseTarget { session, target } => {
            let mut session_info = khora_cdp::load_and_verify(session)?;
            let client = CdpClient::connect(&session_info, cli.timeout).await?;
            let found = client
                .targets()
                .await?
                .iter()
                .any(|t| t.target_type == "page" && &t.target_id == target);
            if !found {
                return Err(KhoraError::TargetNotFound(target.clone()));
            }
            session_info.target_id = Some(target.clone());
            session_info.save()?;
            Ok(khora_core::output::format_session(
                &session_info,
                cli.format,
            ))
        }

        Command::Navigate {
            session,
            url,
            no_cache,
        } => {
            let session_info = khora_cdp::load_and_verify(session)?;
            let client = CdpClient::connect(&session_info, cli.timeout).await?;
            client.navigate(url, *no_cache).await?;

            match cli.format {
                OutputFormat::Text => {
                    if *no_cache {
                        Ok(format!("Navigated to: {url} (cache bypassed)"))
                    } else {
                        Ok(format!("Navigated to: {url}"))
                    }
                }
                OutputFormat::Json => Ok(serde_json::to_string_pretty(
                    &serde_json::json!({ "action": "navigate", "url": url, "no_cache": no_cache }),
                )
                .unwrap()),
            }
        }

        Command::SetViewport {
            session,
            size,
            dpr,
            mobile,
            reset,
        } => {
            let requested = if *reset {
                None
            } else {
                // The arg group makes exactly one of `size`/`--reset` present.
                size.as_ref()
                    .map(|s| khora_core::session::ViewportEmulation {
                        width: s.width,
                        height: s.height,
                        dpr: *dpr,
                        mobile: *mobile,
                    })
            };

            let mut session_info = khora_cdp::load_and_verify(session)?;
            let client = CdpClient::connect(&session_info, cli.timeout).await?;
            client.set_viewport(requested).await?;

            // Persist only after Chrome accepted it, so a rejected value can't
            // leave later commands re-applying something that never worked.
            session_info.viewport = requested;
            session_info.save()?;

            Ok(khora_core::output::format_viewport_emulation(
                requested.as_ref(),
                cli.format,
            ))
        }

        Command::EmulateMedia {
            session,
            color_scheme,
            reduced_motion,
            forced_colors,
            media,
            reset,
        } => {
            let requested = khora_core::session::MediaEmulation {
                media: media.clone(),
                color_scheme: color_scheme.clone(),
                reduced_motion: reduced_motion.clone(),
                forced_colors: forced_colors.clone(),
            };

            let mut session_info = khora_cdp::load_and_verify(session)?;
            // Merge onto what the session already emulates, so setting one
            // feature doesn't silently drop the others.
            let mut effective = if *reset {
                khora_core::session::MediaEmulation::default()
            } else {
                session_info.media.clone().unwrap_or_default()
            };
            effective.merge(&requested);

            let client = CdpClient::connect(&session_info, cli.timeout).await?;
            client.emulate_media(&effective).await?;

            // Persist only after Chrome accepted it, so a rejected value can't
            // leave later commands re-applying something that never worked.
            session_info.media = Some(effective.clone()).filter(|m| !m.is_empty());
            session_info.save()?;

            Ok(khora_core::output::format_media_emulation(
                &effective, cli.format,
            ))
        }

        Command::EmulateTouch {
            session,
            max_points,
            off,
        } => {
            let requested = if *off {
                None
            } else {
                Some(khora_core::session::TouchEmulation {
                    max_touch_points: *max_points,
                })
            };

            let mut session_info = khora_cdp::load_and_verify(session)?;
            // Only a real change leaves the loaded document stale: re-asserting
            // the state the session already has cannot invalidate a page that
            // was navigated under it.
            let changed = session_info.touch != requested;

            let client = CdpClient::connect(&session_info, cli.timeout).await?;
            client.emulate_touch(requested).await?;

            // Persist only after Chrome accepted it, so a rejected value can't
            // leave later commands re-applying something that never worked.
            session_info.touch = requested;
            session_info.save()?;

            Ok(khora_core::output::format_touch_emulation(
                requested.as_ref(),
                changed,
                cli.format,
            ))
        }

        Command::EmulateKeyboard { session, px, off } => {
            let requested = if *off {
                None
            } else {
                // The arg group makes exactly one of `px`/`--off` present.
                px.map(|inset| khora_core::session::KeyboardEmulation { inset })
            };

            let mut session_info = khora_cdp::load_and_verify(session)?;
            let client = CdpClient::connect(&session_info, cli.timeout).await?;
            let visual_height = client.emulate_keyboard(requested).await?;

            // Persist only after the page accepted it, so a rejected value
            // can't leave later commands re-applying something that never
            // worked.
            session_info.keyboard = requested;
            session_info.save()?;

            Ok(khora_core::output::format_keyboard_emulation(
                requested.as_ref(),
                visual_height,
                cli.format,
            ))
        }

        Command::Find {
            session,
            selector,
            frame,
        } => {
            let session_info = khora_cdp::load_and_verify(session)?;
            let client = CdpClient::connect(&session_info, cli.timeout).await?;
            let elements = client
                .find_elements(selector, frame.as_deref(), cli.timeout)
                .await?;
            Ok(khora_core::output::format_elements(&elements, cli.format))
        }

        Command::Click {
            session,
            selector,
            frame,
        } => {
            let session_info = khora_cdp::load_and_verify(session)?;
            let client = CdpClient::connect(&session_info, cli.timeout).await?;
            client
                .click(selector, frame.as_deref(), cli.timeout)
                .await?;

            match cli.format {
                OutputFormat::Text => Ok(format!("Clicked: {selector}{}", in_frame(frame))),
                OutputFormat::Json => Ok(serde_json::to_string_pretty(&serde_json::json!({
                    "action": "click",
                    "selector": selector,
                    "frame": frame,
                }))
                .unwrap()),
            }
        }

        Command::Type {
            session,
            selector,
            text,
            frame,
        } => {
            let session_info = khora_cdp::load_and_verify(session)?;
            let client = CdpClient::connect(&session_info, cli.timeout).await?;
            client
                .type_text(selector, text, frame.as_deref(), cli.timeout)
                .await?;

            match cli.format {
                OutputFormat::Text => Ok(format!(
                    "Typed \"{text}\" into {selector}{}",
                    in_frame(frame)
                )),
                OutputFormat::Json => Ok(serde_json::to_string_pretty(&serde_json::json!({
                    "action": "type",
                    "selector": selector,
                    "text": text,
                    "frame": frame,
                }))
                .unwrap()),
            }
        }

        Command::TypeKeys {
            session,
            selector,
            text,
            clear,
            frame,
        } => {
            let session_info = khora_cdp::load_and_verify(session)?;
            let client = CdpClient::connect(&session_info, cli.timeout).await?;
            client
                .type_keys(selector, text, *clear, frame.as_deref(), cli.timeout)
                .await?;

            match cli.format {
                OutputFormat::Text => {
                    let how = if *clear {
                        "real keys, cleared first"
                    } else {
                        "real keys"
                    };
                    Ok(format!(
                        "Typed \"{text}\" into {selector}{} ({how})",
                        in_frame(frame)
                    ))
                }
                OutputFormat::Json => Ok(serde_json::to_string_pretty(&serde_json::json!({
                    "action": "type-keys",
                    "selector": selector,
                    "text": text,
                    "clear": clear,
                    "frame": frame,
                }))
                .unwrap()),
            }
        }

        Command::InsertText {
            session,
            selector,
            text,
            frame,
        } => {
            let session_info = khora_cdp::load_and_verify(session)?;
            let client = CdpClient::connect(&session_info, cli.timeout).await?;
            client
                .insert_text(selector, text, frame.as_deref(), cli.timeout)
                .await?;

            match cli.format {
                OutputFormat::Text => Ok(format!(
                    "Inserted \"{text}\" into {selector}{}",
                    in_frame(frame)
                )),
                OutputFormat::Json => Ok(serde_json::to_string_pretty(&serde_json::json!({
                    "action": "insert-text",
                    "selector": selector,
                    "text": text,
                    "frame": frame,
                }))
                .unwrap()),
            }
        }

        Command::Blur { session, selector } => {
            let session_info = khora_cdp::load_and_verify(session)?;
            let client = CdpClient::connect(&session_info, cli.timeout).await?;
            let element = client.blur(selector.as_deref()).await?;

            match cli.format {
                OutputFormat::Text => Ok(format!("Blurred: {element}")),
                OutputFormat::Json => Ok(serde_json::to_string_pretty(&serde_json::json!({
                    "action": "blur",
                    "selector": selector,
                    "element": element,
                }))
                .unwrap()),
            }
        }

        Command::Drag {
            session,
            from,
            to,
            steps,
            delay,
        } => {
            let session_info = khora_cdp::load_and_verify(session)?;
            let client = CdpClient::connect(&session_info, cli.timeout).await?;
            client
                .drag((from.x, from.y), (to.x, to.y), *steps, *delay, cli.timeout)
                .await?;

            match cli.format {
                OutputFormat::Text => Ok(format!("Dragged: {from} -> {to} ({steps} steps)")),
                OutputFormat::Json => Ok(serde_json::to_string_pretty(&serde_json::json!({
                    "action": "drag",
                    "from": { "x": from.x, "y": from.y },
                    "to": { "x": to.x, "y": to.y },
                    "steps": steps,
                    "delay_ms": delay,
                }))
                .unwrap()),
            }
        }

        Command::MouseDown { session, at } => {
            let session_info = khora_cdp::load_and_verify(session)?;
            let client = CdpClient::connect(&session_info, cli.timeout).await?;
            client.mouse_down((at.x, at.y), cli.timeout).await?;

            match cli.format {
                OutputFormat::Text => Ok(format!("Mouse down: {at}")),
                OutputFormat::Json => Ok(serde_json::to_string_pretty(&serde_json::json!({
                    "action": "mouse-down",
                    "at": { "x": at.x, "y": at.y },
                }))
                .unwrap()),
            }
        }

        Command::MouseMove { session, at } => {
            let session_info = khora_cdp::load_and_verify(session)?;
            let client = CdpClient::connect(&session_info, cli.timeout).await?;
            client.mouse_move((at.x, at.y), cli.timeout).await?;

            match cli.format {
                OutputFormat::Text => Ok(format!("Mouse moved: {at}")),
                OutputFormat::Json => Ok(serde_json::to_string_pretty(&serde_json::json!({
                    "action": "mouse-move",
                    "at": { "x": at.x, "y": at.y },
                }))
                .unwrap()),
            }
        }

        Command::MouseUp { session, at } => {
            let session_info = khora_cdp::load_and_verify(session)?;
            let client = CdpClient::connect(&session_info, cli.timeout).await?;
            client.mouse_up((at.x, at.y), cli.timeout).await?;

            match cli.format {
                OutputFormat::Text => Ok(format!("Mouse up: {at}")),
                OutputFormat::Json => Ok(serde_json::to_string_pretty(&serde_json::json!({
                    "action": "mouse-up",
                    "at": { "x": at.x, "y": at.y },
                }))
                .unwrap()),
            }
        }

        Command::ClickAt { session, at } => {
            let session_info = khora_cdp::load_and_verify(session)?;
            let client = CdpClient::connect(&session_info, cli.timeout).await?;
            client.click_at((at.x, at.y), cli.timeout).await?;

            match cli.format {
                OutputFormat::Text => Ok(format!("Clicked at: {at}")),
                OutputFormat::Json => Ok(serde_json::to_string_pretty(&serde_json::json!({
                    "action": "click-at",
                    "at": { "x": at.x, "y": at.y },
                }))
                .unwrap()),
            }
        }

        Command::DblclickAt { session, at } => {
            let session_info = khora_cdp::load_and_verify(session)?;
            let client = CdpClient::connect(&session_info, cli.timeout).await?;
            client.dblclick_at((at.x, at.y), cli.timeout).await?;

            match cli.format {
                OutputFormat::Text => Ok(format!("Double-clicked at: {at}")),
                OutputFormat::Json => Ok(serde_json::to_string_pretty(&serde_json::json!({
                    "action": "dblclick-at",
                    "at": { "x": at.x, "y": at.y },
                }))
                .unwrap()),
            }
        }

        Command::Wheel { session, at, delta } => {
            let session_info = khora_cdp::load_and_verify(session)?;
            let client = CdpClient::connect(&session_info, cli.timeout).await?;
            client
                .wheel((at.x, at.y), (delta.x, delta.y), cli.timeout)
                .await?;

            match cli.format {
                OutputFormat::Text => Ok(format!("Scrolled at: {at} by {delta}")),
                OutputFormat::Json => Ok(serde_json::to_string_pretty(&serde_json::json!({
                    "action": "wheel",
                    "at": { "x": at.x, "y": at.y },
                    "delta": { "x": delta.x, "y": delta.y },
                }))
                .unwrap()),
            }
        }

        Command::Touch { session, at } => {
            let session_info = khora_cdp::load_and_verify(session)?;
            let client = CdpClient::connect(&session_info, cli.timeout).await?;
            client.touch((at.x, at.y), cli.timeout).await?;

            match cli.format {
                OutputFormat::Text => Ok(format!("Tapped at: {at}")),
                OutputFormat::Json => Ok(serde_json::to_string_pretty(&serde_json::json!({
                    "action": "touch",
                    "at": { "x": at.x, "y": at.y },
                }))
                .unwrap()),
            }
        }

        Command::Swipe {
            session,
            from,
            to,
            steps,
            delay,
        } => {
            let session_info = khora_cdp::load_and_verify(session)?;
            let client = CdpClient::connect(&session_info, cli.timeout).await?;
            client
                .swipe((from.x, from.y), (to.x, to.y), *steps, *delay, cli.timeout)
                .await?;

            match cli.format {
                OutputFormat::Text => Ok(format!("Swiped: {from} -> {to}")),
                OutputFormat::Json => Ok(serde_json::to_string_pretty(&serde_json::json!({
                    "action": "swipe",
                    "from": { "x": from.x, "y": from.y },
                    "to": { "x": to.x, "y": to.y },
                    "steps": steps,
                    "delay_ms": delay,
                }))
                .unwrap()),
            }
        }

        Command::Pinch {
            session,
            at,
            from,
            to,
            steps,
            delay,
        } => {
            let session_info = khora_cdp::load_and_verify(session)?;
            let client = CdpClient::connect(&session_info, cli.timeout).await?;
            client
                .pinch((at.x, at.y), *from, *to, *steps, *delay, cli.timeout)
                .await?;

            match cli.format {
                OutputFormat::Text => Ok(format!("Pinched at: {at} gap {from} -> {to}")),
                OutputFormat::Json => Ok(serde_json::to_string_pretty(&serde_json::json!({
                    "action": "pinch",
                    "at": { "x": at.x, "y": at.y },
                    "from_gap": from,
                    "to_gap": to,
                    "steps": steps,
                    "delay_ms": delay,
                }))
                .unwrap()),
            }
        }

        Command::LongPress {
            session,
            at,
            duration,
        } => {
            let session_info = khora_cdp::load_and_verify(session)?;
            let client = CdpClient::connect(&session_info, cli.timeout).await?;
            client
                .long_press((at.x, at.y), *duration, cli.timeout)
                .await?;

            match cli.format {
                OutputFormat::Text => Ok(format!("Long-pressed at: {at} for {duration}ms")),
                OutputFormat::Json => Ok(serde_json::to_string_pretty(&serde_json::json!({
                    "action": "long-press",
                    "at": { "x": at.x, "y": at.y },
                    "duration_ms": duration,
                }))
                .unwrap()),
            }
        }

        Command::Key { session, combo } => {
            let session_info = khora_cdp::load_and_verify(session)?;
            let client = CdpClient::connect(&session_info, cli.timeout).await?;
            client.key_press(combo, cli.timeout).await?;

            match cli.format {
                OutputFormat::Text => Ok(format!("Pressed: {combo}")),
                OutputFormat::Json => Ok(serde_json::to_string_pretty(&serde_json::json!({
                    "action": "key",
                    "combo": combo,
                }))
                .unwrap()),
            }
        }

        Command::Screenshot {
            session,
            output,
            selector,
            clip,
            full_page: _,
            viewport,
        } => {
            let session_info = khora_cdp::load_and_verify(session)?;
            let client = CdpClient::connect(&session_info, cli.timeout).await?;
            // --full-page names the default, so only --viewport changes anything.
            let clip = clip.map(|c| (c.x, c.y, c.width, c.height));
            let png_bytes = client
                .screenshot(selector.as_deref(), clip, !viewport)
                .await?;

            let path = PathBuf::from(output.as_deref().unwrap_or("khora-screenshot.png"));
            std::fs::write(&path, &png_bytes)?;

            match cli.format {
                OutputFormat::Text => Ok(format!(
                    "Screenshot saved: {} ({} bytes)",
                    path.display(),
                    png_bytes.len()
                )),
                OutputFormat::Json => Ok(serde_json::to_string_pretty(&serde_json::json!({
                    "path": path.display().to_string(),
                    "format": "png",
                    "size": png_bytes.len(),
                }))
                .unwrap()),
            }
        }

        Command::Text { session, selector } => {
            let session_info = khora_cdp::load_and_verify(session)?;
            let client = CdpClient::connect(&session_info, cli.timeout).await?;
            let texts = client.get_text(selector).await?;
            Ok(khora_core::output::format_text(&texts, cli.format))
        }

        Command::Attribute {
            session,
            selector,
            attr,
        } => {
            let session_info = khora_cdp::load_and_verify(session)?;
            let client = CdpClient::connect(&session_info, cli.timeout).await?;
            let value = client.get_attribute(selector, attr).await?;

            match cli.format {
                OutputFormat::Text => Ok(value.unwrap_or_else(|| "(null)".to_string())),
                OutputFormat::Json => Ok(serde_json::to_string_pretty(&serde_json::json!({
                    "selector": selector,
                    "attribute": attr,
                    "value": value,
                }))
                .unwrap()),
            }
        }

        Command::WaitFor {
            session,
            selector,
            timeout,
        } => {
            let session_info = khora_cdp::load_and_verify(session)?;
            let client = CdpClient::connect(&session_info, cli.timeout).await?;
            let t = timeout.unwrap_or(cli.timeout);
            client.wait_for(selector, t).await?;

            match cli.format {
                OutputFormat::Text => Ok(format!("Found: {selector}")),
                OutputFormat::Json => Ok(serde_json::to_string_pretty(
                    &serde_json::json!({ "status": "found", "selector": selector }),
                )
                .unwrap()),
            }
        }

        Command::WaitGone {
            session,
            selector,
            timeout,
        } => {
            let session_info = khora_cdp::load_and_verify(session)?;
            let client = CdpClient::connect(&session_info, cli.timeout).await?;
            let t = timeout.unwrap_or(cli.timeout);
            client.wait_gone(selector, t).await?;

            match cli.format {
                OutputFormat::Text => Ok(format!("Gone: {selector}")),
                OutputFormat::Json => Ok(serde_json::to_string_pretty(
                    &serde_json::json!({ "status": "gone", "selector": selector }),
                )
                .unwrap()),
            }
        }

        Command::Targets { session } => {
            let session_info = khora_cdp::load_and_verify(session)?;
            let client = CdpClient::connect(&session_info, cli.timeout).await?;
            let targets = client.targets().await?;
            Ok(khora_core::output::format_targets(&targets, cli.format))
        }

        Command::Console { session } => {
            let session_info = khora_cdp::load_and_verify(session)?;
            let client = CdpClient::connect(&session_info, cli.timeout).await?;
            let messages = client.console_messages().await?;
            Ok(khora_core::output::format_console(&messages, cli.format))
        }

        Command::Network { session } => {
            let session_info = khora_cdp::load_and_verify(session)?;
            let client = CdpClient::connect(&session_info, cli.timeout).await?;
            let requests = client.network_requests().await?;
            Ok(khora_core::output::format_network(&requests, cli.format))
        }

        Command::Eval { session, js } => {
            let session_info = khora_cdp::load_and_verify(session)?;
            let client = CdpClient::connect(&session_info, cli.timeout).await?;
            let result = client.eval(js).await?;

            match cli.format {
                OutputFormat::Text => Ok(match &result {
                    serde_json::Value::String(s) => s.clone(),
                    other => serde_json::to_string_pretty(other).unwrap_or_default(),
                }),
                OutputFormat::Json => Ok(serde_json::to_string_pretty(&result).unwrap_or_default()),
            }
        }

        Command::Kill { session, all } => {
            let sessions_to_kill: Vec<_> = if *all {
                SessionInfo::list_all()?
            } else {
                let id = session.as_deref().unwrap();
                vec![khora_cdp::load_and_verify(id)?]
            };

            let mut killed = Vec::new();
            for info in &sessions_to_kill {
                if info.attached {
                    // The browser is the user's: forget the session, touch
                    // nothing else (no Browser.close, no signal, no data dir).
                    let _ = SessionInfo::remove(&info.id);
                    killed.push(info.id.clone());
                    continue;
                }
                match CdpClient::connect(info, cli.timeout).await {
                    Ok(client) => {
                        let _ = client.close().await;
                    }
                    Err(KhoraError::Timeout(_)) => {
                        // Connect reached a live websocket but Chrome never
                        // answered — a wedged process, not a dead one, so
                        // unlike SessionDead below it's still safe (and
                        // necessary) to signal this specific PID directly
                        // rather than leaving it running forever.
                        khora_cdp::kill_process(info.pid).await;
                        if let Some(ref dir) = info.data_dir {
                            khora_cdp::cleanup_data_dir(dir);
                        }
                    }
                    Err(_) => {
                        // Connect failed — Chrome is already gone, or this PID has
                        // since been recycled by an unrelated process. Either way we
                        // have no verified handle to it, so don't signal the PID —
                        // just clean up our own bookkeeping.
                        if let Some(ref dir) = info.data_dir {
                            khora_cdp::cleanup_data_dir(dir);
                        }
                    }
                }
                let _ = SessionInfo::remove(&info.id);
                killed.push(info.id.clone());
            }

            match cli.format {
                OutputFormat::Text => {
                    if killed.len() == 1 {
                        Ok(format!("Killed session: {}", killed[0]))
                    } else {
                        Ok(format!(
                            "Killed {} sessions: {}",
                            killed.len(),
                            killed.join(", ")
                        ))
                    }
                }
                OutputFormat::Json => Ok(serde_json::to_string_pretty(
                    &serde_json::json!({ "killed": killed }),
                )
                .unwrap()),
            }
        }

        Command::Status { session, check } => {
            if let Some(id) = session {
                match khora_cdp::load_and_verify(id) {
                    Ok(info) => {
                        let budget = std::time::Duration::from_millis(cli.timeout);
                        // A browser that refuses the connection outright is
                        // dead, and there is nothing left to probe — report
                        // every layer as unreachable rather than pretending
                        // the probe ran.
                        let (alive, health) = match CdpClient::connect(&info, cli.timeout).await {
                            Ok(client) => (client.is_alive(), client.health(budget).await),
                            Err(e) => (false, unreachable_health(&e.to_string())),
                        };

                        let output =
                            khora_core::output::format_status(&info, alive, &health, cli.format);
                        // Print before failing: the per-layer detail is the
                        // reason the exit code happened, and swallowing it
                        // would leave `--check` no more informative than the
                        // timeouts it replaces.
                        if *check {
                            if !alive {
                                emit_report(&output);
                                return Err(KhoraError::SessionDead(info.id.clone()));
                            }
                            if let Some(why) = health.failure_summary() {
                                emit_report(&output);
                                return Err(KhoraError::SessionUnhealthy(format!(
                                    "{}: {why}",
                                    info.id
                                )));
                            }
                        }
                        Ok(output)
                    }
                    Err(e) => Err(e),
                }
            } else {
                let sessions = SessionInfo::list_all()?;
                Ok(khora_core::output::format_sessions(&sessions, cli.format))
            }
        }

        Command::Reap {
            all,
            older_than,
            purge_data_dirs,
        } => {
            let now_secs = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs();

            let age_threshold = if let Some(dur_str) = older_than {
                let dur = parse_duration(dur_str)
                    .map_err(|e| KhoraError::Cdp(format!("invalid --older-than: {e}")))?;
                Some(now_secs.saturating_sub(dur.as_secs()))
            } else {
                None
            };

            let sessions = SessionInfo::list_all()?;
            let mut reaped = Vec::new();

            for info in &sessions {
                // An attached session is "dead" when its endpoint stops
                // answering; it is never judged by PID.
                let is_dead = if info.attached {
                    !khora_cdp::attach::endpoint_alive(&info.ws_url)
                } else {
                    khora_cdp::owns_dead_process(info)
                };
                let is_old = age_threshold.is_some_and(|threshold| info.created_at <= threshold);
                let should_reap = is_dead || *all || is_old;

                if !should_reap {
                    continue;
                }

                if info.attached {
                    // Disconnect only: the browser is not ours to close.
                } else if !is_dead {
                    // Live session: attempt graceful close.
                    match CdpClient::connect(info, cli.timeout).await {
                        Ok(client) => {
                            let _ = client.close().await;
                        }
                        Err(KhoraError::Timeout(_)) => {
                            // Wedged, not dead — the PID is still this
                            // session's Chrome, so signal it directly
                            // instead of leaving it running (see Kill's
                            // matching arm for the reasoning).
                            khora_cdp::kill_process(info.pid).await;
                            if let Some(ref dir) = info.data_dir {
                                khora_cdp::cleanup_data_dir(dir);
                            }
                        }
                        Err(_) => {
                            // Connect failed — no verified handle to this PID
                            // (could be a recycled PID), so don't signal it.
                            if let Some(ref dir) = info.data_dir {
                                khora_cdp::cleanup_data_dir(dir);
                            }
                        }
                    }
                } else {
                    if let Some(ref dir) = info.data_dir {
                        khora_cdp::cleanup_data_dir(dir);
                    }
                }

                let _ = SessionInfo::remove(&info.id);
                reaped.push(info.id.clone());
            }

            let purged = if *purge_data_dirs {
                // Re-list rather than reusing `sessions`: the reap loop removed
                // records, and another khora process may have created one since.
                // Whatever survives owns a live profile that must not be swept.
                let keep: Vec<_> = SessionInfo::list_all()
                    .unwrap_or_default()
                    .into_iter()
                    .filter_map(|s| s.data_dir)
                    .collect();
                Some(khora_cdp::purge_orphan_data_dirs(&keep))
            } else {
                None
            };

            Ok(khora_core::output::format_reap(&reaped, purged, cli.format))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::str::FromStr;

    #[test]
    fn parse_duration_seconds() {
        assert_eq!(
            parse_duration("0s").unwrap(),
            std::time::Duration::from_secs(0)
        );
        assert_eq!(
            parse_duration("30s").unwrap(),
            std::time::Duration::from_secs(30)
        );
    }

    #[test]
    fn parse_duration_minutes() {
        assert_eq!(
            parse_duration("30m").unwrap(),
            std::time::Duration::from_secs(1800)
        );
    }

    #[test]
    fn parse_duration_hours() {
        assert_eq!(
            parse_duration("2h").unwrap(),
            std::time::Duration::from_secs(7200)
        );
        assert_eq!(
            parse_duration("24h").unwrap(),
            std::time::Duration::from_secs(86400)
        );
    }

    #[test]
    fn parse_duration_rejects_bad_input() {
        assert!(parse_duration("").is_err());
        assert!(parse_duration("30").is_err());
        assert!(parse_duration("abcm").is_err());
        assert!(parse_duration("30d").is_err());
    }

    #[test]
    fn parse_window_size_valid() {
        assert_eq!(
            WindowSize::from_str("1920x1080").unwrap(),
            WindowSize {
                width: 1920,
                height: 1080
            }
        );
        assert_eq!(
            WindowSize::from_str("800x600").unwrap(),
            WindowSize {
                width: 800,
                height: 600
            }
        );
        assert_eq!(
            WindowSize::from_str("1x1").unwrap(),
            WindowSize {
                width: 1,
                height: 1
            }
        );
    }

    #[test]
    fn parse_window_size_rejects_missing_x() {
        assert!(WindowSize::from_str("1920").is_err());
    }

    #[test]
    fn parse_window_size_rejects_non_numeric() {
        assert!(WindowSize::from_str("abc").is_err());
        assert!(WindowSize::from_str("1920xabc").is_err());
        assert!(WindowSize::from_str("abcx1080").is_err());
    }

    #[test]
    fn parse_window_size_rejects_empty() {
        assert!(WindowSize::from_str("").is_err());
    }

    #[test]
    fn parse_window_size_rejects_zero() {
        assert!(WindowSize::from_str("0x0").is_err());
        assert!(WindowSize::from_str("1920x0").is_err());
        assert!(WindowSize::from_str("0x1080").is_err());
    }

    #[test]
    fn parse_window_size_rejects_wrong_separator() {
        assert!(WindowSize::from_str("1920X1080").is_err()); // capital X
        assert!(WindowSize::from_str("1920*1080").is_err());
        assert!(WindowSize::from_str("1920,1080").is_err());
    }

    #[test]
    fn parse_dpr_valid() {
        assert_eq!(parse_dpr("0").unwrap(), 0.0);
        assert_eq!(parse_dpr("1").unwrap(), 1.0);
        assert_eq!(parse_dpr("2.5").unwrap(), 2.5);
        assert_eq!(parse_dpr("3").unwrap(), 3.0);
    }

    #[test]
    fn parse_dpr_rejects_bad_input() {
        assert!(parse_dpr("").is_err());
        assert!(parse_dpr("abc").is_err());
        assert!(parse_dpr("-1").is_err());
        assert!(parse_dpr("inf").is_err());
        assert!(parse_dpr("NaN").is_err());
    }

    #[test]
    fn parse_point_valid() {
        assert_eq!(
            Point::from_str("100,250").unwrap(),
            Point { x: 100.0, y: 250.0 }
        );
        assert_eq!(
            Point::from_str("10.5, 20.25").unwrap(),
            Point { x: 10.5, y: 20.25 }
        );
        assert_eq!(
            Point::from_str("-5,10").unwrap(),
            Point { x: -5.0, y: 10.0 }
        );
        assert_eq!(Point::from_str("0,0").unwrap(), Point { x: 0.0, y: 0.0 });
    }

    #[test]
    fn parse_point_rejects_bad_input() {
        assert!(Point::from_str("").is_err());
        assert!(Point::from_str("100").is_err());
        assert!(Point::from_str("abc,10").is_err());
        assert!(Point::from_str("10,abc").is_err());
        assert!(Point::from_str("10x20").is_err());
        assert!(Point::from_str("inf,10").is_err());
        assert!(Point::from_str("NaN,10").is_err());
    }

    #[test]
    fn display_point_round_trip() {
        let p = Point { x: 100.0, y: 250.5 };
        assert_eq!(Point::from_str(&p.to_string()).unwrap(), p);
    }

    #[test]
    fn parse_clip_rect_valid() {
        assert_eq!(
            ClipRect::from_str("0,0,1920x2500").unwrap(),
            ClipRect {
                x: 0.0,
                y: 0.0,
                width: 1920.0,
                height: 2500.0
            }
        );
        assert_eq!(
            ClipRect::from_str("10.5, -20, 300.25x400").unwrap(),
            ClipRect {
                x: 10.5,
                y: -20.0,
                width: 300.25,
                height: 400.0
            }
        );
    }

    #[test]
    fn parse_gap_valid() {
        assert_eq!(parse_gap("100").unwrap(), 100.0);
        assert_eq!(parse_gap(" 42.5 ").unwrap(), 42.5);
        assert_eq!(parse_gap("0").unwrap(), 0.0);
    }

    #[test]
    fn parse_gap_rejects_bad_input() {
        assert!(parse_gap("").is_err());
        assert!(parse_gap("abc").is_err());
        // A negative separation would cross the two fingers over.
        assert!(parse_gap("-10").is_err());
        assert!(parse_gap("inf").is_err());
        assert!(parse_gap("NaN").is_err());
    }

    #[test]
    fn parse_clip_rect_rejects_bad_input() {
        assert!(ClipRect::from_str("").is_err());
        assert!(ClipRect::from_str("0,0").is_err());
        assert!(ClipRect::from_str("0,0,1920").is_err());
        assert!(ClipRect::from_str("0,0,1920,2500").is_err());
        assert!(ClipRect::from_str("a,0,1920x2500").is_err());
        assert!(ClipRect::from_str("0,a,1920x2500").is_err());
        assert!(ClipRect::from_str("0,0,ax2500").is_err());
        assert!(ClipRect::from_str("0,0,1920xa").is_err());
        // A zero or negative region has no pixels to capture.
        assert!(ClipRect::from_str("0,0,0x2500").is_err());
        assert!(ClipRect::from_str("0,0,1920x-1").is_err());
        assert!(ClipRect::from_str("inf,0,1920x2500").is_err());
        assert!(ClipRect::from_str("0,0,infx2500").is_err());
        assert!(ClipRect::from_str("NaN,0,1920x2500").is_err());
    }

    #[test]
    fn display_clip_rect_round_trip() {
        let c = ClipRect {
            x: 10.5,
            y: -20.0,
            width: 300.25,
            height: 400.0,
        };
        assert_eq!(c.to_string(), "10.5,-20,300.25x400");
        assert_eq!(ClipRect::from_str(&c.to_string()).unwrap(), c);
    }

    #[test]
    fn display_window_size_round_trip() {
        let w = WindowSize {
            width: 1920,
            height: 1080,
        };
        assert_eq!(w.to_string(), "1920x1080");
        assert_eq!(WindowSize::from_str(&w.to_string()).unwrap(), w);
    }
}

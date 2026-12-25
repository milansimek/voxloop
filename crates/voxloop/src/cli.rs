use crate::client::{DispatchStreamConnect, MAX_WAIT_SLICE, VoiceClient};
use crate::config::{
    default_attachments_dir, default_config_path, load_file_config, mask_token,
    normalize_server_url, resolve_config, save_file_config,
};
use crate::detect::{ContextOverrides, detect_context};
use crate::lint::check_spoken_text;
use clap::{Args, Parser, Subcommand, ValueEnum};
use std::fs;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use voxloop_core::{
    AttachmentRef, BROWSER_ACTION_MAX_AMOUNT, BROWSER_ACTION_MAX_ZOOM_PERCENT,
    BROWSER_ACTION_MIN_AMOUNT, BROWSER_ACTION_MIN_ZOOM_PERCENT, BrowserActionRequest,
    CreateMessageRequest, DesktopMonitorInfo, DesktopWindowInfo, MAX_MESSAGE_ATTACHMENTS,
    MAX_MESSAGE_LINKS, MessageLink,
    MessageMode, MessageStatus, OpenUrlRequest, RegisterSessionRequest, ReplyRequest, ReplyVia,
    TvPictureSettings, WindowActionRequest, attachment_ext_for_mime, attachment_local_ext,
    clamp_link_label, derive_link_label, is_http_scheme, is_valid_attachment_ext,
    is_valid_attachment_id, parse_duration, sanitized_extension_from_filename, validate_http_url,
    validate_window_action_request,
};

pub const EXIT_OK: i32 = 0;
pub const EXIT_ERROR: i32 = 1;
pub const EXIT_TIMEOUT: i32 = 4;

pub const LISTEN_STARTUP_WORKFLOW_HINT: &str = "voxloop hint: workflow — speak first with `voxloop notify \"...\"` (or `voxloop ask`) before long work or chat text, and re-arm `voxloop listen --timeout 12h --json` immediately.";
pub const LISTEN_STARTUP_SPEECH_HINT: &str = "voxloop hint: speech — write conversationally with contractions and \"...\" for natural pauses, keep it to 1-2 short sentences, and use `--link \"Label=URL\"` for links.";
pub const ASK_REPLY_HINT: &str = "voxloop hint: speak first before long chat text — run `voxloop notify \"<short reply>\"` (or `voxloop ask`) first so TTS starts immediately; use contractions & \"...\" for natural pauses and `--link \"Label=URL\"` for links.";
pub const LISTEN_DISPATCH_HINT: &str = "voxloop hint: speak first & re-arm immediately — run `voxloop notify \"<short reply>\"` and re-arm `voxloop listen --timeout 12h --json` BEFORE chat text or long work; use contractions & \"...\" for natural pauses and `--link \"Label=URL\"` for links.";

#[derive(Debug, Parser)]
#[command(
    name = "voxloop",
    version,
    about = "VoxLoop CLI for coding agents"
)]
pub struct Cli {
    /// Override the VoxLoop server URL (or set VOXLOOP_SERVER)
    #[arg(long, global = true)]
    pub server: Option<String>,

    /// Override the bearer token (or set VOXLOOP_TOKEN)
    #[arg(long, global = true)]
    pub token: Option<String>,

    #[command(subcommand)]
    pub command: Command,
}

#[derive(Debug, Subcommand)]
pub enum Command {
    /// Ask a short spoken question and optionally wait for the reply
    Ask(AskArgs),
    /// Send a fire-and-forget spoken notification
    Notify(NotifyArgs),
    /// Reply to a waiting message via text
    Reply(ReplyArgs),
    /// Dismiss an open prompt (e.g. if already answered in chat)
    Done(DoneArgs),
    /// List waiting (or all) voice messages
    List(ListArgs),
    /// Register this session and wait for human-initiated voice dispatches
    Listen(ListenArgs),
    /// List live routable sessions across VoxLoop and optional local agent-bus
    Sessions(SessionsArgs),
    /// List available voice presets from the server (for use with --voice)
    Voices(VoicesArgs),
    /// Print detected agent peer, harness, host, project, session title, and voice
    Whoami(WhoamiArgs),
    /// Read or update local voxloop configuration (~/.config/voxloop/config.json)
    Config(ConfigArgs),
    /// Open an http(s) URL in the browser on an active or targeted VoxLoop device
    Open(OpenArgs),
    /// Control a connected VoxLoop TV browser (open URLs, scroll, zoom, click, type, display, navigate, list TVs)
    Tv(TvArgs),
    /// Control open windows and monitors on a connected desktop (list, monitors, minimize/restore, focus, close, launch, screenshot)
    Window(WindowArgs),
    /// Download an attachment by ID and print its absolute local file path
    Attachment(AttachmentArgs),
}

#[derive(Debug, Args)]
pub struct AskArgs {
    /// Spoken message text (or '-' to read from stdin)
    pub message: Vec<String>,

    /// Read spoken message from stdin
    #[arg(long)]
    pub stdin: bool,

    /// Wait for the user's reply before exiting
    #[arg(long)]
    pub wait: bool,

    /// Total wait timeout when --wait is set (e.g. 30s, 5m, 12h)
    #[arg(long, default_value = "12h")]
    pub timeout: String,

    /// Comma-separated quick-tap choices (e.g. "Deploy,Wait,Cancel")
    #[arg(long)]
    pub choices: Option<String>,

    /// Attach a clickable link button (repeatable: "Label=https://..." or "https://...")
    #[arg(long = "link", value_name = "LABEL=URL|URL")]
    pub links: Vec<String>,

    /// Attach an image or file (repeatable, up to 4 per message, e.g. --attach shot.png)
    #[arg(long = "attach", value_name = "PATH")]
    pub attach: Vec<PathBuf>,

    /// Spoken language code
    #[arg(long, default_value = "en")]
    pub lang: String,

    /// Override Kokoro / TTS voice ID
    #[arg(long)]
    pub voice: Option<String>,

    /// Override speech speed for this message (0.75 to 1.50, e.g. 1.15)
    #[arg(long, value_name = "MULT")]
    pub speed: Option<f32>,

    /// Override detected agent peer name (or set VOXLOOP_PEER)
    #[arg(long)]
    pub peer: Option<String>,

    /// Override detected project name
    #[arg(long)]
    pub project: Option<String>,

    /// Set or update this session's friendly callsign name (e.g. "Maya", "Atlas")
    #[arg(long, value_name = "NAME")]
    pub name: Option<String>,

    /// Output JSON to stdout
    #[arg(long)]
    pub json: bool,
}

#[derive(Debug, Args)]
pub struct NotifyArgs {
    /// Spoken notification text (or '-' to read from stdin)
    pub message: Vec<String>,

    /// Read notification text from stdin
    #[arg(long)]
    pub stdin: bool,

    /// Attach a clickable link button (repeatable: "Label=https://..." or "https://...")
    #[arg(long = "link", value_name = "LABEL=URL|URL")]
    pub links: Vec<String>,

    /// Attach an image or file (repeatable, up to 4 per message, e.g. --attach shot.png)
    #[arg(long = "attach", value_name = "PATH")]
    pub attach: Vec<PathBuf>,

    /// Spoken language code
    #[arg(long, default_value = "en")]
    pub lang: String,

    /// Override Kokoro / TTS voice ID
    #[arg(long)]
    pub voice: Option<String>,

    /// Override speech speed for this message (0.75 to 1.50, e.g. 1.15)
    #[arg(long, value_name = "MULT")]
    pub speed: Option<f32>,

    /// Override detected agent peer name (or set VOXLOOP_PEER)
    #[arg(long)]
    pub peer: Option<String>,

    /// Override detected project name
    #[arg(long)]
    pub project: Option<String>,

    /// Set or update this session's friendly callsign name (e.g. "Maya", "Atlas")
    #[arg(long, value_name = "NAME")]
    pub name: Option<String>,

    /// Immediately transition into one-shot JSON dispatch listening after sending
    #[arg(long)]
    pub listen: bool,

    /// Listen timeout when --listen is set (e.g. 30s, 5m, 12h)
    #[arg(long = "listen-timeout", default_value = "12h", value_name = "DURATION")]
    pub listen_timeout: String,

    /// Output JSON to stdout
    #[arg(long)]
    pub json: bool,
}

#[derive(Debug, Args)]
pub struct ReplyArgs {
    /// Message ID to reply to
    pub id: String,

    /// Reply text (or '-' to read from stdin)
    pub message: Vec<String>,

    /// Read reply text from stdin
    #[arg(long)]
    pub stdin: bool,

    /// Output JSON to stdout
    #[arg(long)]
    pub json: bool,
}

#[derive(Debug, Args)]
pub struct DoneArgs {
    /// Message ID to dismiss
    pub id: String,

    /// Output JSON to stdout
    #[arg(long)]
    pub json: bool,
}

#[derive(Debug, Args)]
pub struct ListArgs {
    /// Include replied, dismissed, and expired messages
    #[arg(long)]
    pub all: bool,

    /// Output JSON to stdout
    #[arg(long)]
    pub json: bool,
}

#[derive(Debug, Args)]
pub struct ListenArgs {
    /// Override detected agent peer name (or set VOXLOOP_PEER)
    #[arg(long)]
    pub peer: Option<String>,

    /// Override detected project name
    #[arg(long)]
    pub project: Option<String>,

    /// Set or update this session's friendly callsign name (e.g. "Maya", "Atlas")
    #[arg(long, value_name = "NAME")]
    pub name: Option<String>,

    /// Total listen timeout (e.g. 30s, 5m, 12h); ignored when --stream is set
    #[arg(long, default_value = "12h")]
    pub timeout: String,

    /// Stream dispatches continuously as single-line NDJSON on stdout
    #[arg(long)]
    pub stream: bool,

    /// Output JSON to stdout
    #[arg(long)]
    pub json: bool,
}

#[derive(Debug, Args)]
pub struct SessionsArgs {
    /// Output JSON to stdout
    #[arg(long)]
    pub json: bool,
}

#[derive(Debug, Args)]
pub struct VoicesArgs {
    /// Output JSON to stdout
    #[arg(long)]
    pub json: bool,
}

#[derive(Debug, Args)]
pub struct WhoamiArgs {
    /// Override detected agent peer name (or set VOXLOOP_PEER)
    #[arg(long)]
    pub peer: Option<String>,

    /// Override detected project name
    #[arg(long)]
    pub project: Option<String>,

    /// Override Kokoro / TTS voice ID
    #[arg(long)]
    pub voice: Option<String>,

    /// Output JSON to stdout
    #[arg(long)]
    pub json: bool,
}

#[derive(Debug, Args)]
pub struct ConfigArgs {
    #[command(subcommand)]
    pub action: ConfigAction,
}

#[derive(Debug, Subcommand)]
pub enum ConfigAction {
    /// Save server URL and/or bearer token to ~/.config/voxloop/config.json (0600)
    Set(ConfigSetArgs),
    /// Display resolved server URL, token status, and config path
    Show(ConfigShowArgs),
}

#[derive(Debug, Args)]
pub struct ConfigSetArgs {
    /// Clear any stored bearer token
    #[arg(long)]
    pub clear_token: bool,
}

#[derive(Debug, Args)]
pub struct ConfigShowArgs {
    /// Output JSON to stdout
    #[arg(long)]
    pub json: bool,
}

#[derive(Debug, Args)]
pub struct OpenArgs {
    /// URL to open (strictly http:// or https://)
    pub url: String,

    /// Target device: active (default), tv, windows, linux, macos, android, device name, or exact device_id
    #[arg(long, value_name = "DEVICE")]
    pub device: Option<String>,

    /// Optional short label shown in prompts or notifications
    #[arg(long, value_name = "TEXT")]
    pub label: Option<String>,

    /// Override detected agent peer name (or set VOXLOOP_PEER)
    #[arg(long)]
    pub peer: Option<String>,

    /// Output JSON to stdout
    #[arg(long)]
    pub json: bool,
}

#[derive(Debug, Args)]
pub struct TvArgs {
    /// Target device: tv (default), device name (e.g. "Living Room"), active, or exact device_id
    #[arg(long, global = true, value_name = "DEVICE")]
    pub device: Option<String>,

    /// Override detected agent peer name (or set VOXLOOP_PEER)
    #[arg(long, global = true)]
    pub peer: Option<String>,

    /// Output JSON to stdout
    #[arg(long, global = true)]
    pub json: bool,

    #[command(subcommand)]
    pub action: TvCommand,
}

#[derive(Debug, Subcommand)]
pub enum TvCommand {
    /// Open an http(s) URL on the TV browser
    Open(TvOpenArgs),
    /// Scroll the current page on the TV browser
    Scroll(TvScrollArgs),
    /// Adjust zoom on the TV browser (in, out, reset, or set <50..300>)
    Zoom(TvZoomArgs),
    /// Navigate back in TV browser history
    Back,
    /// Navigate forward in TV browser history
    Forward,
    /// Reload the current page on the TV browser
    Reload,
    /// Click an element on the TV browser by visible text and/or CSS selector
    Click(TvClickArgs),
    /// Return the TV browser to its home screen
    Home,
    /// Type text into a focused input on the TV browser
    Type(TvTypeArgs),
    /// Switch TV display preset (standard, tv-range, soft, vivid, cycle) or adjust picture controls
    Display(TvDisplayArgs),
    /// List registered TV devices (ID, name, online status, app version, last seen)
    Devices,
}

#[derive(Debug, Args)]
pub struct TvOpenArgs {
    /// URL to open on the TV (strictly http:// or https://)
    pub url: String,

    /// Optional short label shown in prompts or notifications
    #[arg(long, value_name = "TEXT")]
    pub label: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum TvScrollDirection {
    Down,
    Up,
    Top,
    Bottom,
}

impl TvScrollDirection {
    fn as_action(self) -> &'static str {
        match self {
            Self::Down => "scroll_down",
            Self::Up => "scroll_up",
            Self::Top => "scroll_top",
            Self::Bottom => "scroll_bottom",
        }
    }
}

#[derive(Debug, Args)]
pub struct TvScrollArgs {
    /// Scroll direction: down, up, top, or bottom
    #[arg(value_enum)]
    pub direction: TvScrollDirection,

    /// Scroll distance as viewport fraction (0.05..=5.0, e.g. 0.75)
    #[arg(long, value_name = "F32")]
    pub amount: Option<f32>,
}

#[derive(Debug, Args)]
pub struct TvZoomArgs {
    #[command(subcommand)]
    pub action: TvZoomAction,
}

#[derive(Debug, Subcommand)]
pub enum TvZoomAction {
    /// Zoom in on the current page
    In,
    /// Zoom out on the current page
    Out,
    /// Reset page zoom to 100%
    Reset,
    /// Set page zoom to an explicit percentage (50..=300)
    Set(TvZoomSetArgs),
}

#[derive(Debug, Args)]
pub struct TvZoomSetArgs {
    /// Zoom percentage (50..=300)
    #[arg(value_name = "PERCENT")]
    pub percent: u16,
}

#[derive(Debug, Args)]
pub struct TvClickArgs {
    /// Visible text to click (convenience positional shorthand for --text)
    #[arg(value_name = "TEXT")]
    pub positional_text: Vec<String>,

    /// Visible text to click
    #[arg(long, value_name = "TEXT")]
    pub text: Option<String>,

    /// CSS selector of the element to click
    #[arg(long, value_name = "CSS")]
    pub selector: Option<String>,
}

#[derive(Debug, Args)]
pub struct TvTypeArgs {
    /// Text to type into the focused input on the TV
    #[arg(required = true, value_name = "TEXT")]
    pub text: Vec<String>,

    /// Press Enter / submit the form after typing
    #[arg(long)]
    pub submit: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, ValueEnum)]
pub enum TvDisplayMode {
    Standard,
    TvRange,
    Soft,
    Vivid,
    #[default]
    Cycle,
}

impl TvDisplayMode {
    fn as_wire_value(self) -> &'static str {
        match self {
            Self::Standard => "standard",
            Self::TvRange => "tv_range",
            Self::Soft => "soft",
            Self::Vivid => "vivid",
            Self::Cycle => "cycle",
        }
    }
}

#[derive(Debug, Args)]
pub struct TvDisplayArgs {
    /// Display preset: standard, tv-range, soft, vivid, or cycle (default: cycle when no picture flags are given)
    #[arg(value_enum)]
    pub mode: Option<TvDisplayMode>,

    /// Contrast multiplier (0.50..=1.50, default 1.00)
    #[arg(long, value_name = "F32", allow_hyphen_values = true)]
    pub contrast: Option<f32>,

    /// Brightness offset (-60.0..=60.0, default 0.0)
    #[arg(long, value_name = "F32", allow_hyphen_values = true)]
    pub brightness: Option<f32>,

    /// Saturation multiplier (0.00..=1.60, default 1.00)
    #[arg(long, value_name = "F32", allow_hyphen_values = true)]
    pub saturation: Option<f32>,

    /// Warmth offset (-50.0..=50.0, default 0.0)
    #[arg(long, value_name = "F32", allow_hyphen_values = true)]
    pub warmth: Option<f32>,

    /// Black level floor (0.0..=40.0, default 0.0)
    #[arg(long, value_name = "F32", allow_hyphen_values = true)]
    pub black_level: Option<f32>,

    /// White level ceiling (200.0..=255.0, default 255.0)
    #[arg(long, value_name = "F32", allow_hyphen_values = true)]
    pub white_level: Option<f32>,
}

#[derive(Debug, Args)]
pub struct WindowArgs {
    /// Target desktop device: linux (default), device name, active, or exact device_id
    #[arg(long, global = true, value_name = "DEVICE")]
    pub device: Option<String>,

    /// Override detected agent peer name (or set VOXLOOP_PEER)
    #[arg(long, global = true)]
    pub peer: Option<String>,

    /// Output JSON to stdout
    #[arg(long, global = true)]
    pub json: bool,

    #[command(subcommand)]
    pub action: WindowCommand,
}

#[derive(Debug, Subcommand)]
pub enum WindowCommand {
    /// List open user windows (with stable IDs for targeting) on the target desktop
    List,
    /// List connected monitors with stable hardware output names, geometries, and orientation
    ///
    /// Lists every connected monitor on the target desktop with its hardware output name
    /// (e.g. `DP-2`, `HDMI-A-1`), pixel geometry (`WxH+X+Y`), orientation (`portrait` /
    /// `landscape`), display scale, and model, marking the active monitor with `*`.
    /// Pass any output name, geometry (`2160x3840`), orientation (`portrait`, `vertical`,
    /// `landscape`), 1-based index (`1`, `2`), or model substring to
    /// `voxloop window screenshot --monitor <SELECTOR>`.
    Monitors,
    /// Minimize all open windows on the target desktop
    #[command(name = "minimize-all")]
    MinimizeAll,
    /// Restore all minimized windows on the target desktop
    #[command(name = "restore-all")]
    RestoreAll,
    /// Focus/activate a window by title/app query or stable window ID from `window list`
    Focus(WindowQueryArgs),
    /// Minimize window(s) by title/app query or stable window ID from `window list`
    Minimize(WindowQueryArgs),
    /// Toggle maximize on a window by title/app query or stable window ID from `window list`
    Maximize(WindowQueryArgs),
    /// Gracefully close a window by title/app query or stable window ID from `window list`
    Close(WindowQueryArgs),
    /// Launch an application on the target desktop
    Launch(WindowLaunchArgs),
    /// Capture a screenshot of the current monitor, a specific monitor, active window, full desktop, or a specific window
    ///
    /// Monitor captures accept bare `--monitor` (current pointer monitor) or
    /// `--monitor <SELECTOR>` to capture a specific monitor completely independent of mouse
    /// pointer position: by output name (`DP-2`, `HDMI-A-1`), geometry (`2160x3840`),
    /// orientation (`portrait`, `vertical`, `landscape`), 1-based index (`1`, `2`), or model
    /// substring (run `voxloop window monitors` to see connected outputs). Uses KWin
    /// `ScreenShot2.CaptureScreen` on KDE Plasma 6 (or X11 `import -crop` / Wayland `grim -o`).
    ///
    /// Targeted window captures accept a title/app query or a stable window ID from
    /// `voxloop window list` (e.g. KWin `{uuid}` with or without braces, or X11 `0x...` hex ID).
    /// On KDE Plasma 6 (Wayland & X11) installed via the `.deb`/`.rpm` package (which registers
    /// `X-KDE-DBUS-Restricted-Interfaces=org.kde.KWin.ScreenShot2`), targeted windows are captured
    /// directly from KWin by window ID in the background with no focus change or window raising
    /// (even when occluded). On X11 without KWin `ScreenShot2`, captures run directly via
    /// `import -window <id>` with no focus change. Minimized Wayland windows (unmapped by KWin)
    /// or unprivileged dev/non-KDE Wayland binaries fall back to briefly activating the window,
    /// capturing strictly active-window mode, and restoring the previous focus/desktop/minimized
    /// state; the result message states whether background capture or focus-and-restore fallback
    /// was used.
    Screenshot(WindowScreenshotArgs),
}

#[derive(Debug, Args)]
pub struct WindowQueryArgs {
    /// Window title/app query or stable window ID from `window list` (e.g. KWin `{uuid}` or X11 `0x...`)
    #[arg(required = true, value_name = "QUERY")]
    pub query: Vec<String>,
}

#[derive(Debug, Args)]
pub struct WindowLaunchArgs {
    /// Application name to launch
    #[arg(required = true, value_name = "APP")]
    pub app: Vec<String>,
}

#[derive(Debug, Args)]
pub struct WindowScreenshotArgs {
    /// Optional target: active, monitor, full, a window title/app query, or a stable window ID from `window list` (defaults to current monitor)
    #[arg(value_name = "QUERY", conflicts_with_all = ["active", "monitor", "full"])]
    pub query: Vec<String>,

    /// Capture the currently active/focused window
    #[arg(long, conflicts_with_all = ["monitor", "full", "query"])]
    pub active: bool,

    /// Capture the current pointer monitor (bare `--monitor`) or a specific monitor independent of mouse pointer position (`--monitor DP-2`, `--monitor portrait`, `--monitor 2160x3840`, `--monitor 2`, or model substring)
    #[arg(
        long,
        num_args = 0..=1,
        default_missing_value = "",
        value_name = "SELECTOR",
        conflicts_with_all = ["active", "full", "query"]
    )]
    pub monitor: Option<String>,

    /// Capture all monitors (full desktop)
    #[arg(long, conflicts_with_all = ["active", "monitor", "query"])]
    pub full: bool,
}

#[derive(Debug, Args)]
pub struct AttachmentArgs {
    /// Attachment ID (e.g. att-01...)
    pub id: String,

    /// Optional destination file path (defaults to local attachments cache)
    #[arg(long, value_name = "PATH")]
    pub out: Option<PathBuf>,
}

pub async fn run(cli: Cli) -> i32 {
    match run_inner(cli).await {
        Ok(code) => code,
        Err(err) => {
            eprintln!("error: {err}");
            EXIT_ERROR
        }
    }
}

async fn run_inner(cli: Cli) -> Result<i32, String> {
    let flag_server = cli.server.as_deref();
    let flag_token = cli.token.as_deref();

    match cli.command {
        Command::Ask(args) => handle_ask(args, flag_server, flag_token).await,
        Command::Notify(args) => handle_notify(args, flag_server, flag_token).await,
        Command::Reply(args) => handle_reply(args, flag_server, flag_token).await,
        Command::Done(args) => handle_done(args, flag_server, flag_token).await,
        Command::List(args) => handle_list(args, flag_server, flag_token).await,
        Command::Listen(args) => handle_listen(args, flag_server, flag_token).await,
        Command::Sessions(args) => handle_sessions(args, flag_server, flag_token).await,
        Command::Voices(args) => handle_voices(args, flag_server, flag_token).await,
        Command::Whoami(args) => handle_whoami(args),
        Command::Config(args) => handle_config(args, flag_server, flag_token),
        Command::Open(args) => handle_open(args, flag_server, flag_token).await,
        Command::Tv(args) => handle_tv(args, flag_server, flag_token).await,
        Command::Window(args) => handle_window(args, flag_server, flag_token).await,
        Command::Attachment(args) => handle_attachment(args, flag_server, flag_token).await,
    }
}

async fn handle_ask(
    args: AskArgs,
    flag_server: Option<&str>,
    flag_token: Option<&str>,
) -> Result<i32, String> {
    let spoken_text = read_message_text(&args.message, args.stdin)?;
    let links = parse_links(&args.links)?;
    let prepared_attachments = prepare_attachments(&args.attach)?;
    let speed = validate_speed(args.speed)?;
    let wait_timeout = if args.wait {
        Some(parse_duration(&args.timeout).map_err(|e| e.to_string())?)
    } else {
        None
    };

    for warning in check_spoken_text(&spoken_text) {
        eprintln!("{warning}");
    }

    let cfg = resolve_config(flag_server, flag_token).map_err(|e| e.to_string())?;
    let client = VoiceClient::new(&cfg.server_url, cfg.token.as_deref())
        .map_err(|e| e.to_string())?;

    let attachment_ids = upload_attachments(&client, prepared_attachments).await?;

    let ctx = detect_context(ContextOverrides {
        peer: args.peer.as_deref(),
        project: args.project.as_deref(),
        voice: args.voice.as_deref(),
    });

    let choices = parse_choices(args.choices.as_deref());
    let req = CreateMessageRequest {
        mode: MessageMode::Ask,
        agent_peer: ctx.agent_peer,
        harness: ctx.harness,
        host: ctx.host,
        project: ctx.project,
        session_title: ctx.session_title,
        nickname: normalize_name_flag(args.name),
        spoken_text,
        lang: args.lang,
        voice_id: args.voice,
        speed,
        choices,
        links,
        attachment_ids,
    };

    let created = client
        .create_message(&req)
        .await
        .map_err(|e| e.to_string())?;

    if let Some(warning) = &created.tts_warning {
        eprintln!("warning: {warning}");
    }
    if let Some(persona_hint) = format_voice_persona_hint(
        created
            .assigned_voice
            .as_deref()
            .or(Some(created.message.voice_id.as_str())),
        created.voice_label.as_deref(),
        created.voice_style_hint.as_deref(),
    ) {
        eprintln!("{persona_hint}");
    }

    let Some(timeout) = wait_timeout else {
        if args.json {
            print_json(&created)?;
        } else {
            println!("{}", created.message.id);
        }
        return Ok(EXIT_OK);
    };

    let msg_id = created.message.id;
    eprintln!("voxloop: waiting for reply to {msg_id}");

    let mut waited = client
        .wait_for_reply(&msg_id, timeout)
        .await
        .map_err(|e| e.to_string())?;

    if waited.timed_out {
        if args.json {
            print_json(&waited)?;
        } else {
            eprintln!("Timed out waiting for reply to {msg_id}");
        }
        return Ok(EXIT_TIMEOUT);
    }

    match waited.status {
        MessageStatus::Replied => {
            if !waited.reply_attachments.is_empty() {
                materialize_attachments(&client, &mut waited.reply_attachments).await;
            }
            if args.json {
                print_json(&waited)?;
            } else {
                let text = waited.reply.unwrap_or_default();
                if !text.is_empty() || waited.reply_attachments.is_empty() {
                    println!("{text}");
                }
                for att in &waited.reply_attachments {
                    if let Some(ref path) = att.local_path {
                        println!("[Attachment: {path}]");
                    } else {
                        println!("[Attachment: {} ({})]", att.id, att.url);
                    }
                }
            }
            eprintln!("{ASK_REPLY_HINT}");
            Ok(EXIT_OK)
        }
        MessageStatus::Dismissed => {
            if args.json {
                print_json(&waited)?;
            }
            Err(format!("message {msg_id} was dismissed"))
        }
        MessageStatus::Expired => {
            if args.json {
                print_json(&waited)?;
            }
            Err(format!("message {msg_id} expired"))
        }
        MessageStatus::Waiting => {
            if args.json {
                print_json(&waited)?;
            } else {
                eprintln!("Timed out waiting for reply to {msg_id}");
            }
            Ok(EXIT_TIMEOUT)
        }
    }
}

async fn handle_notify(
    args: NotifyArgs,
    flag_server: Option<&str>,
    flag_token: Option<&str>,
) -> Result<i32, String> {
    let spoken_text = read_message_text(&args.message, args.stdin)?;
    let links = parse_links(&args.links)?;
    let prepared_attachments = prepare_attachments(&args.attach)?;
    let speed = validate_speed(args.speed)?;
    let listen_timeout = if args.listen {
        Some(parse_duration(&args.listen_timeout).map_err(|e| e.to_string())?)
    } else {
        None
    };
    for warning in check_spoken_text(&spoken_text) {
        eprintln!("{warning}");
    }

    let cfg = resolve_config(flag_server, flag_token).map_err(|e| e.to_string())?;
    let client = VoiceClient::new(&cfg.server_url, cfg.token.as_deref())
        .map_err(|e| e.to_string())?;

    let attachment_ids = upload_attachments(&client, prepared_attachments).await?;

    let ctx = detect_context(ContextOverrides {
        peer: args.peer.as_deref(),
        project: args.project.as_deref(),
        voice: args.voice.as_deref(),
    });
    let nickname = normalize_name_flag(args.name);

    let req = CreateMessageRequest {
        mode: MessageMode::Notify,
        agent_peer: ctx.agent_peer.clone(),
        harness: ctx.harness,
        host: ctx.host.clone(),
        project: ctx.project.clone(),
        session_title: ctx.session_title.clone(),
        nickname: nickname.clone(),
        spoken_text,
        lang: args.lang,
        voice_id: args.voice,
        speed,
        choices: Vec::new(),
        links,
        attachment_ids,
    };

    let created = client
        .create_message(&req)
        .await
        .map_err(|e| e.to_string())?;

    if let Some(warning) = &created.tts_warning {
        eprintln!("warning: {warning}");
    }
    if let Some(persona_hint) = format_voice_persona_hint(
        created
            .assigned_voice
            .as_deref()
            .or(Some(created.message.voice_id.as_str())),
        created.voice_label.as_deref(),
        created.voice_style_hint.as_deref(),
    ) {
        eprintln!("{persona_hint}");
    }

    if let Some(timeout) = listen_timeout {
        eprintln!(
            "voxloop: sent {}; listening as {} ...",
            created.message.id, ctx.agent_peer
        );
        let register_req = RegisterSessionRequest {
            peer: ctx.agent_peer,
            harness: ctx.harness,
            host: ctx.host,
            project: ctx.project,
            title: ctx.session_title,
            nickname,
            listening: true,
        };
        return run_oneshot_listen(&client, &register_req, timeout, true, false).await;
    }

    if args.json {
        print_json(&created)?;
    } else {
        println!("{}", created.message.id);
    }

    Ok(EXIT_OK)
}

async fn handle_reply(
    args: ReplyArgs,
    flag_server: Option<&str>,
    flag_token: Option<&str>,
) -> Result<i32, String> {
    let text = read_message_text(&args.message, args.stdin)?;
    let cfg = resolve_config(flag_server, flag_token).map_err(|e| e.to_string())?;
    let client = VoiceClient::new(&cfg.server_url, cfg.token.as_deref())
        .map_err(|e| e.to_string())?;

    let req = ReplyRequest {
        text,
        via: ReplyVia::Text,
        device_id: None,
        attachment_ids: Vec::new(),
    };

    let resp = client
        .reply_message(&args.id, &req)
        .await
        .map_err(|e| e.to_string())?;

    if args.json {
        print_json(&resp)?;
    } else {
        println!("Replied to {}", resp.message.id);
    }
    Ok(EXIT_OK)
}

async fn handle_done(
    args: DoneArgs,
    flag_server: Option<&str>,
    flag_token: Option<&str>,
) -> Result<i32, String> {
    let cfg = resolve_config(flag_server, flag_token).map_err(|e| e.to_string())?;
    let client = VoiceClient::new(&cfg.server_url, cfg.token.as_deref())
        .map_err(|e| e.to_string())?;

    let payload = client
        .dismiss_message(&args.id)
        .await
        .map_err(|e| e.to_string())?;

    if args.json {
        let value = payload.unwrap_or_else(|| {
            serde_json::json!({
                "id": args.id,
                "status": "dismissed"
            })
        });
        print_json(&value)?;
    } else {
        println!("Dismissed {}", args.id);
    }
    Ok(EXIT_OK)
}

async fn handle_list(
    args: ListArgs,
    flag_server: Option<&str>,
    flag_token: Option<&str>,
) -> Result<i32, String> {
    let cfg = resolve_config(flag_server, flag_token).map_err(|e| e.to_string())?;
    let client = VoiceClient::new(&cfg.server_url, cfg.token.as_deref())
        .map_err(|e| e.to_string())?;

    let messages = client
        .list_messages(args.all)
        .await
        .map_err(|e| e.to_string())?;

    if args.json {
        print_json(&messages)?;
        return Ok(EXIT_OK);
    }

    if messages.is_empty() {
        if args.all {
            println!("No messages.");
        } else {
            println!("No waiting messages.");
        }
        return Ok(EXIT_OK);
    }

    for msg in messages {
        let preview = single_line_preview(&msg.spoken_text, 72);
        println!(
            "{}  {:<9}  {:<6}  {:<24}  {:<16}  {}",
            msg.id,
            msg.status.as_str(),
            msg.mode.as_str(),
            msg.agent_peer,
            msg.project,
            preview
        );
    }
    Ok(EXIT_OK)
}

const STREAM_BACKOFF_SECS: &[u64] = &[1, 2, 5, 10];

#[derive(serde::Serialize)]
struct StreamDispatchLine<'a, Ts: serde::Serialize> {
    #[serde(rename = "type")]
    kind: &'static str,
    peer: &'a str,
    id: &'a str,
    text: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    from_device: Option<&'a str>,
    created_at: &'a Ts,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    attachments: &'a Vec<AttachmentRef>,
    #[serde(skip_serializing_if = "Option::is_none")]
    assigned_voice: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    voice_label: Option<&'a str>,
}

fn write_ndjson_line<T: serde::Serialize>(value: &T) -> Result<bool, String> {
    let line = serde_json::to_string(value)
        .map_err(|e| format!("failed to serialize dispatch NDJSON: {e}"))?;
    let mut stdout = io::stdout().lock();
    if let Err(err) = writeln!(stdout, "{line}").and_then(|_| stdout.flush()) {
        if err.kind() == io::ErrorKind::BrokenPipe {
            return Ok(false);
        }
        return Err(format!("failed writing dispatch to stdout: {err}"));
    }
    Ok(true)
}

async fn emit_stream_dispatch_batch(
    client: &VoiceClient,
    batch: &mut voxloop_core::DispatchWaitResponse,
    fallback_voice: Option<&str>,
    fallback_voice_label: Option<&str>,
) -> Result<bool, String> {
    let assigned_voice = batch.assigned_voice.as_deref().or(fallback_voice);
    let voice_label = batch.voice_label.as_deref().or(fallback_voice_label);

    for item in &mut batch.dispatches {
        if !item.attachments.is_empty() {
            materialize_attachments(client, &mut item.attachments).await;
        }
        let peer = if item.peer.trim().is_empty() {
            batch.peer.as_str()
        } else {
            item.peer.as_str()
        };
        let line = StreamDispatchLine {
            kind: "dispatch",
            peer,
            id: item.id.as_str(),
            text: item.text.as_str(),
            from_device: item.from_device.as_deref(),
            created_at: &item.created_at,
            attachments: &item.attachments,
            assigned_voice,
            voice_label,
        };
        if !write_ndjson_line(&line)? {
            return Ok(false);
        }
    }
    Ok(true)
}

async fn shutdown_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    #[cfg(unix)]
    let terminate = async {
        if let Ok(mut sig) =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        {
            sig.recv().await;
        } else {
            std::future::pending::<()>().await;
        }
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        _ = ctrl_c => {}
        _ = terminate => {}
    }
}

fn print_listening_startup_banner(registered: &voxloop_core::RoutableSession) {
    if let Some(voice) = registered
        .assigned_voice
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        eprintln!(
            "voxloop: listening as {} (project: {}, voice: {voice})",
            registered.peer, registered.project
        );
    } else {
        eprintln!(
            "voxloop: listening as {} (project: {})",
            registered.peer, registered.project
        );
    }
    eprintln!("{LISTEN_STARTUP_WORKFLOW_HINT}");
    eprintln!("{LISTEN_STARTUP_SPEECH_HINT}");
    if let Some(persona_hint) = format_voice_persona_hint(
        registered.assigned_voice.as_deref(),
        registered.voice_label.as_deref(),
        registered.voice_style_hint.as_deref(),
    ) {
        eprintln!("{persona_hint}");
    }
}

async fn run_oneshot_listen(
    client: &VoiceClient,
    register_req: &RegisterSessionRequest,
    total_timeout: Duration,
    json: bool,
    print_banner: bool,
) -> Result<i32, String> {
    let registered = client
        .register_session(register_req)
        .await
        .map_err(|e| e.to_string())?;

    if print_banner {
        print_listening_startup_banner(&registered);
    }

    let mut waited = client
        .wait_for_dispatch(&registered.peer, total_timeout)
        .await
        .map_err(|e| e.to_string())?;

    if waited.timed_out || waited.dispatches.is_empty() {
        if json {
            print_json(&waited)?;
        } else {
            eprintln!("Timed out waiting for voice dispatch on {}", registered.peer);
        }
        return Ok(EXIT_TIMEOUT);
    }

    for item in &mut waited.dispatches {
        if !item.attachments.is_empty() {
            materialize_attachments(client, &mut item.attachments).await;
        }
    }

    if json {
        print_json(&waited)?;
    } else {
        for item in &waited.dispatches {
            if !item.text.is_empty() || item.attachments.is_empty() {
                println!("{}", item.text);
            }
            for att in &item.attachments {
                if let Some(ref path) = att.local_path {
                    println!("[Attachment: {path}]");
                } else {
                    println!("[Attachment: {} ({})]", att.id, att.url);
                }
            }
        }
    }
    eprintln!("{LISTEN_DISPATCH_HINT}");
    if let Some(persona_hint) = format_voice_persona_hint(
        waited.assigned_voice.as_deref(),
        waited.voice_label.as_deref(),
        waited.voice_style_hint.as_deref(),
    ) {
        eprintln!("{persona_hint}");
    }
    Ok(EXIT_OK)
}

async fn run_listen_stream_loop(
    client: &VoiceClient,
    register_req: &RegisterSessionRequest,
    mut registered: voxloop_core::RoutableSession,
) -> Result<i32, String> {
    let mut backoff_idx: usize = 0;
    let mut use_poll_fallback = false;
    let mut needs_reregister = false;

    loop {
        if needs_reregister {
            match client.register_session(register_req).await {
                Ok(sess) => {
                    registered = sess;
                    needs_reregister = false;
                }
                Err(err) if err.is_fatal_auth_or_client_error() => {
                    return Err(err.to_string());
                }
                Err(err) => {
                    let wait_secs = STREAM_BACKOFF_SECS[backoff_idx];
                    eprintln!(
                        "voxloop: session re-register failed ({err}); retrying in {wait_secs}s"
                    );
                    tokio::time::sleep(Duration::from_secs(wait_secs)).await;
                    backoff_idx = (backoff_idx + 1).min(STREAM_BACKOFF_SECS.len() - 1);
                    continue;
                }
            }
        }

        if !use_poll_fallback {
            match client.open_dispatch_stream(&registered.peer).await {
                Ok(DispatchStreamConnect::Unsupported) => {
                    // Older deployed VoxLoop servers without /sessions/{peer}/stream.
                    eprintln!(
                        "voxloop: server does not support session SSE stream; falling back to long-poll"
                    );
                    use_poll_fallback = true;
                    backoff_idx = 0;
                    continue;
                }
                Ok(DispatchStreamConnect::Connected(mut stream)) => {
                    let connected_at = Instant::now();
                    loop {
                        match stream.next_dispatch().await {
                            Ok(Some(mut batch)) => {
                                backoff_idx = 0;
                                let keep_going = emit_stream_dispatch_batch(
                                    client,
                                    &mut batch,
                                    registered.assigned_voice.as_deref(),
                                    registered.voice_label.as_deref(),
                                )
                                .await?;
                                if !keep_going {
                                    return Ok(EXIT_OK);
                                }
                            }
                            Ok(None) => {
                                if connected_at.elapsed() >= Duration::from_secs(5) {
                                    backoff_idx = 0;
                                }
                                needs_reregister = true;
                                break;
                            }
                            Err(err) => {
                                if connected_at.elapsed() >= Duration::from_secs(5) {
                                    backoff_idx = 0;
                                }
                                eprintln!("voxloop: stream interrupted ({err}); reconnecting");
                                needs_reregister = true;
                                break;
                            }
                        }
                    }
                }
                Err(err) if err.is_fatal_auth_or_client_error() => {
                    return Err(err.to_string());
                }
                Err(err) => {
                    eprintln!("voxloop: stream connect failed ({err}); reconnecting");
                    needs_reregister = true;
                }
            }
        } else {
            // Long-poll fallback for older deployed VoxLoop servers without /sessions/{peer}/stream.
            match client
                .wait_for_dispatch(&registered.peer, MAX_WAIT_SLICE)
                .await
            {
                Ok(mut batch) => {
                    backoff_idx = 0;
                    if !batch.dispatches.is_empty() {
                        let keep_going = emit_stream_dispatch_batch(
                            client,
                            &mut batch,
                            registered.assigned_voice.as_deref(),
                            registered.voice_label.as_deref(),
                        )
                        .await?;
                        if !keep_going {
                            return Ok(EXIT_OK);
                        }
                    }
                    continue;
                }
                Err(err) if err.is_fatal_auth_or_client_error() => {
                    return Err(err.to_string());
                }
                Err(err) => {
                    eprintln!("voxloop: dispatch poll failed ({err}); retrying");
                    needs_reregister = true;
                }
            }
        }

        let wait_secs = STREAM_BACKOFF_SECS[backoff_idx];
        tokio::time::sleep(Duration::from_secs(wait_secs)).await;
        backoff_idx = (backoff_idx + 1).min(STREAM_BACKOFF_SECS.len() - 1);
    }
}

async fn handle_listen(
    args: ListenArgs,
    flag_server: Option<&str>,
    flag_token: Option<&str>,
) -> Result<i32, String> {
    let total_timeout = if args.stream {
        None
    } else {
        Some(parse_duration(&args.timeout).map_err(|e| e.to_string())?)
    };
    let cfg = resolve_config(flag_server, flag_token).map_err(|e| e.to_string())?;
    let client = VoiceClient::new(&cfg.server_url, cfg.token.as_deref())
        .map_err(|e| e.to_string())?;

    let ctx = detect_context(ContextOverrides {
        peer: args.peer.as_deref(),
        project: args.project.as_deref(),
        voice: None,
    });

    let register_req = RegisterSessionRequest {
        peer: ctx.agent_peer,
        harness: ctx.harness,
        host: ctx.host,
        project: ctx.project,
        title: ctx.session_title,
        nickname: normalize_name_flag(args.name),
        listening: true,
    };

    if args.stream {
        let registered = client
            .register_session(&register_req)
            .await
            .map_err(|e| e.to_string())?;
        print_listening_startup_banner(&registered);

        return tokio::select! {
            biased;
            _ = shutdown_signal() => Ok(EXIT_OK),
            res = run_listen_stream_loop(&client, &register_req, registered) => res,
        };
    }

    run_oneshot_listen(
        &client,
        &register_req,
        total_timeout.expect("non-stream timeout parsed"),
        args.json,
        true,
    )
    .await
}

async fn handle_sessions(
    args: SessionsArgs,
    flag_server: Option<&str>,
    flag_token: Option<&str>,
) -> Result<i32, String> {
    let cfg = resolve_config(flag_server, flag_token).map_err(|e| e.to_string())?;
    let client = VoiceClient::new(&cfg.server_url, cfg.token.as_deref())
        .map_err(|e| e.to_string())?;

    let sessions = client.list_sessions().await.map_err(|e| e.to_string())?;

    if args.json {
        print_json(&sessions)?;
        return Ok(EXIT_OK);
    }

    if sessions.is_empty() {
        println!("No active sessions.");
        return Ok(EXIT_OK);
    }

    for session in sessions {
        let status = if session.listening {
            "listening"
        } else {
            "idle"
        };
        let title = session
            .title
            .as_deref()
            .map(|t| single_line_preview(t, 48))
            .unwrap_or_default();
        println!(
            "{:<28}  {:<11}  {:<9}  {:<8}  {:<18}  {}",
            session.peer,
            session.source.as_str(),
            status,
            session.harness.as_str(),
            session.project,
            title
        );
    }
    Ok(EXIT_OK)
}

async fn handle_voices(
    args: VoicesArgs,
    flag_server: Option<&str>,
    flag_token: Option<&str>,
) -> Result<i32, String> {
    let cfg = resolve_config(flag_server, flag_token).map_err(|e| e.to_string())?;
    let client = VoiceClient::new(&cfg.server_url, cfg.token.as_deref())
        .map_err(|e| e.to_string())?;

    let catalog = client.list_voices().await.map_err(|e| e.to_string())?;

    if args.json {
        print_json(&catalog)?;
        return Ok(EXIT_OK);
    }

    let pref = catalog.preferred_voice_provider.trim();
    if !pref.is_empty() {
        println!("Preferred provider: {pref}");
    }

    if catalog.voices.is_empty() {
        println!("No voice presets available.");
        return Ok(EXIT_OK);
    }

    for v in &catalog.voices {
        let mut tags = Vec::new();
        if catalog.default_voice.as_deref() == Some(v.id.as_str()) {
            tags.push("main");
        }
        if catalog.intro_voice.as_deref() == Some(v.id.as_str()) {
            tags.push("intro");
        }
        let marker = if tags.is_empty() {
            String::new()
        } else {
            format!(" [{}]", tags.join(","))
        };
        println!(
            "{:<20}  {:<24}  {:<5}  {:<6}  {}{}",
            v.id, v.label, v.accent, v.gender, v.description, marker
        );
    }
    Ok(EXIT_OK)
}

fn handle_whoami(args: WhoamiArgs) -> Result<i32, String> {
    let ctx = detect_context(ContextOverrides {
        peer: args.peer.as_deref(),
        project: args.project.as_deref(),
        voice: args.voice.as_deref(),
    });

    if args.json {
        print_json(&ctx)?;
        return Ok(EXIT_OK);
    }

    println!("peer:          {}", ctx.agent_peer);
    println!("harness:       {}", ctx.harness.as_str());
    println!("host:          {}", ctx.host);
    println!("project:       {}", ctx.project);
    if let Some(sid) = &ctx.session_id {
        println!("session_id:    {sid}");
    }
    if let Some(title) = &ctx.session_title {
        println!("session_title: {title}");
    }
    println!("voice:         {}", ctx.voice_id);
    Ok(EXIT_OK)
}

fn handle_config(
    args: ConfigArgs,
    flag_server: Option<&str>,
    flag_token: Option<&str>,
) -> Result<i32, String> {
    match args.action {
        ConfigAction::Set(set_args) => {
            if flag_server.is_none() && flag_token.is_none() && !set_args.clear_token {
                return Err(
                    "pass --server <url>, --token <token>, or --clear-token".to_string()
                );
            }

            let path = default_config_path().map_err(|e| e.to_string())?;
            let mut file_cfg = load_file_config(&path).map_err(|e| e.to_string())?;

            if let Some(server) = flag_server {
                file_cfg.server_url =
                    Some(normalize_server_url(server).map_err(|e| e.to_string())?);
            }
            if set_args.clear_token {
                file_cfg.token = None;
            } else if let Some(token) = flag_token {
                let trimmed = token.trim();
                if trimmed.is_empty() {
                    return Err("token must not be empty (use --clear-token to remove)".to_string());
                }
                file_cfg.token = Some(trimmed.to_string());
            }

            save_file_config(&path, &file_cfg).map_err(|e| e.to_string())?;
            println!("Saved config to {}", path.display());
            Ok(EXIT_OK)
        }
        ConfigAction::Show(show_args) => {
            let resolved = resolve_config(flag_server, flag_token).map_err(|e| e.to_string())?;
            if show_args.json {
                let view = serde_json::json!({
                    "server_url": resolved.server_url,
                    "server_url_source": resolved.server_url_source.as_str(),
                    "token_set": resolved.token.is_some(),
                    "token_source": resolved.token_source.as_str(),
                    "config_path": resolved.config_path.map(|p| p.display().to_string()),
                });
                print_json(&view)?;
            } else {
                println!(
                    "server_url:  {} ({})",
                    resolved.server_url,
                    resolved.server_url_source.as_str()
                );
                match &resolved.token {
                    Some(tok) => println!(
                        "token:       {} ({})",
                        mask_token(tok),
                        resolved.token_source.as_str()
                    ),
                    None => println!("token:       (not set)"),
                }
                if let Some(path) = &resolved.config_path {
                    println!("config_path: {}", path.display());
                }
            }
            Ok(EXIT_OK)
        }
    }
}

async fn handle_open(
    args: OpenArgs,
    flag_server: Option<&str>,
    flag_token: Option<&str>,
) -> Result<i32, String> {
    let url = validate_http_url(&args.url).map_err(|e| e.to_string())?;
    let device = args
        .device
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let label = args
        .label
        .as_deref()
        .map(clamp_link_label)
        .filter(|s| !s.is_empty());

    let cfg = resolve_config(flag_server, flag_token).map_err(|e| e.to_string())?;
    let client = VoiceClient::new(&cfg.server_url, cfg.token.as_deref())
        .map_err(|e| e.to_string())?;

    let ctx = detect_context(ContextOverrides {
        peer: args.peer.as_deref(),
        project: None,
        voice: None,
    });

    let req = OpenUrlRequest {
        url,
        device,
        label,
        from_peer: Some(ctx.agent_peer),
    };

    let resp = client.open_url(&req).await.map_err(|e| e.to_string())?;

    if args.json {
        print_json(&resp)?;
    } else {
        let delivery = if resp.delivered_sse && resp.push_sent > 0 {
            format!("sse + {} push", resp.push_sent)
        } else if resp.delivered_sse {
            "sse".to_string()
        } else if resp.push_sent > 0 {
            format!("{} push", resp.push_sent)
        } else {
            "queued".to_string()
        };
        println!(
            "Opened {} on {} ({})",
            resp.url, resp.target_device, delivery
        );
    }

    Ok(EXIT_OK)
}

async fn handle_tv(
    args: TvArgs,
    flag_server: Option<&str>,
    flag_token: Option<&str>,
) -> Result<i32, String> {
    let target_device = args
        .device
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("tv")
        .to_string();

    match args.action {
        TvCommand::Open(open_args) => {
            handle_open(
                OpenArgs {
                    url: open_args.url,
                    device: Some(target_device),
                    label: open_args.label,
                    peer: args.peer,
                    json: args.json,
                },
                flag_server,
                flag_token,
            )
            .await
        }
        TvCommand::Devices => {
            let cfg = resolve_config(flag_server, flag_token).map_err(|e| e.to_string())?;
            let client = VoiceClient::new(&cfg.server_url, cfg.token.as_deref())
                .map_err(|e| e.to_string())?;
            let devices = client.list_devices().await.map_err(|e| e.to_string())?;
            let tvs: Vec<_> = devices
                .into_iter()
                .filter(|d| d.platform.trim().eq_ignore_ascii_case("tv"))
                .collect();

            if args.json {
                print_json(&tvs)?;
                return Ok(EXIT_OK);
            }

            if tvs.is_empty() {
                println!("No TV devices registered.");
                return Ok(EXIT_OK);
            }

            for tv in tvs {
                let status = if tv.online { "online" } else { "offline" };
                let version = tv.app_version.as_deref().unwrap_or("-");
                println!(
                    "{:<20}  {:<22}  {:<7}  {:<10}  {}",
                    tv.device_id,
                    single_line_preview(&tv.label, 22),
                    status,
                    version,
                    tv.last_seen_at.to_rfc3339()
                );
            }
            Ok(EXIT_OK)
        }
        other => {
            let mut req = BrowserActionRequest {
                action: String::new(),
                device: Some(target_device),
                amount: None,
                zoom_percent: None,
                selector: None,
                text: None,
                dx: None,
                dy: None,
                submit: None,
                picture: None,
                from_peer: None,
            };

            match other {
                TvCommand::Scroll(scroll_args) => {
                    if let Some(amount) = scroll_args.amount
                        && (!amount.is_finite()
                            || !(BROWSER_ACTION_MIN_AMOUNT..=BROWSER_ACTION_MAX_AMOUNT)
                                .contains(&amount))
                    {
                        return Err(format!(
                            "invalid --amount '{amount}': expected a finite number between {BROWSER_ACTION_MIN_AMOUNT} and {BROWSER_ACTION_MAX_AMOUNT}"
                        ));
                    }
                    req.action = scroll_args.direction.as_action().to_string();
                    req.amount = scroll_args.amount;
                }
                TvCommand::Zoom(zoom_args) => match zoom_args.action {
                    TvZoomAction::In => req.action = "zoom_in".to_string(),
                    TvZoomAction::Out => req.action = "zoom_out".to_string(),
                    TvZoomAction::Reset => req.action = "zoom_reset".to_string(),
                    TvZoomAction::Set(set_args) => {
                        if !(BROWSER_ACTION_MIN_ZOOM_PERCENT..=BROWSER_ACTION_MAX_ZOOM_PERCENT)
                            .contains(&set_args.percent)
                        {
                            return Err(format!(
                                "invalid zoom percent '{}': expected {BROWSER_ACTION_MIN_ZOOM_PERCENT}..={BROWSER_ACTION_MAX_ZOOM_PERCENT}",
                                set_args.percent
                            ));
                        }
                        req.action = "zoom_set".to_string();
                        req.zoom_percent = Some(set_args.percent);
                    }
                },
                TvCommand::Back => req.action = "back".to_string(),
                TvCommand::Forward => req.action = "forward".to_string(),
                TvCommand::Reload => req.action = "reload".to_string(),
                TvCommand::Home => req.action = "home".to_string(),
                TvCommand::Click(click_args) => {
                    let pos_text = click_args.positional_text.join(" ");
                    let pos_trimmed = pos_text.trim();
                    let flag_text = click_args
                        .text
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty());
                    if !pos_trimmed.is_empty() && flag_text.is_some() {
                        return Err(
                            "pass either positional text or --text for `voxloop tv click`, not both"
                                .to_string(),
                        );
                    }
                    let text = flag_text
                        .map(str::to_string)
                        .or_else(|| (!pos_trimmed.is_empty()).then(|| pos_trimmed.to_string()));
                    let selector = click_args
                        .selector
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_string);
                    if text.is_none() && selector.is_none() {
                        return Err(
                            "pass visible text (positional or --text) and/or --selector for `voxloop tv click`"
                                .to_string(),
                        );
                    }
                    req.action = "click".to_string();
                    req.text = text;
                    req.selector = selector;
                }
                TvCommand::Type(type_args) => {
                    let joined = type_args.text.join(" ");
                    let trimmed = joined.trim();
                    if trimmed.is_empty() {
                        return Err("text must not be empty for `voxloop tv type`".to_string());
                    }
                    req.action = "input_text".to_string();
                    req.text = Some(trimmed.to_string());
                    if type_args.submit {
                        req.submit = Some(true);
                    }
                }
                TvCommand::Display(display_args) => {
                    req.action = "display_mode".to_string();
                    let has_picture_flags = display_args.contrast.is_some()
                        || display_args.brightness.is_some()
                        || display_args.saturation.is_some()
                        || display_args.warmth.is_some()
                        || display_args.black_level.is_some()
                        || display_args.white_level.is_some();

                    if has_picture_flags {
                        let base_preset = display_args.mode.and_then(|mode| {
                            let wire = mode.as_wire_value();
                            TvPictureSettings::for_preset(wire).map(|preset| (wire, preset))
                        });
                        let mut settings = base_preset
                            .as_ref()
                            .map(|(_, preset)| preset.clone())
                            .unwrap_or_default();
                        if let Some(v) = display_args.contrast {
                            settings.contrast = v;
                        }
                        if let Some(v) = display_args.brightness {
                            settings.brightness = v;
                        }
                        if let Some(v) = display_args.saturation {
                            settings.saturation = v;
                        }
                        if let Some(v) = display_args.warmth {
                            settings.warmth = v;
                        }
                        if let Some(v) = display_args.black_level {
                            settings.black_level = v;
                        }
                        if let Some(v) = display_args.white_level {
                            settings.white_level = v;
                        }
                        settings.validate().map_err(|e| e.to_string())?;
                        let mode_label = match base_preset {
                            Some((wire, preset)) if settings == preset => wire,
                            _ => "custom",
                        };
                        req.text = Some(mode_label.to_string());
                        req.picture = Some(settings);
                    } else {
                        let mode = display_args.mode.unwrap_or_default();
                        req.text = Some(mode.as_wire_value().to_string());
                    }
                }
                TvCommand::Open(_) | TvCommand::Devices => unreachable!(),
            }

            let cfg = resolve_config(flag_server, flag_token).map_err(|e| e.to_string())?;
            let client = VoiceClient::new(&cfg.server_url, cfg.token.as_deref())
                .map_err(|e| e.to_string())?;

            let ctx = detect_context(ContextOverrides {
                peer: args.peer.as_deref(),
                project: None,
                voice: None,
            });
            req.from_peer = Some(ctx.agent_peer);

            let resp = client
                .browser_action(&req)
                .await
                .map_err(|e| e.to_string())?;

            if args.json {
                print_json(&resp)?;
            } else {
                let delivery = if resp.delivered_sse { "sse" } else { "offline" };
                println!(
                    "Sent {} to {} ({})",
                    resp.action, resp.target_device, delivery
                );
            }

            Ok(EXIT_OK)
        }
    }
}

fn format_window_state(w: &DesktopWindowInfo) -> String {
    let mut flags = Vec::new();
    if w.active {
        flags.push("active");
    }
    if w.minimized {
        flags.push("min");
    }
    if w.maximized {
        flags.push("max");
    }
    if flags.is_empty() {
        "-".to_string()
    } else {
        flags.join(",")
    }
}

fn format_monitor_geometry(m: &DesktopMonitorInfo) -> String {
    format!("{}x{}{:+}{:+}", m.width, m.height, m.x, m.y)
}

fn format_monitor_scale(scale: f64) -> String {
    if !scale.is_finite() || scale <= 0.0 {
        return "1.0x".to_string();
    }
    let pct = (scale * 100.0).round();
    if (pct % 10.0).abs() < f64::EPSILON {
        format!("{:.1}x", pct / 100.0)
    } else {
        format!("{:.2}x", pct / 100.0)
    }
}

fn window_command_to_request_parts(
    action: WindowCommand,
) -> (&'static str, Option<String>, Option<u64>) {
    match action {
        WindowCommand::List => ("list", None, None),
        WindowCommand::Monitors => ("list_monitors", None, None),
        WindowCommand::MinimizeAll => ("minimize_all", None, None),
        WindowCommand::RestoreAll => ("restore_all", None, None),
        WindowCommand::Focus(q) => ("focus", Some(q.query.join(" ")), None),
        WindowCommand::Minimize(q) => ("minimize", Some(q.query.join(" ")), None),
        WindowCommand::Maximize(q) => ("maximize", Some(q.query.join(" ")), None),
        WindowCommand::Close(q) => ("close", Some(q.query.join(" ")), None),
        WindowCommand::Launch(a) => ("launch", Some(a.app.join(" ")), None),
        WindowCommand::Screenshot(s) => {
            let query = if s.active {
                Some("active".to_string())
            } else if s.full {
                Some("full".to_string())
            } else if let Some(sel) = s.monitor {
                let trimmed = sel.trim();
                if trimmed.is_empty() {
                    Some("monitor".to_string())
                } else {
                    Some(format!("monitor:{trimmed}"))
                }
            } else {
                let joined = s.query.join(" ");
                let trimmed = joined.trim();
                (!trimmed.is_empty()).then(|| trimmed.to_string())
            };
            ("screenshot", query, Some(12_000))
        }
    }
}

#[derive(serde::Serialize)]
struct WindowActionCliOutput<'a> {
    #[serde(flatten)]
    response: &'a voxloop_core::WindowActionResponse,
    #[serde(skip_serializing_if = "Option::is_none")]
    local_path: Option<String>,
}

async fn handle_window(
    args: WindowArgs,
    flag_server: Option<&str>,
    flag_token: Option<&str>,
) -> Result<i32, String> {
    let target_device = args
        .device
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("linux")
        .to_string();

    let (action, query, wait_ms) = window_command_to_request_parts(args.action);

    let mut req = WindowActionRequest {
        action: action.to_string(),
        device: Some(target_device),
        query,
        from_peer: None,
        wait_ms,
    };

    let validated = validate_window_action_request(&req).map_err(|e| e.to_string())?;
    req.action = validated.action.to_string();
    req.query = validated.query;

    let cfg = resolve_config(flag_server, flag_token).map_err(|e| e.to_string())?;
    let client = VoiceClient::new(&cfg.server_url, cfg.token.as_deref())
        .map_err(|e| e.to_string())?;

    let ctx = detect_context(ContextOverrides {
        peer: args.peer.as_deref(),
        project: None,
        voice: None,
    });
    req.from_peer = Some(ctx.agent_peer);

    let resp = client
        .window_action(&req)
        .await
        .map_err(|e| e.to_string())?;

    let local_path = if resp.ok {
        if let Some(att_id) = resp.attachment_id.as_deref() {
            let abs = download_attachment_to_path(&client, att_id, None)
                .await
                .map_err(|e| format!("failed to download screenshot attachment {att_id}: {e}"))?;
            Some(abs.to_string_lossy().to_string())
        } else {
            None
        }
    } else {
        None
    };

    if args.json {
        print_json(&WindowActionCliOutput {
            response: &resp,
            local_path,
        })?;
    } else if resp.ok && local_path.is_some() {
        println!("{}", local_path.unwrap());
    } else if resp.ok && resp.action == "list_monitors" {
        let monitors = resp.monitors.as_deref().unwrap_or(&[]);
        if monitors.is_empty() {
            println!("No connected monitors on {}.", resp.target_device);
        } else {
            println!(
                "{:<5}  {:<14}  {:<22}  {:<11}  {:<6}  {}",
                "STATE", "NAME", "GEOMETRY", "ORIENTATION", "SCALE", "MODEL"
            );
            for m in monitors {
                let state = if m.active { "*" } else { "-" };
                let orientation = if m.portrait { "portrait" } else { "landscape" };
                let model = if m.model.trim().is_empty() {
                    "-"
                } else {
                    m.model.trim()
                };
                println!(
                    "{:<5}  {:<14}  {:<22}  {:<11}  {:<6}  {}",
                    state,
                    single_line_preview(&m.name, 14),
                    format_monitor_geometry(m),
                    orientation,
                    format_monitor_scale(m.scale),
                    single_line_preview(model, 40)
                );
            }
        }
    } else if resp.ok && resp.action == "list" {
        let windows = resp.windows.as_deref().unwrap_or(&[]);
        if windows.is_empty() {
            println!("No open windows on {}.", resp.target_device);
        } else {
            println!("{:<14}  {:<22}  {:<44}  {}", "STATE", "APP", "TITLE", "ID");
            for w in windows {
                println!(
                    "{:<14}  {:<22}  {:<44}  {}",
                    format_window_state(w),
                    single_line_preview(&w.app, 22),
                    single_line_preview(&w.title, 44),
                    w.id
                );
            }
        }
    } else if resp.ok {
        let msg = resp.message.trim();
        if msg.is_empty() {
            println!("Executed {} on {}", resp.action, resp.target_device);
        } else {
            println!("{msg} ({})", resp.target_device);
        }
    } else {
        let msg = resp.message.trim();
        if msg.is_empty() {
            eprintln!(
                "error: window action {} failed on {}",
                resp.action, resp.target_device
            );
        } else {
            eprintln!("error: {msg} ({})", resp.target_device);
        }
    }

    if resp.ok {
        Ok(EXIT_OK)
    } else if resp.timed_out {
        Ok(EXIT_TIMEOUT)
    } else {
        Ok(EXIT_ERROR)
    }
}

async fn download_attachment_to_path(
    client: &VoiceClient,
    raw_id: &str,
    out: Option<PathBuf>,
) -> Result<PathBuf, String> {
    let id = raw_id.trim();
    if !is_valid_attachment_id(id) {
        return Err(format!("invalid attachment id '{id}'"));
    }

    if out.is_none() {
        let cache_dir = default_attachments_dir().map_err(|e| e.to_string())?;
        if let Some(cached) = find_cached_attachment(&cache_dir, id) {
            return Ok(to_absolute_path(&cached));
        }
    }

    let downloaded = client
        .download_attachment(id)
        .await
        .map_err(|e| e.to_string())?;

    let target = match out {
        Some(path) => path,
        None => {
            let cache_dir = default_attachments_dir().map_err(|e| e.to_string())?;
            let ext = resolve_downloaded_ext(
                downloaded.filename.as_deref(),
                downloaded.content_type.as_deref(),
                &downloaded.bytes,
            );
            cache_dir.join(format!("{id}.{ext}"))
        }
    };

    write_file_atomic(&target, &downloaded.bytes)
        .map_err(|e| format!("failed writing attachment to {}: {e}", target.display()))?;

    Ok(to_absolute_path(&target))
}

async fn handle_attachment(
    args: AttachmentArgs,
    flag_server: Option<&str>,
    flag_token: Option<&str>,
) -> Result<i32, String> {
    let id = args.id.trim();
    if !is_valid_attachment_id(id) {
        return Err(format!("invalid attachment id '{id}'"));
    }

    if args.out.is_none() {
        let cache_dir = default_attachments_dir().map_err(|e| e.to_string())?;
        if let Some(cached) = find_cached_attachment(&cache_dir, id) {
            let abs = to_absolute_path(&cached);
            println!("{}", abs.display());
            return Ok(EXIT_OK);
        }
    }

    let cfg = resolve_config(flag_server, flag_token).map_err(|e| e.to_string())?;
    let client = VoiceClient::new(&cfg.server_url, cfg.token.as_deref())
        .map_err(|e| e.to_string())?;

    let abs = download_attachment_to_path(&client, id, args.out).await?;
    println!("{}", abs.display());
    Ok(EXIT_OK)
}

fn find_cached_attachment(cache_dir: &Path, id: &str) -> Option<PathBuf> {
    let prefix = format!("{id}.");
    let entries = fs::read_dir(cache_dir).ok()?;
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let Some(name) = entry.file_name().to_str().map(str::to_string) else {
            continue;
        };
        if let Some(ext) = name.strip_prefix(&prefix)
            && is_valid_attachment_ext(ext)
        {
            return Some(path);
        }
    }
    None
}

async fn materialize_attachments(client: &VoiceClient, attachments: &mut [AttachmentRef]) {
    let cache_dir = match default_attachments_dir() {
        Ok(dir) => dir,
        Err(err) => {
            eprintln!("warning: cannot resolve local attachment cache directory: {err}");
            return;
        }
    };

    for att in attachments.iter_mut() {
        if !is_valid_attachment_id(&att.id) {
            continue;
        }
        let ext = attachment_local_ext(att.filename.as_deref(), &att.mime);
        let target = cache_dir.join(format!("{}.{ext}", att.id));
        if !target.is_file() {
            match client.download_attachment(&att.id).await {
                Ok(downloaded) => {
                    if let Err(err) = write_file_atomic(&target, &downloaded.bytes) {
                        eprintln!(
                            "warning: failed saving attachment {} to {}: {err}",
                            att.id,
                            target.display()
                        );
                        continue;
                    }
                }
                Err(err) => {
                    eprintln!("warning: failed to download attachment {}: {err}", att.id);
                    continue;
                }
            }
        }
        att.local_path = Some(to_absolute_path(&target).to_string_lossy().to_string());
    }
}

fn resolve_downloaded_ext(
    filename: Option<&str>,
    content_type: Option<&str>,
    bytes: &[u8],
) -> String {
    if let Some(ct) = content_type {
        let ext = attachment_local_ext(filename, ct);
        if ext != "bin" {
            return ext;
        }
    }
    if let Some(ext) = filename.and_then(sanitized_extension_from_filename) {
        return ext;
    }
    if let Some(ct) = content_type {
        let ext = attachment_ext_for_mime(ct);
        if ext != "bin" {
            return ext.to_string();
        }
    }
    if bytes.len() >= 8 && &bytes[..8] == b"\x89PNG\r\n\x1a\n" {
        "png".to_string()
    } else if bytes.len() >= 3 && bytes[0] == 0xFF && bytes[1] == 0xD8 && bytes[2] == 0xFF {
        "jpg".to_string()
    } else if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        "webp".to_string()
    } else if bytes.len() >= 6 && (&bytes[..6] == b"GIF87a" || &bytes[..6] == b"GIF89a") {
        "gif".to_string()
    } else if bytes.starts_with(b"%PDF-") {
        "pdf".to_string()
    } else if bytes.len() >= 8 && &bytes[4..8] == b"ftyp" {
        "mp4".to_string()
    } else if bytes.len() >= 4 && &bytes[0..4] == b"\x1A\x45\xDF\xA3" {
        "webm".to_string()
    } else if bytes.len() >= 4 && &bytes[0..4] == b"PK\x03\x04" {
        "zip".to_string()
    } else if bytes.len() >= 2 && bytes[0] == 0x1F && bytes[1] == 0x8B {
        "gz".to_string()
    } else if bytes.starts_with(b"OggS") {
        "ogg".to_string()
    } else if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WAVE" {
        "wav".to_string()
    } else if bytes.starts_with(b"ID3")
        || (bytes.len() >= 2 && bytes[0] == 0xFF && matches!(bytes[1], 0xFB | 0xF3 | 0xF2))
    {
        "mp3".to_string()
    } else if !bytes.is_empty() && !bytes.contains(&0) && std::str::from_utf8(bytes).is_ok() {
        "txt".to_string()
    } else {
        "bin".to_string()
    }
}

fn write_file_atomic(target: &Path, bytes: &[u8]) -> io::Result<()> {
    if let Some(parent) = target.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)?;
    }
    let tmp_name = format!(
        ".{}.part.{}",
        target
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("attachment"),
        std::process::id()
    );
    let tmp_path = target.with_file_name(tmp_name);
    fs::write(&tmp_path, bytes)?;
    fs::rename(&tmp_path, target)?;
    Ok(())
}

fn to_absolute_path(path: &Path) -> PathBuf {
    if let Ok(canon) = fs::canonicalize(path) {
        return canon;
    }
    if path.is_absolute() {
        return path.to_path_buf();
    }
    std::env::current_dir()
        .map(|cwd| cwd.join(path))
        .unwrap_or_else(|_| path.to_path_buf())
}

fn read_message_text(positional: &[String], force_stdin: bool) -> Result<String, String> {
    let use_stdin = force_stdin || (positional.len() == 1 && positional[0] == "-");
    let raw = if use_stdin {
        let mut buf = String::new();
        io::stdin()
            .read_to_string(&mut buf)
            .map_err(|e| format!("failed to read message from stdin: {e}"))?;
        buf
    } else {
        positional.join(" ")
    };

    let trimmed = raw.trim().to_string();
    if trimmed.is_empty() {
        return Err("message text is empty (pass text as an argument or via --stdin)".to_string());
    }
    Ok(trimmed)
}

pub fn parse_choices(raw: Option<&str>) -> Vec<String> {
    raw.map(|s| {
        s.split(',')
            .map(str::trim)
            .filter(|c| !c.is_empty())
            .map(str::to_string)
            .collect()
    })
    .unwrap_or_default()
}

pub fn parse_link_spec(raw: &str) -> Result<MessageLink, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(
            "invalid --link value: expected --link \"Label=https://...\" or --link \"https://...\""
                .to_string(),
        );
    }

    let before_scheme = trimmed
        .find("://")
        .map(|idx| &trimmed[..idx])
        .unwrap_or(trimmed);

    if let Some(eq_idx) = before_scheme.rfind('=') {
        let lhs = trimmed[..eq_idx].trim();
        let rhs = trimmed[eq_idx + 1..].trim();
        if is_http_scheme(rhs) {
            let url = validate_http_url(rhs).map_err(|e| {
                format!(
                    "invalid --link '{raw}': {e} (use --link \"Label=https://...\" or --link \"https://...\")"
                )
            })?;
            let label = if lhs.is_empty() {
                derive_link_label(&url)
            } else {
                clamp_link_label(lhs)
            };
            return Ok(MessageLink { label, url });
        }
    }

    if is_http_scheme(trimmed) {
        let url = validate_http_url(trimmed).map_err(|e| {
            format!(
                "invalid --link '{raw}': {e} (use --link \"Label=https://...\" or --link \"https://...\")"
            )
        })?;
        let label = derive_link_label(&url);
        return Ok(MessageLink { label, url });
    }

    Err(format!(
        "invalid --link '{raw}': expected an http:// or https:// URL as --link \"Label=https://...\" or --link \"https://...\""
    ))
}

pub fn parse_links(specs: &[String]) -> Result<Vec<MessageLink>, String> {
    if specs.len() > MAX_MESSAGE_LINKS {
        return Err(format!(
            "too many --link flags ({}); at most {MAX_MESSAGE_LINKS} links are allowed per message",
            specs.len()
        ));
    }
    specs.iter().map(|s| parse_link_spec(s)).collect()
}

struct PreparedAttachment {
    filename: String,
    bytes: Vec<u8>,
    mime_hint: Option<&'static str>,
}

fn guess_mime_for_path(path: &Path) -> Option<&'static str> {
    let ext = path
        .extension()
        .and_then(|s| s.to_str())
        .map(|s| s.trim().to_ascii_lowercase())?;
    match ext.as_str() {
        "png" => Some("image/png"),
        "jpg" | "jpeg" => Some("image/jpeg"),
        "webp" => Some("image/webp"),
        "gif" => Some("image/gif"),
        "svg" => Some("image/svg+xml"),
        "pdf" => Some("application/pdf"),
        "json" => Some("application/json"),
        "md" | "markdown" => Some("text/markdown"),
        "html" | "htm" => Some("text/html"),
        "css" => Some("text/css"),
        "csv" => Some("text/csv"),
        "txt" | "log" | "diff" | "patch" => Some("text/plain"),
        "mp4" => Some("video/mp4"),
        "webm" => Some("video/webm"),
        "mp3" => Some("audio/mpeg"),
        "wav" => Some("audio/wav"),
        "ogg" | "opus" => Some("audio/ogg"),
        "zip" => Some("application/zip"),
        "gz" | "tgz" => Some("application/gzip"),
        _ => None,
    }
}

fn prepare_attachments(paths: &[PathBuf]) -> Result<Vec<PreparedAttachment>, String> {
    if paths.len() > MAX_MESSAGE_ATTACHMENTS {
        return Err(format!(
            "too many --attach flags ({}); at most {MAX_MESSAGE_ATTACHMENTS} attachments are allowed per message",
            paths.len()
        ));
    }
    let mut prepared = Vec::with_capacity(paths.len());
    for path in paths {
        let meta = fs::metadata(path).map_err(|e| {
            if e.kind() == io::ErrorKind::NotFound {
                format!("attachment file not found: {}", path.display())
            } else {
                format!("cannot read attachment '{}': {e}", path.display())
            }
        })?;
        if !meta.is_file() {
            return Err(format!(
                "attachment path is not a regular file: {}",
                path.display()
            ));
        }
        let bytes = fs::read(path)
            .map_err(|e| format!("failed reading attachment '{}': {e}", path.display()))?;
        if bytes.is_empty() {
            return Err(format!("attachment file is empty: {}", path.display()));
        }
        let filename = path
            .file_name()
            .and_then(|s| s.to_str())
            .filter(|s| !s.is_empty())
            .unwrap_or("attachment")
            .to_string();
        prepared.push(PreparedAttachment {
            filename,
            bytes,
            mime_hint: guess_mime_for_path(path),
        });
    }
    Ok(prepared)
}

async fn upload_attachments(
    client: &VoiceClient,
    prepared: Vec<PreparedAttachment>,
) -> Result<Vec<String>, String> {
    let mut ids = Vec::with_capacity(prepared.len());
    for item in prepared {
        let uploaded = client
            .upload_attachment(&item.filename, item.bytes, item.mime_hint)
            .await
            .map_err(|e| format!("failed uploading attachment '{}': {e}", item.filename))?;
        ids.push(uploaded.id);
    }
    Ok(ids)
}

pub fn validate_speed(speed: Option<f32>) -> Result<Option<f32>, String> {
    match speed {
        Some(s) if !s.is_finite() || !(0.75..=1.50).contains(&s) => Err(format!(
            "invalid --speed '{s}': expected a multiplier between 0.75 and 1.50 (e.g. 1.15)"
        )),
        other => Ok(other),
    }
}

fn format_voice_persona_hint(
    assigned_voice: Option<&str>,
    voice_label: Option<&str>,
    voice_style_hint: Option<&str>,
) -> Option<String> {
    let hint = voice_style_hint.map(str::trim).filter(|s| !s.is_empty())?;
    let name = voice_label
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or_else(|| assigned_voice.map(str::trim).filter(|s| !s.is_empty()))
        .unwrap_or("assigned voice");
    Some(format!("voxloop hint: voice persona ({name}) — {hint}"))
}

fn normalize_name_flag(raw: Option<String>) -> Option<String> {
    raw.and_then(|s| {
        let trimmed = s.trim();
        if trimmed.is_empty() {
            None
        } else {
            Some(trimmed.to_string())
        }
    })
}

fn single_line_preview(s: &str, max_chars: usize) -> String {
    let compact: String = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if compact.chars().count() <= max_chars {
        return compact;
    }
    let prefix: String = compact.chars().take(max_chars.saturating_sub(1)).collect();
    format!("{}…", prefix.trim_end())
}

fn print_json<T: serde::Serialize>(value: &T) -> Result<(), String> {
    let json = serde_json::to_string_pretty(value)
        .map_err(|e| format!("failed to serialize output JSON: {e}"))?;
    println!("{json}");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_comma_separated_choices() {
        assert_eq!(
            parse_choices(Some(" Deploy , Wait, ,Cancel ")),
            vec!["Deploy", "Wait", "Cancel"]
        );
        assert!(parse_choices(None).is_empty());
        assert!(parse_choices(Some(" , ")).is_empty());
    }

    #[test]
    fn parses_link_specs_and_rejects_invalid_schemes() {
        // Explicit Label=URL
        let labeled = parse_link_spec("Review plan=https://artifacts.example.com/plan?id=42")
            .expect("labeled link");
        assert_eq!(labeled.label, "Review plan");
        assert_eq!(labeled.url, "https://artifacts.example.com/plan?id=42");

        // Bare URL with query parameters preserves query intact and derives host label
        let bare = parse_link_spec("https://example.com/docs/run?foo=bar&baz=1")
            .expect("bare link with query params");
        assert_eq!(bare.label, "Open example.com");
        assert_eq!(bare.url, "https://example.com/docs/run?foo=bar&baz=1");

        // Reject unsafe or non-HTTP schemes
        assert!(parse_link_spec("javascript:alert(1)").is_err());
        assert!(parse_link_spec("Click me=javascript:alert(1)").is_err());
        assert!(parse_link_spec("file:///etc/passwd").is_err());
        assert!(parse_link_spec("data:text/html,<h1>hi</h1>").is_err());
        assert!(parse_link_spec("https://example.com/has space").is_err());
    }

    #[test]
    fn clap_parses_ask_and_config_set_flags() {
        let cli = Cli::try_parse_from([
            "voxloop",
            "ask",
            "Deploy to prod?",
            "--wait",
            "--timeout",
            "30m",
            "--choices",
            "Deploy,Hold",
            "--attach",
            "a.png",
            "--attach",
            "b.pdf",
            "--lang",
            "en",
            "--voice",
            "af_heart",
            "--peer",
            "agy-app-1234",
            "--project",
            "app",
            "--json",
            "--server",
            "https://voice.example.ts.net",
            "--token",
            "tok-123",
        ])
        .expect("parsed ask");

        assert_eq!(cli.server.as_deref(), Some("https://voice.example.ts.net"));
        assert_eq!(cli.token.as_deref(), Some("tok-123"));
        match cli.command {
            Command::Ask(a) => {
                assert_eq!(a.message, vec!["Deploy to prod?"]);
                assert!(a.wait);
                assert_eq!(a.timeout, "30m");
                assert_eq!(a.choices.as_deref(), Some("Deploy,Hold"));
                assert_eq!(a.attach, vec![PathBuf::from("a.png"), PathBuf::from("b.pdf")]);
                assert!(a.json);
            }
            other => panic!("unexpected command: {other:?}"),
        }

        let notify_cli = Cli::try_parse_from([
            "voxloop",
            "notify",
            "--attach",
            "chart.png",
            "Done.",
        ])
        .expect("parsed notify with attach");
        match notify_cli.command {
            Command::Notify(n) => {
                assert_eq!(n.message, vec!["Done."]);
                assert_eq!(n.attach, vec![PathBuf::from("chart.png")]);
            }
            other => panic!("unexpected command: {other:?}"),
        }

        let cfg_cli = Cli::try_parse_from([
            "voxloop",
            "config",
            "set",
            "--server",
            "https://voice.example.ts.net",
            "--token",
            "tok-abc",
        ])
        .expect("parsed config set");
        assert_eq!(
            cfg_cli.server.as_deref(),
            Some("https://voice.example.ts.net")
        );
        assert_eq!(cfg_cli.token.as_deref(), Some("tok-abc"));

        let listen_cli = Cli::try_parse_from([
            "voxloop",
            "listen",
            "--peer",
            "agy-app-1234",
            "--timeout",
            "12h",
            "--json",
        ])
        .expect("parsed listen");
        match listen_cli.command {
            Command::Listen(l) => {
                assert_eq!(l.peer.as_deref(), Some("agy-app-1234"));
                assert_eq!(l.timeout, "12h");
                assert!(!l.stream);
                assert!(l.json);
            }
            other => panic!("unexpected command: {other:?}"),
        }

        let listen_stream_cli = Cli::try_parse_from([
            "voxloop",
            "listen",
            "--stream",
            "--peer",
            "agy-app-1234",
            "--project",
            "app",
        ])
        .expect("parsed listen --stream");
        match listen_stream_cli.command {
            Command::Listen(l) => {
                assert_eq!(l.peer.as_deref(), Some("agy-app-1234"));
                assert_eq!(l.project.as_deref(), Some("app"));
                assert!(l.stream);
            }
            other => panic!("unexpected command: {other:?}"),
        }

        let notify_listen_cli = Cli::try_parse_from([
            "voxloop",
            "notify",
            "--listen",
            "--listen-timeout",
            "30m",
            "Done!",
        ])
        .expect("parsed notify --listen");
        match notify_listen_cli.command {
            Command::Notify(n) => {
                assert_eq!(n.message, vec!["Done!"]);
                assert!(n.listen);
                assert_eq!(n.listen_timeout, "30m");
            }
            other => panic!("unexpected command: {other:?}"),
        }

        let sessions_cli =
            Cli::try_parse_from(["voxloop", "sessions", "--json"]).expect("parsed sessions");
        match sessions_cli.command {
            Command::Sessions(s) => assert!(s.json),
            other => panic!("unexpected command: {other:?}"),
        }

        let att_cli = Cli::try_parse_from([
            "voxloop",
            "attachment",
            "att-01TEST123",
            "--out",
            "/tmp/shot.png",
        ])
        .expect("parsed attachment");
        match att_cli.command {
            Command::Attachment(a) => {
                assert_eq!(a.id, "att-01TEST123");
                assert_eq!(a.out.as_deref(), Some(Path::new("/tmp/shot.png")));
            }
            other => panic!("unexpected command: {other:?}"),
        }
    }

    #[test]
    fn clap_parses_tv_subcommands_and_global_flags() {
        let open_cli = Cli::try_parse_from([
            "voxloop",
            "tv",
            "open",
            "https://example.com/report",
            "--label",
            "Report",
            "--device",
            "Living Room",
            "--peer",
            "agy-demo-1",
            "--json",
        ])
        .expect("parsed tv open");
        match open_cli.command {
            Command::Tv(tv) => {
                assert_eq!(tv.device.as_deref(), Some("Living Room"));
                assert_eq!(tv.peer.as_deref(), Some("agy-demo-1"));
                assert!(tv.json);
                match tv.action {
                    TvCommand::Open(o) => {
                        assert_eq!(o.url, "https://example.com/report");
                        assert_eq!(o.label.as_deref(), Some("Report"));
                    }
                    other => panic!("unexpected tv action: {other:?}"),
                }
            }
            other => panic!("unexpected command: {other:?}"),
        }

        let scroll_cli = Cli::try_parse_from([
            "voxloop",
            "tv",
            "scroll",
            "down",
            "--amount",
            "0.75",
            "--device",
            "tv-a1b2",
            "--json",
        ])
        .expect("parsed tv scroll");
        match scroll_cli.command {
            Command::Tv(tv) => {
                assert_eq!(tv.device.as_deref(), Some("tv-a1b2"));
                assert!(tv.json);
                match tv.action {
                    TvCommand::Scroll(s) => {
                        assert_eq!(s.direction, TvScrollDirection::Down);
                        assert_eq!(s.amount, Some(0.75));
                    }
                    other => panic!("unexpected tv action: {other:?}"),
                }
            }
            other => panic!("unexpected command: {other:?}"),
        }

        for (dir_str, expected) in [
            ("down", TvScrollDirection::Down),
            ("up", TvScrollDirection::Up),
            ("top", TvScrollDirection::Top),
            ("bottom", TvScrollDirection::Bottom),
        ] {
            let parsed = Cli::try_parse_from(["voxloop", "tv", "scroll", dir_str])
                .expect("parsed scroll direction");
            match parsed.command {
                Command::Tv(TvArgs {
                    action: TvCommand::Scroll(s),
                    ..
                }) => assert_eq!(s.direction, expected),
                other => panic!("unexpected command: {other:?}"),
            }
        }

        let zoom_set_cli = Cli::try_parse_from([
            "voxloop",
            "tv",
            "zoom",
            "set",
            "125",
            "--device",
            "Bedroom",
            "--server",
            "https://voice.example.ts.net",
            "--token",
            "tok-tv",
        ])
        .expect("parsed tv zoom set");
        assert_eq!(
            zoom_set_cli.server.as_deref(),
            Some("https://voice.example.ts.net")
        );
        assert_eq!(zoom_set_cli.token.as_deref(), Some("tok-tv"));
        match zoom_set_cli.command {
            Command::Tv(tv) => {
                assert_eq!(tv.device.as_deref(), Some("Bedroom"));
                match tv.action {
                    TvCommand::Zoom(TvZoomArgs {
                        action: TvZoomAction::Set(s),
                    }) => assert_eq!(s.percent, 125),
                    other => panic!("unexpected tv action: {other:?}"),
                }
            }
            other => panic!("unexpected command: {other:?}"),
        }

        for sub in ["in", "out", "reset"] {
            let parsed =
                Cli::try_parse_from(["voxloop", "tv", "zoom", sub]).expect("parsed tv zoom");
            assert!(matches!(
                parsed.command,
                Command::Tv(TvArgs {
                    action: TvCommand::Zoom(_),
                    ..
                })
            ));
        }

        for sub in ["back", "forward", "reload", "home", "devices"] {
            let parsed = Cli::try_parse_from(["voxloop", "tv", sub, "--json"])
                .unwrap_or_else(|e| panic!("failed parsing tv {sub}: {e}"));
            match parsed.command {
                Command::Tv(tv) => assert!(tv.json),
                other => panic!("unexpected command: {other:?}"),
            }
        }

        let click_pos =
            Cli::try_parse_from(["voxloop", "tv", "click", "Next", "--device", "tv"])
                .expect("parsed positional click");
        match click_pos.command {
            Command::Tv(TvArgs {
                action: TvCommand::Click(c),
                ..
            }) => {
                assert_eq!(c.positional_text, vec!["Next"]);
                assert_eq!(c.text, None);
                assert_eq!(c.selector, None);
            }
            other => panic!("unexpected command: {other:?}"),
        }

        let click_sel = Cli::try_parse_from([
            "voxloop",
            "tv",
            "click",
            "--selector",
            "button.submit",
            "--text",
            "Continue",
        ])
        .expect("parsed flag click");
        match click_sel.command {
            Command::Tv(TvArgs {
                action: TvCommand::Click(c),
                ..
            }) => {
                assert!(c.positional_text.is_empty());
                assert_eq!(c.selector.as_deref(), Some("button.submit"));
                assert_eq!(c.text.as_deref(), Some("Continue"));
            }
            other => panic!("unexpected command: {other:?}"),
        }

        let type_cli = Cli::try_parse_from([
            "voxloop",
            "tv",
            "type",
            "hello",
            "world",
            "--submit",
            "--device",
            "Office",
        ])
        .expect("parsed tv type");
        match type_cli.command {
            Command::Tv(tv) => {
                assert_eq!(tv.device.as_deref(), Some("Office"));
                match tv.action {
                    TvCommand::Type(t) => {
                        assert_eq!(t.text, vec!["hello", "world"]);
                        assert!(t.submit);
                    }
                    other => panic!("unexpected tv action: {other:?}"),
                }
            }
            other => panic!("unexpected command: {other:?}"),
        }

        // display defaults to cycle when omitted
        let display_default = Cli::try_parse_from([
            "voxloop",
            "tv",
            "display",
            "--device",
            "Living Room",
            "--json",
        ])
        .expect("parsed tv display default");
        match display_default.command {
            Command::Tv(tv) => {
                assert_eq!(tv.device.as_deref(), Some("Living Room"));
                assert!(tv.json);
                match tv.action {
                    TvCommand::Display(d) => {
                        assert_eq!(d.mode, None);
                    }
                    other => panic!("unexpected tv action: {other:?}"),
                }
            }
            other => panic!("unexpected command: {other:?}"),
        }

        for (raw, expected_mode, expected_wire) in [
            ("standard", TvDisplayMode::Standard, "standard"),
            ("tv-range", TvDisplayMode::TvRange, "tv_range"),
            ("soft", TvDisplayMode::Soft, "soft"),
            ("vivid", TvDisplayMode::Vivid, "vivid"),
            ("cycle", TvDisplayMode::Cycle, "cycle"),
        ] {
            let parsed = Cli::try_parse_from(["voxloop", "tv", "display", raw])
                .unwrap_or_else(|e| panic!("failed parsing tv display {raw}: {e}"));
            match parsed.command {
                Command::Tv(TvArgs {
                    action: TvCommand::Display(d),
                    ..
                }) => {
                    assert_eq!(d.mode, Some(expected_mode));
                    assert_eq!(d.mode.expect("mode").as_wire_value(), expected_wire);
                }
                other => panic!("unexpected command: {other:?}"),
            }
        }

        assert!(Cli::try_parse_from(["voxloop", "tv", "display", "hdr"]).is_err());
    }

    #[test]
    fn clap_parses_window_subcommands_and_global_flags() {
        for sub in ["list", "monitors", "minimize-all", "restore-all"] {
            let parsed = Cli::try_parse_from([
                "voxloop",
                "window",
                sub,
                "--device",
                "Workstation",
                "--peer",
                "agy-win-1",
                "--json",
                "--server",
                "https://voice.example.ts.net",
                "--token",
                "tok-win",
            ])
            .unwrap_or_else(|e| panic!("failed parsing window {sub}: {e}"));
            assert_eq!(
                parsed.server.as_deref(),
                Some("https://voice.example.ts.net")
            );
            assert_eq!(parsed.token.as_deref(), Some("tok-win"));
            match parsed.command {
                Command::Window(win) => {
                    assert_eq!(win.device.as_deref(), Some("Workstation"));
                    assert_eq!(win.peer.as_deref(), Some("agy-win-1"));
                    assert!(win.json);
                    let expected_action = match sub {
                        "list" => "list",
                        "monitors" => "list_monitors",
                        "minimize-all" => "minimize_all",
                        "restore-all" => "restore_all",
                        _ => unreachable!(),
                    };
                    let (action, query, wait_ms) = window_command_to_request_parts(win.action);
                    assert_eq!(action, expected_action);
                    assert_eq!(query, None);
                    assert_eq!(wait_ms, None);
                }
                other => panic!("unexpected command: {other:?}"),
            }
        }

        for sub in ["focus", "minimize", "maximize", "close"] {
            let parsed = Cli::try_parse_from([
                "voxloop",
                "window",
                sub,
                "Visual",
                "Studio",
                "Code",
                "--device",
                "linux-desk-1",
            ])
            .unwrap_or_else(|e| panic!("failed parsing window {sub}: {e}"));
            match parsed.command {
                Command::Window(win) => {
                    assert_eq!(win.device.as_deref(), Some("linux-desk-1"));
                    let query = match win.action {
                        WindowCommand::Focus(q)
                        | WindowCommand::Minimize(q)
                        | WindowCommand::Maximize(q)
                        | WindowCommand::Close(q) => q.query,
                        other => panic!("unexpected window action: {other:?}"),
                    };
                    assert_eq!(query, vec!["Visual", "Studio", "Code"]);
                }
                other => panic!("unexpected command: {other:?}"),
            }

            // Missing required query fails clap parsing
            assert!(Cli::try_parse_from(["voxloop", "window", sub]).is_err());
        }

        let launch_cli = Cli::try_parse_from([
            "voxloop",
            "window",
            "launch",
            "firefox",
            "--json",
        ])
        .expect("parsed window launch");
        match launch_cli.command {
            Command::Window(win) => {
                assert_eq!(win.device, None);
                assert!(win.json);
                match win.action {
                    WindowCommand::Launch(a) => assert_eq!(a.app, vec!["firefox"]),
                    other => panic!("unexpected window action: {other:?}"),
                }
            }
            other => panic!("unexpected command: {other:?}"),
        }
        assert!(Cli::try_parse_from(["voxloop", "window", "launch"]).is_err());

        // Screenshot subcommand: default, --active, --monitor, --full, and positional query
        let shot_default = Cli::try_parse_from(["voxloop", "window", "screenshot"])
            .expect("parsed window screenshot");
        match shot_default.command {
            Command::Window(WindowArgs {
                action: WindowCommand::Screenshot(s),
                ..
            }) => {
                assert!(s.query.is_empty());
                assert!(!s.active && s.monitor.is_none() && !s.full);
            }
            other => panic!("unexpected command: {other:?}"),
        }

        for flag in ["--active", "--monitor", "--full"] {
            let parsed = Cli::try_parse_from([
                "voxloop",
                "window",
                "screenshot",
                flag,
                "--device",
                "Workstation",
                "--json",
            ])
            .unwrap_or_else(|e| panic!("failed parsing window screenshot {flag}: {e}"));
            match parsed.command {
                Command::Window(win) => {
                    assert_eq!(win.device.as_deref(), Some("Workstation"));
                    assert!(win.json);
                    match &win.action {
                        WindowCommand::Screenshot(s) => {
                            assert_eq!(s.active, flag == "--active");
                            assert_eq!(
                                s.monitor.as_deref(),
                                (flag == "--monitor").then_some("")
                            );
                            assert_eq!(s.full, flag == "--full");
                            assert!(s.query.is_empty());
                        }
                        other => panic!("unexpected window action: {other:?}"),
                    }
                    let (action, query, wait_ms) = window_command_to_request_parts(win.action);
                    assert_eq!(action, "screenshot");
                    assert_eq!(query.as_deref(), Some(flag.trim_start_matches("--")));
                    assert_eq!(wait_ms, Some(12_000));
                }
                other => panic!("unexpected command: {other:?}"),
            }
        }

        // Pointer-independent monitor selectors via --monitor <SELECTOR> and --monitor=<SELECTOR>
        for (argv, expected_query) in [
            (
                vec!["voxloop", "window", "screenshot", "--monitor", "DP-2"],
                "monitor:DP-2",
            ),
            (
                vec!["voxloop", "window", "screenshot", "--monitor=DP-2"],
                "monitor:DP-2",
            ),
            (
                vec!["voxloop", "window", "screenshot", "--monitor=portrait"],
                "monitor:portrait",
            ),
            (
                vec![
                    "voxloop",
                    "window",
                    "screenshot",
                    "--monitor",
                    "2160x3840",
                    "--json",
                ],
                "monitor:2160x3840",
            ),
            (
                vec!["voxloop", "window", "screenshot", "--monitor", "2"],
                "monitor:2",
            ),
        ] {
            let parsed = Cli::try_parse_from(&argv)
                .unwrap_or_else(|e| panic!("failed parsing {argv:?}: {e}"));
            match parsed.command {
                Command::Window(win) => {
                    let (action, query, wait_ms) = window_command_to_request_parts(win.action);
                    assert_eq!(action, "screenshot");
                    assert_eq!(query.as_deref(), Some(expected_query));
                    assert_eq!(wait_ms, Some(12_000));
                }
                other => panic!("unexpected command: {other:?}"),
            }
        }

        let shot_query = Cli::try_parse_from([
            "voxloop",
            "window",
            "screenshot",
            "Visual",
            "Studio",
            "Code",
            "--device",
            "linux-desk-1",
        ])
        .expect("parsed window screenshot query");
        match shot_query.command {
            Command::Window(win) => {
                assert_eq!(win.device.as_deref(), Some("linux-desk-1"));
                match win.action {
                    WindowCommand::Screenshot(s) => {
                        assert_eq!(s.query, vec!["Visual", "Studio", "Code"]);
                        assert!(!s.active && s.monitor.is_none() && !s.full);
                    }
                    other => panic!("unexpected window action: {other:?}"),
                }
            }
            other => panic!("unexpected command: {other:?}"),
        }

        // Stable window IDs (KWin {uuid}, bare uuid, and X11 0x... hex ID) parse as queries
        for id in [
            "{12345678-1234-5678-9abc-def012345678}",
            "12345678-1234-5678-9abc-def012345678",
            "0x04a00007",
        ] {
            let parsed_focus = Cli::try_parse_from(["voxloop", "window", "focus", id])
                .unwrap_or_else(|e| panic!("failed parsing window focus {id}: {e}"));
            match parsed_focus.command {
                Command::Window(WindowArgs {
                    action: WindowCommand::Focus(q),
                    ..
                }) => assert_eq!(q.query, vec![id]),
                other => panic!("unexpected command: {other:?}"),
            }

            let parsed_shot = Cli::try_parse_from(["voxloop", "window", "screenshot", id])
                .unwrap_or_else(|e| panic!("failed parsing window screenshot {id}: {e}"));
            match parsed_shot.command {
                Command::Window(WindowArgs {
                    action: WindowCommand::Screenshot(s),
                    ..
                }) => assert_eq!(s.query, vec![id]),
                other => panic!("unexpected command: {other:?}"),
            }
        }

        // Conflicting screenshot mode flags / query must fail clap parsing
        assert!(Cli::try_parse_from(["voxloop", "window", "screenshot", "--active", "--full"]).is_err());
        assert!(Cli::try_parse_from(["voxloop", "window", "screenshot", "--monitor", "--active"]).is_err());
        assert!(Cli::try_parse_from(["voxloop", "window", "screenshot", "--monitor", "DP-2", "--full"]).is_err());
        assert!(Cli::try_parse_from(["voxloop", "window", "screenshot", "--monitor=DP-2", "Firefox"]).is_err());
        assert!(Cli::try_parse_from(["voxloop", "window", "screenshot", "--active", "Firefox"]).is_err());

        // Monitor formatting helpers
        let mon = DesktopMonitorInfo {
            name: "DP-2".to_string(),
            model: "LG 27".to_string(),
            x: 3840,
            y: 0,
            width: 2160,
            height: 3840,
            scale: 1.25,
            portrait: true,
            active: true,
        };
        assert_eq!(format_monitor_geometry(&mon), "2160x3840+3840+0");
        assert_eq!(format_monitor_scale(1.0), "1.0x");
        assert_eq!(format_monitor_scale(1.25), "1.25x");
        assert_eq!(format_monitor_scale(1.5), "1.5x");
        assert_eq!(format_monitor_scale(2.0), "2.0x");
    }
}

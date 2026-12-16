#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

#[cfg(not(windows))]
compile_error!("Grok Bot RPC supports Windows only.");

mod avatars;
mod daemon;
mod monitor;
#[cfg(windows)]
mod panel;
mod styles;
mod view;

slint::include_modules!();

use daemon::{RpcButton, RpcSettings, PAUSE_FOREVER};
use slint::{ComponentHandle, ModelRc, VecModel};
use std::{
    cell::RefCell,
    fs,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    time::Duration,
};

/// Notification identity on Windows.
const APP_ID: &str = "io.github.inerthel-agi.grokbot-rich-presence";
#[cfg(windows)]
const RUN_REGISTRY_KEY: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";
#[cfg(windows)]
const RUN_REGISTRY_NAME: &str = "GrokBotRichPresence";

/// Structured view of the `state|bot|usage|discord|plan|presence|resets|since`
/// line written by the daemon.
#[derive(Debug, Clone, PartialEq)]
struct AppStatus {
    state: String,
    /// Name of the bot shown on Discord, unless "Hide bot name" is on.
    bot: String,
    discord: String,
    plan: String,
    usage: Vec<UsageEntry>,
    /// `live`, `paused`, `idle` or `off`: whether Discord currently shows the activity.
    presence: String,
    started_at_ms: Option<u64>,
}

#[derive(Debug, Clone, PartialEq)]
struct UsageEntry {
    label: String,
    value: String,
    percent: f64,
    resets_at_ms: Option<u64>,
}

// ---------- Settings file ----------

fn read_settings() -> Result<RpcSettings, String> {
    let path = settings_path()?;
    match fs::read_to_string(&path) {
        Ok(raw) => Ok(daemon::normalize_settings(
            serde_json::from_str::<RpcSettings>(raw.trim_start_matches('\u{feff}'))
                .unwrap_or_default(),
        )),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(RpcSettings::default()),
        Err(err) => Err(err.to_string()),
    }
}

/// Read-modify-write used by the tray, which only changes one field at a time.
fn update_settings(change: impl FnOnce(&mut RpcSettings)) -> Result<RpcSettings, String> {
    let _guard = settings_guard();
    let mut settings = read_settings()?;
    change(&mut settings);
    let settings = daemon::normalize_settings(settings);
    write_settings(&settings)?;
    Ok(settings)
}

fn save_settings(settings: RpcSettings) -> Result<(), String> {
    let mut settings = daemon::normalize_settings(settings);
    let _guard = settings_guard();
    // The pause belongs to the tray; a settings window opened earlier must not undo it.
    settings.paused_until_ms = read_settings()?.paused_until_ms;
    write_settings(&settings)
}

fn pause_presence(minutes: u64) -> Result<RpcSettings, String> {
    let until = if minutes == 0 {
        PAUSE_FOREVER
    } else {
        now_ms().saturating_add(minutes.min(24 * 60) * 60_000)
    };
    update_settings(|settings| settings.paused_until_ms = until)
}

fn write_settings(settings: &RpcSettings) -> Result<(), String> {
    let path = settings_path()?;
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|err| err.to_string())?;
    }

    let json = serde_json::to_string_pretty(settings).map_err(|err| err.to_string())?;
    // The daemon polls this file; a rename means it never reads a half-written copy.
    let tmp = path.with_extension("json.tmp");
    fs::write(&tmp, json).map_err(|err| err.to_string())?;
    fs::rename(&tmp, &path).map_err(|err| err.to_string())
}

/// Serializes read-modify-write cycles between the tray and the settings window.
static SETTINGS_LOCK: Mutex<()> = Mutex::new(());

fn settings_guard() -> std::sync::MutexGuard<'static, ()> {
    SETTINGS_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// `dark`, `system` or `light`; kept apart from the settings the daemon watches.
fn read_theme() -> String {
    let stored = app_data_dir()
        .ok()
        .and_then(|dir| fs::read_to_string(dir.join("theme.txt")).ok())
        .unwrap_or_default();
    match stored.trim() {
        mode @ ("oled" | "system" | "light") => mode.into(),
        _ => "dark".into(),
    }
}

fn write_theme(mode: &str) {
    if let Ok(dir) = app_data_dir() {
        let _ = fs::write(dir.join("theme.txt"), mode);
    }
}

/// The UI style picked in General (styles.rs), next to the theme.
fn read_style() -> &'static str {
    let stored = app_data_dir()
        .ok()
        .and_then(|dir| fs::read_to_string(dir.join("style.txt")).ok())
        .unwrap_or_default();
    styles::known(&stored)
}

fn write_style(design: &str) {
    if let Ok(dir) = app_data_dir() {
        let _ = fs::write(dir.join("style.txt"), styles::known(design));
    }
}

// ---------- Actions ----------

/// Grok Bot's install folder.
pub(crate) fn grok_bot_dir() -> Option<PathBuf> {
    ["ProgramFiles", "LOCALAPPDATA"]
        .into_iter()
        .filter_map(std::env::var_os)
        .flat_map(|dir| {
            let dir = PathBuf::from(dir);
            [dir.join("Grok Bot"), dir.join("Programs").join("Grok Bot")]
        })
        .find(|dir| dir.join("Grok Bot.exe").is_file())
}

/// Starts Grok Bot, or brings its window forward when it already runs. Without
/// an install, opens its download page.
fn open_grok_bot() -> Result<(), String> {
    match grok_bot_dir().map(|dir| dir.join("Grok Bot.exe")) {
        Some(exe) => std::process::Command::new(exe)
            .spawn()
            .map(|_| ())
            .map_err(|err| err.to_string()),
        None => open_with_shell("https://grok.com/bot/download"),
    }
}

/// Opens one of the app's fixed links; the interface only passes a key.
fn open_link(kind: &str) -> Result<(), String> {
    let url = match kind {
        "repo" => "https://github.com/inerthel-agi/grokbot-rpc",
        "profile" => "https://github.com/inerthel-agi",
        "issues" => "https://github.com/inerthel-agi/grokbot-rpc/issues",
        "release" => "https://github.com/inerthel-agi/grokbot-rpc/releases/latest",
        "slint" => "https://slint.dev",
        _ => return Err("Unknown link".into()),
    };
    open_with_shell(url)
}

fn open_data_folder() -> Result<(), String> {
    let dir = app_data_dir()?;
    fs::create_dir_all(&dir).map_err(|err| err.to_string())?;
    open_with_shell(&dir.to_string_lossy())
}

/// Hands a fixed URL, folder or shell link to the OS; never called with user input.
fn open_with_shell(target: &str) -> Result<(), String> {
    #[cfg(windows)]
    let mut command = {
        let root = std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into());
        std::process::Command::new(Path::new(&root).join("explorer.exe"))
    };
    command
        .arg(target)
        .spawn()
        .map(|_| ())
        .map_err(|err| err.to_string())
}

/// Returns whether the system accepted the notification.
pub(crate) fn notify(title: &str, body: &str) -> bool {
    let mut notification = notify_rust::Notification::new();
    notification.summary(title).body(body);
    // Windows only attributes a toast to the app once an installed shortcut
    // carries its id; a build run from cargo's target folder goes without.
    #[cfg(windows)]
    if !std::env::current_exe()
        .is_ok_and(|exe| exe.components().any(|part| part.as_os_str() == "target"))
    {
        notification.app_id(APP_ID);
    }
    notification.show().is_ok()
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

// ---------- Status line ----------

fn read_status_line() -> String {
    status_path()
        .ok()
        .and_then(|path| fs::read_to_string(path).ok())
        .map(|raw| raw.trim().to_string())
        .unwrap_or_default()
}

fn parse_status_line(line: &str) -> AppStatus {
    let mut parts = line.split('|').map(str::trim);
    let state = parts
        .next()
        .filter(|value| !value.is_empty())
        .unwrap_or("Grok Bot: Off");
    let bot = parts.next().unwrap_or("").to_string();
    let _usage = parts.next();
    let discord = parts.next().unwrap_or("").to_string();
    let plan = parts.next().unwrap_or("").to_string();
    let presence = match parts.next().filter(|value| !value.is_empty()) {
        Some(value) => value.to_string(),
        None if view::is_active(state) => "live".into(),
        None => "off".into(),
    };
    let resets: Vec<(&str, u64)> = parts
        .next()
        .unwrap_or("")
        .split(',')
        .filter_map(|pair| {
            let (label, ms) = pair.split_once('=')?;
            Some((label.trim(), ms.trim().parse().ok()?))
        })
        .collect();
    let started_at_ms = parts.next().and_then(|value| value.parse().ok());
    let mut usage = parse_status_usage(line);
    for entry in &mut usage {
        entry.resets_at_ms = resets
            .iter()
            .find(|(label, _)| label.eq_ignore_ascii_case(&entry.label))
            .map(|(_, ms)| *ms);
    }

    AppStatus {
        state: state.to_string(),
        bot,
        discord,
        plan,
        usage,
        presence,
        started_at_ms,
    }
}

fn parse_status_usage(status_line: &str) -> Vec<UsageEntry> {
    let mut entries = Vec::new();
    let usage_field = match status_line.split('|').nth(2) {
        Some(field) if !field.trim().is_empty() => field.trim().to_string(),
        _ => return entries,
    };
    let body = usage_field
        .strip_prefix("Usage:")
        .map(str::trim)
        .unwrap_or(usage_field.as_str());
    for raw in body.split('/') {
        let part = raw.trim();
        let head = part.strip_suffix("left").unwrap_or(part).trim_end();
        let Some((label, value)) = head.rsplit_once(' ') else {
            continue;
        };
        if label.trim() != "week" {
            continue;
        }
        let Ok(percent) = value.trim_end_matches('%').parse::<f64>() else {
            continue;
        };
        if !percent.is_finite() {
            continue;
        }
        entries.push(UsageEntry {
            label: capitalize(label.trim()),
            value: value.to_string(),
            percent: percent.clamp(0.0, 100.0),
            resets_at_ms: None,
        });
    }
    entries
}

fn capitalize(label: &str) -> String {
    let mut chars = label.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
        None => String::new(),
    }
}

// ---------- Start with the system ----------

#[cfg(windows)]
fn startup_menu_label() -> &'static str {
    "Start on Windows"
}

#[cfg(windows)]
fn startup_enabled() -> bool {
    reg_command()
        .args(["query", RUN_REGISTRY_KEY, "/v", RUN_REGISTRY_NAME])
        .output()
        .map(|output| output.status.success())
        .unwrap_or(false)
}

#[cfg(windows)]
fn set_startup_enabled(enabled: bool) -> Result<(), String> {
    let mut command = reg_command();
    if enabled {
        let exe = std::env::current_exe().map_err(|err| err.to_string())?;
        let startup_command = format!("\"{}\"", exe.to_string_lossy());
        command.args([
            "add",
            RUN_REGISTRY_KEY,
            "/v",
            RUN_REGISTRY_NAME,
            "/t",
            "REG_SZ",
            "/d",
            &startup_command,
            "/f",
        ]);
    } else {
        command.args(["delete", RUN_REGISTRY_KEY, "/v", RUN_REGISTRY_NAME, "/f"]);
    }

    let status = command.status().map_err(|err| err.to_string())?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("reg.exe exited with {status}"))
    }
}

#[cfg(windows)]
fn reg_command() -> std::process::Command {
    use std::ffi::OsString;
    use std::os::windows::process::CommandExt;

    let system_root =
        std::env::var_os("SystemRoot").unwrap_or_else(|| OsString::from(r"C:\Windows"));
    let reg_path = Path::new(&system_root).join("System32").join("reg.exe");
    let mut command = std::process::Command::new(reg_path);
    command.creation_flags(0x08000000);
    command
}

// ---------- Tray ----------
// The tray icon and its panel live in panel.rs.

thread_local! {
    static SETTINGS: RefCell<Option<SettingsUi>> = const { RefCell::new(None) };
}

/// Event-loop thread only, like the two functions below.
pub(crate) fn set_tray_icon(rgba: Vec<u8>, width: u32, height: u32) {
    #[cfg(windows)]
    panel::set_icon(&rgba, width, height);
}

pub(crate) fn set_tray_tip(tip: String) {
    #[cfg(windows)]
    panel::set_tip(&tip);
}

/// Shows a tray action's effect right away instead of at the monitor's next tick.
fn tray_changed(settings: &RpcSettings) {
    #[cfg(windows)]
    {
        let _ = settings;
        panel::refresh();
    }
}

// Actions of the tray panel.
fn pause(minutes: u64) {
    if let Ok(settings) = pause_presence(minutes) {
        tray_changed(&settings);
    }
}

fn resume() {
    if let Ok(settings) = update_settings(|settings| settings.paused_until_ms = 0) {
        tray_changed(&settings);
    }
}

fn set_hide_bot(enabled: bool) {
    if let Ok(settings) = update_settings(|settings| settings.hide_bot = enabled) {
        tray_changed(&settings);
    }
    // An open settings window shows the same switch.
    with_settings(|ui| {
        ui.settings.hide_bot = enabled;
        ui.window.global::<App>().set_hide_bot(enabled);
        ui.refresh();
    });
}

fn quit() {
    let _ = slint::quit_event_loop();
}

fn strings(values: &[String]) -> ModelRc<slint::SharedString> {
    ModelRc::new(VecModel::from(
        values
            .iter()
            .map(|value| value.as_str().into())
            .collect::<Vec<slint::SharedString>>(),
    ))
}

/// Colours, motion and fonts for a newly created window.
fn apply_theme(theme: &Theme) {
    theme.set_mode(read_theme().into());
    styles::apply(theme, read_style());
    theme.set_motion(animations_enabled());
    theme.set_mono(mono_font().into());
}

/// Gives the window's title bar and border the theme's colours (title bar colour
/// needs Windows 11; Windows 10 only switches it between light and dark), so
/// the frame matches the app instead of the Windows theme.
/// Returns the colours applied, to repaint only when the theme changes.
#[cfg(windows)]
fn paint_frame(window: &slint::Window, theme: &Theme) -> [slint::Color; 3] {
    use slint::winit_030::winit::{platform::windows::WindowExtWindows, window::Theme as Frame};
    use slint::winit_030::{winit::platform::windows::Color, WinitWindowAccessor};
    let colors = [theme.get_panel(), theme.get_text(), theme.get_frame()];
    let rgb = |color: slint::Color| Color::from_rgb(color.red(), color.green(), color.blue());
    let dark = theme.get_dark();
    window.with_winit_window(|frame| {
        // Light or dark caption buttons, which keep their own colours.
        frame.set_theme(Some(if dark { Frame::Dark } else { Frame::Light }));
        frame.set_title_background_color(Some(rgb(colors[0])));
        frame.set_title_text_color(rgb(colors[1]));
        frame.set_border_color(Some(rgb(colors[2])));
        hide_caption(frame);
    });
    colors
}

/// Leaves the title bar empty: the sidebar already shows the name and the logo.
/// The window keeps both for the taskbar and Alt+Tab.
#[cfg(windows)]
fn hide_caption(frame: &slint::winit_030::winit::window::Window) {
    use slint::winit_030::winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
    use windows::Win32::UI::Controls::{
        SetWindowThemeAttribute, WTA_NONCLIENT, WTA_OPTIONS, WTNCA_NODRAWCAPTION, WTNCA_NODRAWICON,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        SendMessageW, ICON_SMALL, WM_GETICON, WM_SETICON,
    };
    let Ok(RawWindowHandle::Win32(handle)) = frame.window_handle().map(|handle| handle.as_raw())
    else {
        return;
    };
    let window = HWND(handle.hwnd.get() as _);
    let flags = WTNCA_NODRAWCAPTION | WTNCA_NODRAWICON;
    let options = WTA_OPTIONS {
        dwFlags: flags,
        dwMask: flags,
    };
    let small = Some(WPARAM(ICON_SMALL as usize));
    unsafe {
        let _ = SetWindowThemeAttribute(
            window,
            WTA_NONCLIENT,
            (&raw const options).cast(),
            size_of::<WTA_OPTIONS>() as u32,
        );
        // Windows 11 keeps drawing an icon set before the call until that icon
        // changes: take it off and put it straight back.
        let icon = SendMessageW(window, WM_GETICON, small, None);
        SendMessageW(window, WM_SETICON, small, None);
        SendMessageW(window, WM_SETICON, small, Some(LPARAM(icon.0)));
    }
}

// ---------- Settings window ----------

/// The bots, the one open in Grok Bot, the one picked here, and which custom images Grok Bot has.
type BotList = (Vec<daemon::BotInfo>, Option<String>, String, Vec<bool>);

/// The settings window exists only while it is open; closing it frees its memory.
struct SettingsUi {
    window: SettingsWindow,
    /// What the form currently holds; fields without a control keep their saved value.
    settings: RpcSettings,
    dirty: bool,
    shown: Option<view::StatusView>,
    /// Bot list last given to the window.
    shown_bots: Option<BotList>,
    ticks: u32,
    /// Colours last given to the title bar; "System" can change them while the window is open.
    frame: Option<[slint::Color; 3]>,
    save: slint::Timer,
    _tick: slint::Timer,
}

fn fill_form(app: &App, settings: &RpcSettings) {
    let button = |index: usize| {
        settings
            .buttons
            .get(index)
            .map(|button| (button.label.clone(), button.url.clone()))
            .unwrap_or_default()
    };
    app.set_mode(settings.mode.as_str().into());
    app.set_bot(settings.bot.as_str().into());
    app.set_show_usage(settings.show_usage);
    app.set_show_plan(settings.show_plan);
    app.set_show_avatar(settings.show_avatar);
    app.set_hide_bot(settings.hide_bot);
    app.set_show_elapsed(settings.show_elapsed);
    app.set_idle_minutes(settings.idle_clear_minutes as i32);
    app.set_template(settings.custom_state.as_str().into());
    app.set_label0(button(0).0.into());
    app.set_url0(button(0).1.into());
    app.set_label1(button(1).0.into());
    app.set_url1(button(1).1.into());
    app.set_notify_low(settings.notify_low);
    app.set_notify_reset(settings.notify_reset);
    app.set_check_updates(settings.check_updates);
}

/// Copies the form into `settings`; fields without a control keep their value.
fn read_form(app: &App, settings: &mut RpcSettings) {
    settings.mode = app.get_mode().into();
    settings.bot = app.get_bot().into();
    settings.show_usage = app.get_show_usage();
    settings.show_plan = app.get_show_plan();
    settings.show_avatar = app.get_show_avatar();
    settings.hide_bot = app.get_hide_bot();
    settings.show_elapsed = app.get_show_elapsed();
    settings.idle_clear_minutes = app.get_idle_minutes().max(0) as u64;
    settings.custom_state = app.get_template().into();
    settings.notify_low = app.get_notify_low();
    settings.notify_reset = app.get_notify_reset();
    settings.check_updates = app.get_check_updates();
    settings.buttons = [
        (app.get_label0(), app.get_url0()),
        (app.get_label1(), app.get_url1()),
    ]
    .into_iter()
    .map(|(label, url)| RpcButton {
        label: label.trim().into(),
        url: url.trim().into(),
    })
    .filter(|button| !button.label.is_empty() && !button.url.is_empty())
    .collect();
}

/// The bot's custom image, or its face as Grok Bot draws it; empty when Grok
/// Bot has no picture for its shape, and the window shows a dot of its colour instead.
fn bot_avatar(bot: &daemon::BotInfo) -> slint::Image {
    let image = |rgba: Vec<u8>, size: usize| {
        let size = size as u32;
        slint::Image::from_rgba8(slint::SharedPixelBuffer::clone_from_slice(
            &rgba, size, size,
        ))
    };
    if let Some(rgba) = bot
        .photo
        .as_deref()
        .and_then(|key| avatars::photo_rgba(key, avatars::PHOTO_SIZE))
    {
        return image(rgba, avatars::PHOTO_SIZE);
    }
    avatars::avatar_rgba(&bot.shape, avatars::avatar_rgb(&bot.color))
        .map(|rgba| image(rgba, avatars::SIZE))
        .unwrap_or_default()
}

fn with_settings(update: impl FnOnce(&mut SettingsUi)) {
    SETTINGS.with(|slot| {
        if let Some(ui) = slot.borrow_mut().as_mut() {
            update(ui);
        }
    });
}

impl SettingsUi {
    fn message(&self, text: &str, saved: bool) {
        let app = self.window.global::<App>();
        app.set_message(text.into());
        app.set_saved(saved);
    }

    /// Status, limits and the Discord preview.
    fn refresh(&mut self) {
        let now = now_ms();
        let status = parse_status_line(&read_status_line());
        let app = self.window.global::<App>();
        let view = view::StatusView::new(&status, &self.settings, now);
        if self.shown.as_ref() != Some(&view) {
            app.set_active(view.active);
            app.set_source_label(view.source_label.into());
            app.set_plan_label(view.plan_label.as_str().into());
            app.set_has_plan(view.has_plan);
            app.set_discord_status(view.discord_status.as_str().into());
            app.set_limits(ModelRc::new(VecModel::from(
                view.limits
                    .iter()
                    .map(|limit| Limit {
                        figure: limit.figure.as_str().into(),
                        caption: limit.caption.as_str().into(),
                        percent: limit.percent,
                        level: limit.level,
                        reset_in: limit.reset_in.as_str().into(),
                        reset_date: limit.reset_date.as_str().into(),
                    })
                    .collect::<Vec<_>>(),
            )));
            app.set_dc_activity(view.dc_activity.into());
            app.set_dc_details(view.dc_details.as_str().into());
            app.set_dc_state(view.dc_state.as_str().into());
            app.set_dc_note(view.dc_note.into());
            app.set_dc_buttons(strings(&view.dc_buttons));
            self.shown = Some(view);
        }
        app.set_dc_time(view::elapsed(&status, &self.settings, now).into());
        app.set_update_version(monitor::latest_version().unwrap_or_default().into());
        self.refresh_bots();
    }

    /// The bots to choose from, the one open in Grok Bot and the one picked here.
    fn refresh_bots(&mut self) {
        let (bots, open) = daemon::bot_choices();
        // Grok Bot can download a custom image after the bot list names it.
        let photos = bots
            .iter()
            .map(|bot| {
                bot.photo
                    .as_deref()
                    .and_then(avatars::photo_path)
                    .is_some_and(|path| path.is_file())
            })
            .collect();
        let wanted = (bots, open, self.settings.bot.clone(), photos);
        if self.shown_bots.as_ref() == Some(&wanted) {
            return;
        }
        let (bots, open, chosen, _) = &wanted;
        let app = self.window.global::<App>();
        let name_of = |id: &str| {
            bots.iter()
                .find(|bot| bot.id == id)
                .map(|bot| bot.name.as_str())
        };
        // A pinned bot deleted in Grok Bot falls back to following it, like the daemon.
        app.set_follow_open(name_of(chosen).is_none());
        app.set_open_bot(open.as_deref().and_then(name_of).unwrap_or("").into());
        let choices: Vec<BotChoice> = bots
            .iter()
            .map(|bot| {
                let [r, g, b] = avatars::avatar_rgb(&bot.color);
                BotChoice {
                    id: bot.id.as_str().into(),
                    name: bot.name.as_str().into(),
                    color: slint::Color::from_rgb_u8(r, g, b),
                    avatar: bot_avatar(bot),
                    open: open.as_deref() == Some(bot.id.as_str()),
                }
            })
            .collect();
        // The bot on the Discord card: the pinned one, else the one open in Grok Bot.
        let shown = choices
            .iter()
            .find(|bot| bot.id == chosen.as_str())
            .or_else(|| choices.iter().find(|bot| bot.open));
        app.set_dc_avatar(shown.map(|bot| bot.avatar.clone()).unwrap_or_default());
        app.set_bots(ModelRc::new(VecModel::from(choices)));
        self.shown_bots = Some(wanted);
    }

    fn refresh_history(&self) {
        let app = self.window.global::<App>();
        let history = monitor::load_history();
        let days = view::week_days(&history.hours, now_ms(), view::local_offset_ms());
        let busiest = days.iter().map(|(_, used)| *used).fold(1.0, f64::max);
        let percent = |used: f64| {
            if history.hours.is_empty() {
                "—".to_string()
            } else {
                format!("{}%", used.round())
            }
        };
        app.set_has_history(!history.hours.is_empty());
        app.set_used_today(percent(days.last().map_or(0.0, |(_, used)| *used)).into());
        app.set_used_week(percent(days.iter().map(|(_, used)| *used).sum()).into());
        app.set_days(ModelRc::new(VecModel::from(
            days.iter()
                .enumerate()
                .map(|(index, (name, used))| Day {
                    name: (*name).into(),
                    share: (used / busiest) as f32,
                    today: index == days.len() - 1,
                })
                .collect::<Vec<_>>(),
        )));
    }

    fn refresh_startup(&self) {
        let app = self.window.global::<App>();
        app.set_startup_label(startup_menu_label().into());
        app.set_startup_enabled(startup_enabled());
    }

    fn save_now(&mut self) {
        self.save.stop();
        if !self.dirty {
            return;
        }
        self.dirty = false;
        match save_settings(self.settings.clone()) {
            Ok(()) => self.message(
                &format!(
                    "Saved · {}",
                    view::local_clock(now_ms(), view::local_offset_ms())
                ),
                true,
            ),
            Err(error) => self.message(&format!("Could not save: {error}"), false),
        }
    }

    fn repaint_frame(&mut self) {
        let theme = self.window.global::<Theme>();
        let wanted = [theme.get_panel(), theme.get_text(), theme.get_frame()];
        if self.frame != Some(wanted) {
            self.frame = Some(paint_frame(self.window.window(), &theme));
        }
    }

    fn tick(&mut self) {
        self.ticks += 1;
        self.repaint_frame();
        // The tray can flip this switch while the window stays open.
        if !self.dirty && self.ticks.is_multiple_of(2) {
            if let Ok(fresh) = read_settings() {
                if fresh.hide_bot != self.settings.hide_bot {
                    self.settings.hide_bot = fresh.hide_bot;
                    self.window.global::<App>().set_hide_bot(fresh.hide_bot);
                }
            }
        }
        self.refresh();
        if self.ticks.is_multiple_of(60) {
            self.refresh_history();
        }
    }
}

fn open_settings() {
    let open = SETTINGS.with(|slot| slot.borrow().as_ref().map(|ui| ui.window.clone_strong()));
    if let Some(window) = open {
        // Showing it again is what brings an already open window to the front.
        let _ = window.hide();
        let _ = window.show();
        return;
    }
    let Ok(window) = SettingsWindow::new() else {
        return;
    };
    apply_theme(&window.global::<Theme>());
    let app = window.global::<App>();
    app.set_version(env!("CARGO_PKG_VERSION").into());
    app.on_changed(|| {
        with_settings(|ui| {
            read_form(&ui.window.global::<App>(), &mut ui.settings);
            ui.dirty = true;
            ui.message("Saving…", false);
            ui.save.start(
                slint::TimerMode::SingleShot,
                Duration::from_millis(300),
                || with_settings(SettingsUi::save_now),
            );
            ui.refresh();
        });
    });
    app.on_set_theme(|mode| {
        write_theme(&mode);
        with_settings(|ui| {
            ui.window.global::<Theme>().set_mode(mode);
            ui.repaint_frame();
        });
    });
    app.on_set_design(|design| {
        write_style(&design);
        with_settings(|ui| {
            styles::apply(&ui.window.global::<Theme>(), &design);
            ui.repaint_frame();
        });
    });
    app.on_toggle_startup(|| {
        let result = set_startup_enabled(!startup_enabled());
        with_settings(|ui| {
            if let Err(error) = &result {
                ui.message(error, false);
            }
            ui.refresh_startup();
        });
    });
    app.on_reconnect(|| {
        daemon::request_reconnect();
        with_settings(|ui| ui.message("Reconnecting to Discord…", true));
    });
    app.on_open_data(|| report(open_data_folder()));
    app.on_open_link(|kind| report(open_link(&kind)));
    app.on_close(close_settings);
    window.window().on_close_requested(|| {
        close_settings();
        slint::CloseRequestResponse::HideWindow
    });

    let tick = slint::Timer::default();
    tick.start(slint::TimerMode::Repeated, Duration::from_secs(1), || {
        with_settings(SettingsUi::tick)
    });
    let mut ui = SettingsUi {
        window,
        settings: read_settings().unwrap_or_default(),
        dirty: false,
        shown: None,
        shown_bots: None,
        ticks: 0,
        frame: None,
        save: slint::Timer::default(),
        _tick: tick,
    };
    fill_form(&ui.window.global::<App>(), &ui.settings);
    ui.refresh();
    ui.refresh_history();
    ui.refresh_startup();
    let _ = ui.window.show();
    // Slint creates the real window when this event-loop turn ends: painting the
    // title bar before that does nothing and leaves it in the Windows colours.
    let weak = ui.window.as_weak();
    let _ = slint::spawn_local(async move {
        use slint::winit_030::WinitWindowAccessor;
        let Some(window) = weak.upgrade() else {
            return;
        };
        if window.window().winit_window().await.is_ok() {
            with_settings(SettingsUi::repaint_frame);
        }
    });
    SETTINGS.with(|slot| *slot.borrow_mut() = Some(ui));
}

/// Cascadia Mono ships with Windows 11; older Windows has Consolas.
pub(crate) fn mono_font() -> &'static str {
    let fonts = std::env::var_os("SystemRoot").map(|root| Path::new(&root).join("Fonts"));
    if fonts.is_some_and(|dir| dir.join("CascadiaMono.ttf").is_file()) {
        "Cascadia Mono"
    } else {
        "Consolas"
    }
}

/// Follows Windows' "Animation effects" setting.
#[cfg(windows)]
fn animations_enabled() -> bool {
    use windows::Win32::UI::WindowsAndMessaging::{
        SystemParametersInfoW, SPI_GETCLIENTAREAANIMATION, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS,
    };
    let mut enabled: i32 = 1;
    let read = unsafe {
        SystemParametersInfoW(
            SPI_GETCLIENTAREAANIMATION,
            0,
            Some(&mut enabled as *mut i32 as *mut _),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    };
    read.is_err() || enabled != 0
}

fn report(result: Result<(), String>) {
    if let Err(error) = result {
        with_settings(|ui| ui.message(&error, false));
    }
}

fn close_settings() {
    with_settings(SettingsUi::save_now);
    // Dropped from a fresh event-loop turn: this runs inside one of the window's own callbacks.
    slint::Timer::single_shot(Duration::ZERO, || {
        if let Some(ui) = SETTINGS.with(|slot| slot.borrow_mut().take()) {
            let _ = ui.window.hide();
        }
    });
}

// ---------- Startup ----------

fn acquire_instance_lock(path: &Path) -> std::io::Result<Option<fs::File>> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let file = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)?;
    match file.try_lock() {
        Ok(()) => Ok(Some(file)),
        Err(std::fs::TryLockError::WouldBlock) => Ok(None),
        Err(std::fs::TryLockError::Error(error)) => Err(error),
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    // A second launch (Start menu, double-click) asks the running app for its settings window.
    let open_request = app_data_dir()?.join("open-settings.request");
    // Keep the OS lock alive until the app exits; crashes release it too.
    let Some(_instance) = acquire_instance_lock(&app_data_dir()?.join("desktop-instance.lock"))?
    else {
        fs::write(&open_request, b"")?;
        return Ok(());
    };
    let _ = fs::remove_file(&open_request);

    let stop = Arc::new(AtomicBool::new(false));
    let daemon = std::thread::spawn({
        let stop = Arc::clone(&stop);
        let (settings, status) = (settings_path().ok(), status_path().ok());
        move || daemon::run(stop, settings, status)
    });

    #[cfg(windows)]
    let base_icon = {
        panel::select_backend()?;
        let icon = panel::tray_rgba().ok_or("the tray picture could not be decoded")?;
        panel::add_icon(&icon.0, icon.1, icon.2, "Grok Bot RPC")?;
        Some(icon)
    };
    monitor::spawn(base_icon);
    // Normally the app starts quietly in the tray.
    if std::env::args().any(|arg| arg == "--settings") {
        open_settings();
    }
    let open_requests = slint::Timer::default();
    open_requests.start(
        slint::TimerMode::Repeated,
        Duration::from_millis(500),
        move || {
            if fs::remove_file(&open_request).is_ok() {
                open_settings();
            }
        },
    );

    slint::run_event_loop_until_quit()?;

    // "Quit" can come while a change still waits for its delayed save.
    with_settings(SettingsUi::save_now);
    SETTINGS.with(|slot| slot.borrow_mut().take());
    #[cfg(windows)]
    panel::shutdown();
    stop.store(true, Ordering::SeqCst);
    let _ = daemon.join();
    Ok(())
}

fn settings_path() -> Result<PathBuf, String> {
    Ok(app_data_dir()?.join("settings.json"))
}

fn status_path() -> Result<PathBuf, String> {
    Ok(app_data_dir()?.join("status.txt"))
}

fn app_data_dir() -> Result<PathBuf, String> {
    std::env::var_os("LOCALAPPDATA")
        .map(|dir| Path::new(&dir).join("grokbot-rich-presence"))
        .ok_or_else(|| "LOCALAPPDATA is not set".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn instance_lock_rejects_duplicates_and_releases_on_drop() {
        let path = std::env::temp_dir().join(format!(
            "grokbot-rpc-instance-test-{}.lock",
            std::process::id()
        ));
        let first = acquire_instance_lock(&path).unwrap().unwrap();
        assert!(acquire_instance_lock(&path).unwrap().is_none());
        drop(first);
        let next = acquire_instance_lock(&path).unwrap().unwrap();
        drop(next);
        fs::remove_file(path).unwrap();
    }

    /// Two form fields wired to each other's setting would save the wrong option.
    #[test]
    fn settings_form_round_trips_every_field() {
        i_slint_backend_testing::init_no_event_loop();
        let window = SettingsWindow::new().unwrap();
        let app = window.global::<App>();
        let base = serde_json::to_value(RpcSettings::default()).unwrap();
        let flags: Vec<String> = base
            .as_object()
            .unwrap()
            .iter()
            .filter(|(_, value)| value.is_boolean())
            .map(|(key, _)| key.clone())
            .collect();
        assert!(flags.len() >= 7);
        // One flag on at a time: a swap or a missing field changes the result.
        for on in &flags {
            let mut value = base.clone();
            for flag in &flags {
                value[flag] = serde_json::json!(flag == on);
            }
            value["mode"] = "competing".into();
            value["bot"] = "b68bca06-374d".into();
            value["idle_clear_minutes"] = 30.into();
            value["custom_state"] = "{bot} · {week}".into();
            value["buttons"] = serde_json::json!([
                {"label": "A", "url": "https://a.example"},
                {"label": "B", "url": "https://b.example"},
            ]);
            let settings: RpcSettings = serde_json::from_value(value).unwrap();
            fill_form(&app, &settings);
            let mut read = RpcSettings::default();
            read_form(&app, &mut read);
            assert_eq!(
                serde_json::to_value(&read).unwrap(),
                serde_json::to_value(&settings).unwrap(),
                "with only {on} on"
            );
        }
    }

    #[test]
    #[ignore = "Shows a desktop notification"]
    fn live_notification() {
        assert!(notify("Grok Bot RPC", "Notification test"));
    }

    #[test]
    fn status_line_splits_every_field() {
        let status = parse_status_line(
            "Grok Bot: Running|Spotify Pilot|Usage: week 66% left|Discord: Connected (user)|Premium|paused|week=9000|1234",
        );
        assert_eq!(status.state, "Grok Bot: Running");
        assert_eq!(status.bot, "Spotify Pilot");
        assert_eq!(status.discord, "Discord: Connected (user)");
        assert_eq!(status.plan, "Premium");
        assert_eq!(status.presence, "paused");
        assert_eq!(status.started_at_ms, Some(1234));
        assert_eq!(status.usage.len(), 1);
        assert_eq!(status.usage[0].label, "Week");
        assert_eq!(status.usage[0].percent, 66.0);
        assert_eq!(status.usage[0].resets_at_ms, Some(9000));
    }

    #[test]
    fn empty_status_line_means_grok_bot_is_off() {
        for line in ["", "Grok Bot: Off||||"] {
            let status = parse_status_line(line);
            assert_eq!(status.state, "Grok Bot: Off");
            assert_eq!(status.presence, "off");
            assert!(status.bot.is_empty() && status.usage.is_empty());
        }
        assert!(parse_status_usage("Grok Bot: Running|Bot|Usage: 5h 3% left|").is_empty());
    }

    #[test]
    fn avatar_colours_follow_grok_bot_and_have_a_fallback() {
        assert_eq!(avatars::avatar_rgb("green"), [0x00, 0xc9, 0x72]);
        assert_eq!(avatars::avatar_rgb("mystery"), avatars::avatar_rgb("gray"));
        let unknown = daemon::BotInfo {
            shape: "no-such-shape".into(),
            ..Default::default()
        };
        assert_eq!(bot_avatar(&unknown).size().width, 0);
    }
}

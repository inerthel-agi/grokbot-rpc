use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    fs::{self, File},
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, LazyLock, Mutex,
    },
    thread,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

#[cfg(windows)]
use std::fs::OpenOptions;
#[cfg(windows)]
use std::os::windows::io::AsRawHandle;

#[cfg(windows)]
use windows::{
    core::PWSTR,
    Win32::{
        Foundation::{CloseHandle, FILETIME, HANDLE},
        System::{
            Diagnostics::ToolHelp::{
                CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W,
                TH32CS_SNAPPROCESS,
            },
            Pipes::{GetNamedPipeServerProcessId, GetNamedPipeServerSessionId, PeekNamedPipe},
            RemoteDesktop::ProcessIdToSessionId,
            Threading::{
                GetCurrentProcessId, GetProcessTimes, OpenProcess, QueryFullProcessImageNameW,
                PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
            },
        },
    },
};

/// Discord application shown as "Grok Bot". Overridden by `DISCORD_CLIENT_ID`.
const DEFAULT_DISCORD_CLIENT_ID: &str = "1582559619710980239";
/// Rich Presence art asset uploaded to the Discord application.
const LARGE_IMAGE_KEY: &str = "grokbot_logo";
const GROK_BOT_EXE: &str = "Grok Bot.exe";
const SCAN_INTERVAL_MS: u64 = 1000;
const UI_REFRESH_INTERVAL_MS: u64 = 500;
const IPC_RETRY_MS: u64 = 10_000;
const IPC_READ_TIMEOUT_MS: u64 = 5000;
const RPC_REFRESH_INTERVAL_MS: u64 = 15_000;
const IDLE_GRACE_MS: u64 = 10_000;
const ACTIVITY_PLAYING: u8 = 0;
const ACTIVITY_LISTENING: u8 = 2;
const ACTIVITY_WATCHING: u8 = 3;
const ACTIVITY_COMPETING: u8 = 5;

/// Pause value meaning "until the user resumes". It is JavaScript's largest safe
/// integer: `u64::MAX` would not survive a JSON round trip through a float.
pub(crate) const PAUSE_FOREVER: u64 = 9_007_199_254_740_991;
static RECONNECT_REQUESTED: AtomicBool = AtomicBool::new(false);

/// Asks the daemon loop to drop and reopen its Discord connection.
pub(crate) fn request_reconnect() {
    RECONNECT_REQUESTED.store(true, Ordering::SeqCst);
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct RpcButton {
    pub(crate) label: String,
    pub(crate) url: String,
}

/// Shared by the daemon and the settings window so a saved field is never dropped.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct RpcSettings {
    pub(crate) mode: String,
    pub(crate) buttons: Vec<RpcButton>,
    /// Id of the bot to show; empty follows the bot open in Grok Bot.
    pub(crate) bot: String,
    /// Weekly limit left.
    pub(crate) show_usage: bool,
    /// Grok Bot plan, e.g. "Premium".
    pub(crate) show_plan: bool,
    /// Shows "Using Grok Bot" instead of the bot name.
    pub(crate) hide_bot: bool,
    /// The bot's avatar as Discord's small image, uploaded once to freeimage.host.
    pub(crate) show_avatar: bool,
    pub(crate) show_elapsed: bool,
    /// Clears the presence after this many minutes without Grok Bot activity; 0 disables it.
    pub(crate) idle_clear_minutes: u64,
    /// Optional template for Discord's state line, e.g. `{bot} · {week}`.
    pub(crate) custom_state: String,
    /// Unix ms until which the presence stays hidden; `PAUSE_FOREVER` waits for a resume.
    pub(crate) paused_until_ms: u64,
    pub(crate) notify_low: bool,
    pub(crate) notify_reset: bool,
    pub(crate) check_updates: bool,
}

impl Default for RpcSettings {
    fn default() -> Self {
        Self {
            mode: "playing".into(),
            buttons: vec![RpcButton {
                label: "Get Grok Bot".into(),
                url: "https://grok.com/product/bot".into(),
            }],
            bot: String::new(),
            show_usage: true,
            show_plan: false,
            hide_bot: false,
            show_avatar: true,
            show_elapsed: true,
            idle_clear_minutes: 0,
            custom_state: String::new(),
            paused_until_ms: 0,
            notify_low: true,
            notify_reset: false,
            check_updates: true,
        }
    }
}

impl RpcSettings {
    pub(crate) fn is_paused(&self, now: u64) -> bool {
        now < self.paused_until_ms
    }
}

/// One bot of the Grok Bot roster.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct BotInfo {
    pub(crate) id: String,
    pub(crate) name: String,
    /// Avatar shape and colour names used by Grok Bot, e.g. "hex" and "green".
    pub(crate) shape: String,
    pub(crate) color: String,
    /// Key of the custom image, which replaces the shape when Grok Bot has a copy.
    pub(crate) photo: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
struct LimitSnapshot {
    used_percent: f64,
    resets_at_ms: Option<u64>,
    observed_at_ms: u64,
}

#[derive(Debug, Clone, PartialEq)]
struct WeeklyUsage {
    limit: Option<LimitSnapshot>,
    plan: Option<String>,
}

#[derive(Debug, Clone, Default)]
struct DetectionResult {
    running: bool,
    started_at_ms: Option<u64>,
    /// The bot shown on Discord, after the choice made in the settings.
    bot: Option<BotInfo>,
    /// Last time the user looked at or wrote to a bot, for "Clear when idle".
    last_activity_ms: u64,
    usage: Option<WeeklyUsage>,
    /// Public URLs of the bot's avatar and of the logo, once uploaded; set only
    /// while the presence is published.
    avatar_url: Option<String>,
    logo_url: Option<String>,
}

#[derive(Default)]
struct StateMachine {
    last_non_idle: Option<DetectionResult>,
    last_non_idle_at_ms: u64,
    last_emitted: DetectionResult,
    anchor_start_ms: Option<u64>,
}

pub fn run(stop: Arc<AtomicBool>, settings_path: Option<PathBuf>, status_path: Option<PathBuf>) {
    let settings_path = settings_path.unwrap_or_else(|| app_data_dir().join("settings.json"));
    let status_path = status_path.unwrap_or_else(|| app_data_dir().join("status.txt"));
    let client_id = std::env::var("DISCORD_CLIENT_ID")
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| DEFAULT_DISCORD_CLIENT_ID.to_string());
    let scan_interval_ms = parse_env_u64("SCAN_INTERVAL_MS", SCAN_INTERVAL_MS, 1000);
    let idle_grace_ms = parse_env_u64("IDLE_GRACE_MS", IDLE_GRACE_MS, 0);

    let mut machine = StateMachine::default();
    let mut ipc: Option<DiscordIpc> = None;
    let mut next_ipc_attempt_at = 0;
    let mut last_key = String::new();
    let mut last_status_line: Option<String> = None;
    let mut last_rpc_refresh_at = 0;
    let mut settings_modified = modified_ms(&settings_path);
    let mut settings = read_rpc_settings(&settings_path);
    let mut result = detect(&mut machine, idle_grace_ms, &settings.bot);
    let mut last_scan_at = now_ms();

    while !stop.load(Ordering::SeqCst) {
        if modified_ms(&settings_path) != settings_modified {
            settings_modified = modified_ms(&settings_path);
            settings = read_rpc_settings(&settings_path);
            last_key.clear();
            // A new bot choice shows at once instead of at the next scan.
            last_scan_at = 0;
        }

        if RECONNECT_REQUESTED.swap(false, Ordering::SeqCst) {
            if let Some(client) = ipc.as_mut() {
                let _ = client.clear_activity();
            }
            ipc = None;
            next_ipc_attempt_at = 0;
            last_key.clear();
        }

        // Without an application ID, Discord refuses the handshake: do not try.
        if ipc.is_none() && !client_id.is_empty() && now_ms() >= next_ipc_attempt_at {
            ipc = DiscordIpc::connect(&client_id).ok();
            if ipc.is_some() {
                last_key.clear();
            } else {
                next_ipc_attempt_at = now_ms() + IPC_RETRY_MS;
            }
        }

        let now = now_ms();
        let scanned = now.saturating_sub(last_scan_at) >= scan_interval_ms;
        if scanned {
            result = detect(&mut machine, idle_grace_ms, &settings.bot);
            last_scan_at = now;
        }

        let mut display_result = result.clone();
        let presence = presence_state(&display_result, &settings, now);
        // Nothing is uploaded for a presence Discord does not show.
        if presence == Presence::Live {
            display_result.logo_url = logo_url();
            if settings.show_avatar && !settings.hide_bot {
                display_result.avatar_url = display_result.bot.as_ref().and_then(avatar_url);
                if scanned {
                    prefetch_avatars(&bot_choices().0);
                }
            }
        }
        // The status line keeps unfiltered usage: the show_* flags only gate what is
        // published to Discord, not what the tray panel displays locally.
        let discord = match (&ipc, client_id.is_empty()) {
            (_, true) => DiscordLink::NoApp,
            (Some(client), _) => DiscordLink::Connected(client.username.as_deref()),
            (None, _) => DiscordLink::Disconnected,
        };
        let status_line = format_status_line(&display_result, discord, presence);
        filter_usage(&mut display_result, &settings);
        if last_status_line.as_deref() != Some(status_line.as_str()) {
            write_status(&status_path, &status_line);
            last_status_line = Some(status_line);
        }

        let key = match presence {
            Presence::Live => presence_key(&display_result, &settings),
            hidden => hidden.as_str().to_string(),
        };
        let should_refresh_rpc = now.saturating_sub(last_rpc_refresh_at) >= RPC_REFRESH_INTERVAL_MS;
        if key != last_key || should_refresh_rpc {
            if let Some(client) = ipc.as_mut() {
                let activity = (presence == Presence::Live)
                    .then(|| build_activity(&display_result, &settings))
                    .flatten();
                let sent = match activity {
                    Some(activity) => client.set_activity(activity),
                    None => client.clear_activity(),
                };

                if sent.is_ok() {
                    last_key = key;
                    last_rpc_refresh_at = now;
                } else {
                    ipc = None;
                    next_ipc_attempt_at = now + IPC_RETRY_MS;
                    last_key.clear();
                    last_rpc_refresh_at = 0;
                }
            }
        }

        sleep_polling(&stop, UI_REFRESH_INTERVAL_MS);
    }

    if let Some(client) = ipc.as_mut() {
        let _ = client.clear_activity();
    }
    clear_status(&status_path);
}

fn detect(machine: &mut StateMachine, idle_grace_ms: u64, pinned_bot: &str) -> DetectionResult {
    let starts = grok_bot_start_times();
    // Usage and bots are read even while Grok Bot is closed: the tray still shows them.
    let data = persistence_dir()
        .map(|dir| read_grok_data(&dir))
        .unwrap_or_default();
    let bot = data.shown_bot(pinned_bot);
    // Grok Bot stays open in the background all day: the bot open in it counts
    // from when it was picked, not from when the app started.
    let picked_at = data
        .selected_at_ms
        .filter(|_| bot.as_ref().map(|bot| &bot.id) == data.selected.as_ref());
    let result = DetectionResult {
        running: !starts.is_empty(),
        started_at_ms: starts.into_iter().flatten().min().max(picked_at),
        bot,
        last_activity_ms: data.last_activity_ms,
        usage: data.usage,
        avatar_url: None,
        logo_url: None,
    };
    machine.step(result, idle_grace_ms)
}

impl StateMachine {
    fn step(&mut self, result: DetectionResult, idle_grace_ms: u64) -> DetectionResult {
        let now = now_ms();
        if result.running {
            // The timer keeps running across bot switches; it restarts only with Grok Bot.
            if self.anchor_start_ms.is_none() || !self.last_emitted.running {
                self.anchor_start_ms = result.started_at_ms;
            }

            let mut merged = result;
            merged.started_at_ms = self.anchor_start_ms;
            self.last_non_idle = Some(merged.clone());
            self.last_non_idle_at_ms = now;
            self.last_emitted = merged.clone();
            return merged;
        }

        if let Some(last) = &self.last_non_idle {
            if now.saturating_sub(self.last_non_idle_at_ms) < idle_grace_ms {
                return last.clone();
            }
        }

        self.last_non_idle = None;
        self.anchor_start_ms = None;
        self.last_emitted = result.clone();
        result
    }
}

// ---------- Grok Bot processes ----------

#[cfg(windows)]
struct ProcessEntry {
    process_id: u32,
    name: String,
}

/// Start time of every Grok Bot process (the Electron main process and its helpers)
/// in this Windows session: a process another user names `Grok Bot.exe` must not
/// turn this user's presence and avatar uploads on.
#[cfg(windows)]
fn grok_bot_start_times() -> Vec<Option<u64>> {
    let own = session_of(unsafe { GetCurrentProcessId() });
    list_process_entries()
        .into_iter()
        .filter(|entry| entry.name.eq_ignore_ascii_case(GROK_BOT_EXE))
        .filter(|entry| own.is_some() && session_of(entry.process_id) == own)
        .map(|entry| query_process_creation_ms(entry.process_id))
        .collect()
}

#[cfg(windows)]
fn session_of(process_id: u32) -> Option<u32> {
    let mut session = 0u32;
    unsafe { ProcessIdToSessionId(process_id, &mut session) }
        .ok()
        .map(|_| session)
}

#[cfg(windows)]
fn list_process_entries() -> Vec<ProcessEntry> {
    let Ok(snapshot) = (unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) }) else {
        return Vec::new();
    };

    let mut entries = Vec::new();
    let mut entry = PROCESSENTRY32W {
        dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };

    if unsafe { Process32FirstW(snapshot, &mut entry) }.is_ok() {
        loop {
            entries.push(ProcessEntry {
                process_id: entry.th32ProcessID,
                name: wide_to_string(&entry.szExeFile),
            });

            if unsafe { Process32NextW(snapshot, &mut entry) }.is_err() {
                break;
            }
        }
    }

    close_handle(snapshot);
    entries
}

#[cfg(windows)]
fn query_process_creation_ms(process_id: u32) -> Option<u64> {
    let handle =
        unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, process_id) }.ok()?;
    let mut creation = FILETIME::default();
    let mut exit = FILETIME::default();
    let mut kernel = FILETIME::default();
    let mut user = FILETIME::default();
    let result =
        unsafe { GetProcessTimes(handle, &mut creation, &mut exit, &mut kernel, &mut user) };
    close_handle(handle);
    result.ok()?;
    filetime_to_unix_ms(creation)
}

#[cfg(windows)]
fn close_handle(handle: HANDLE) {
    let _ = unsafe { CloseHandle(handle) };
}

#[cfg(windows)]
fn wide_to_string(value: &[u16]) -> String {
    let len = value.iter().position(|ch| *ch == 0).unwrap_or(value.len());
    String::from_utf16_lossy(&value[..len])
}

#[cfg(windows)]
fn filetime_to_unix_ms(value: FILETIME) -> Option<u64> {
    const WINDOWS_TO_UNIX_EPOCH_MS: u64 = 11_644_473_600_000;
    let ticks = ((value.dwHighDateTime as u64) << 32) | value.dwLowDateTime as u64;
    let ms = ticks / 10_000;
    ms.checked_sub(WINDOWS_TO_UNIX_EPOCH_MS)
}

// ---------- Grok Bot data ----------
// Grok Bot keeps its client state in %APPDATA%\Grok Bot\sand-client-persistence,
// one JSON file per key: `{"schemaVersion":N,"value":...}`, named after the key
// in lowercase base32. Only bot names, colours, the selection, activity times and
// the weekly usage are read; conversation text is never kept or sent.

#[derive(Debug, Default)]
struct GrokData {
    roster: Vec<BotInfo>,
    /// Id of the bot open in Grok Bot, and when it was picked.
    selected: Option<String>,
    selected_at_ms: Option<u64>,
    last_activity_ms: u64,
    usage: Option<WeeklyUsage>,
}

impl GrokData {
    /// The pinned bot while it still exists, otherwise the bot open in Grok Bot.
    fn shown_bot(&self, pinned: &str) -> Option<BotInfo> {
        let find = |id: &str| self.roster.iter().find(|bot| bot.id == id).cloned();
        find(pinned).or_else(|| self.selected.as_deref().and_then(find))
    }
}

/// Bots of the signed-in Grok Bot account and the id of the one open in Grok Bot,
/// for the settings window.
pub(crate) fn bot_choices() -> (Vec<BotInfo>, Option<String>) {
    let data = persistence_dir()
        .map(|dir| read_grok_data(&dir))
        .unwrap_or_default();
    (data.roster, data.selected)
}

fn persistence_dir() -> Option<PathBuf> {
    let dir = std::env::var_os("APPDATA")?;
    Some(
        PathBuf::from(dir)
            .join("Grok Bot")
            .join("sand-client-persistence"),
    )
}

fn read_grok_data(dir: &Path) -> GrokData {
    let slot = read_blob(&blob_path(
        dir,
        "sand.client.slice.client-meta.account-slot",
    ));
    let Some(slot) = slot.as_ref().and_then(Value::as_str) else {
        return GrokData::default();
    };
    let key = |name: &str| {
        blob_path(
            dir,
            &format!("sand.client.slice.account.{}.{name}", uri_component(slot)),
        )
    };
    let roster = read_blob(&key("roster.last-roster")).unwrap_or_default();
    let selection = key("selection.last-agent");
    let selected = read_blob(&selection)
        .and_then(|value| value["agentId"].as_str().map(str::to_string))
        .filter(|id| is_bot_id(id));
    let selected_at_ms = modified_ms(&selection);
    GrokData {
        roster: parse_roster(&roster),
        selected,
        selected_at_ms,
        last_activity_ms: roster_activity(&roster).max(selected_at_ms.unwrap_or(0)),
        usage: read_blob(&key("weekly-usage.cache")).and_then(|value| parse_usage(&value)),
    }
}

/// The `value` of a Grok Bot state file, re-read only when the file changes. A file
/// caught mid-write keeps the previous answer until the next poll.
fn read_blob(path: &Path) -> Option<Value> {
    static CACHE: Mutex<BTreeMap<PathBuf, (u64, Value)>> = Mutex::new(BTreeMap::new());
    let Some(mtime) = modified_ms(path) else {
        if let Ok(mut cache) = CACHE.lock() {
            cache.remove(path);
        }
        return None;
    };
    let mut cache = CACHE.lock().ok()?;
    if cache.get(path).is_none_or(|(seen, _)| *seen != mtime) {
        // Grok Bot's state files are a few KiB; anything past 16 MiB is not one.
        let mut raw = Vec::new();
        let parsed = fs::File::open(path)
            .and_then(|file| file.take(16 << 20).read_to_end(&mut raw))
            .ok()
            .filter(|read| *read < 16 << 20)
            .and_then(|_| serde_json::from_slice::<Value>(&raw).ok());
        if let Some(mut parsed) = parsed {
            // `get_mut`, not `[]`: indexing a JSON array or string mutably panics.
            let value = parsed.get_mut("value").map(Value::take).unwrap_or_default();
            cache.insert(path.to_path_buf(), (mtime, value));
        }
    }
    cache.get(path).map(|(_, value)| value.clone())
}

fn blob_path(dir: &Path, key: &str) -> PathBuf {
    dir.join(format!("{}.blob", base32(key.as_bytes())))
}

/// RFC 4648 base32, lowercase and without padding, as Grok Bot names its files.
fn base32(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 32] = b"abcdefghijklmnopqrstuvwxyz234567";
    let mut out = String::with_capacity(bytes.len() * 8 / 5 + 1);
    let (mut buffer, mut bits) = (0u32, 0u32);
    for &byte in bytes {
        buffer = ((buffer << 8) | byte as u32) & 0xFFFF;
        bits += 8;
        while bits >= 5 {
            bits -= 5;
            out.push(ALPHABET[((buffer >> bits) & 31) as usize] as char);
        }
    }
    if bits > 0 {
        out.push(ALPHABET[((buffer << (5 - bits)) & 31) as usize] as char);
    }
    out
}

/// JavaScript's `encodeURIComponent`, which Grok Bot applies to the account slot.
fn uri_component(value: &str) -> String {
    value
        .bytes()
        .map(|byte| {
            if byte.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&byte) {
                (byte as char).to_string()
            } else {
                format!("%{byte:02X}")
            }
        })
        .collect()
}

fn is_bot_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 64 && id.chars().all(|ch| ch.is_ascii_alphanumeric() || ch == '-')
}

fn parse_roster(roster: &Value) -> Vec<BotInfo> {
    roster["rows"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|row| row["isRemovedFromSidebar"].as_bool() != Some(true))
        .filter_map(|row| {
            let id = row["id"].as_str().filter(|id| is_bot_id(id))?;
            // Grok Bot draws a bot without a stored avatar as a black blob.
            let word = |key: &str, fallback: &str| {
                row[key]
                    .as_str()
                    .filter(|word| {
                        word.len() <= 24 && word.chars().all(|ch| ch.is_ascii_alphanumeric())
                    })
                    .unwrap_or(fallback)
                    .to_ascii_lowercase()
            };
            Some(BotInfo {
                id: id.to_string(),
                name: sanitize_field(row["name"].as_str(), 64)?,
                shape: word("avatarShape", "blob"),
                color: word("avatarColor", "black"),
                // Also a file name: only letters, digits and dashes get through.
                photo: row["avatarPhoto"]["key"]
                    .as_str()
                    .filter(|key| is_bot_id(key))
                    .map(str::to_string),
            })
        })
        .collect()
}

/// Last time the user opened or wrote to any bot. Bots that work on their own
/// update `lastActivityAt`, so that field does not count.
fn roster_activity(roster: &Value) -> u64 {
    roster["rows"]
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|row| [&row["lastViewedAt"], &row["localActivityAt"]])
        .filter_map(Value::as_f64)
        .map(|ms| ms.max(0.0) as u64)
        .max()
        .unwrap_or(0)
}

fn parse_usage(cache: &Value) -> Option<WeeklyUsage> {
    if cache["kind"].as_str() != Some("present") {
        return None;
    }
    let reading = &cache["reading"];
    let usage = &reading["usage"];
    let ms = |value: &Value| value.as_f64().filter(|ms| *ms > 0.0).map(|ms| ms as u64);
    let plan = usage["unifiedPlanName"]
        .as_str()
        .or_else(|| usage["grokPlanLabel"].as_str());
    Some(WeeklyUsage {
        limit: usage["percentUsed"].as_f64().map(|used| LimitSnapshot {
            used_percent: used.clamp(0.0, 100.0),
            resets_at_ms: ms(&usage["nextResetMs"]),
            observed_at_ms: ms(&reading["readAtMs"]).unwrap_or(0),
        }),
        plan: sanitize_field(plan, 24),
    })
}

// ---------- Bot avatars on Discord ----------
// Discord shows a small image only from an asset of the application or from a
// public https URL. Each avatar goes once to freeimage.host, and its URL is kept in
// avatar-urls.json so the same picture is never sent twice. catbox.moe was
// dropped: Discord's image proxy failed on about half of its links.

const AVATAR_HOST: &str = "https://freeimage.host/api/1/upload";
/// The guest key freeimage.host publishes for anonymous uploads.
const AVATAR_HOST_KEY: &str = "key=6d207e02198a847aa98d0a2a901485a5";
const AVATAR_URL_PREFIX: &str = "https://iili.io/";
const AVATAR_RETRY_MS: u64 = 2 * 60_000;
/// Shape avatars are sent 4 times larger than the 36 px face pictures.
const AVATAR_UPLOAD_SIZE: usize = 144;
/// Custom images keep the 256 px Grok Bot stores them at.
const PHOTO_UPLOAD_SIZE: usize = 256;

#[derive(Debug, Clone)]
enum Upload {
    Pending,
    Done(String),
    Failed(u64),
}

static AVATAR_UPLOADS: LazyLock<Mutex<BTreeMap<String, Upload>>> = LazyLock::new(|| {
    let saved: BTreeMap<String, String> = fs::read(avatar_urls_path())
        .ok()
        .and_then(|raw| serde_json::from_slice(&raw).ok())
        .unwrap_or_default();
    Mutex::new(
        saved
            .into_iter()
            .filter(|(_, url)| is_avatar_url(url))
            .map(|(key, url)| (key, Upload::Done(url)))
            .collect(),
    )
});

/// What identifies the picture: its custom image, or its shape and colour.
fn avatar_key(bot: &BotInfo) -> String {
    match &bot.photo {
        Some(photo) => format!("photo-{photo}"),
        None => format!("v1-{}-{}", bot.shape, bot.color),
    }
}

fn is_avatar_url(url: &str) -> bool {
    url.starts_with(AVATAR_URL_PREFIX)
        && url.len() <= 96
        && url[AVATAR_URL_PREFIX.len()..]
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '.')
}

/// Public URL of the bot's avatar, once uploaded.
fn avatar_url(bot: &BotInfo) -> Option<String> {
    let bot = bot.clone();
    upload_once(avatar_key(&bot), move || avatar_png(&bot))
}

/// Uploads the other bots' avatars one at a time, so switching bots shows the
/// picture at once instead of after its upload.
fn prefetch_avatars(bots: &[BotInfo]) {
    let Ok(uploads) = AVATAR_UPLOADS.lock() else {
        return;
    };
    if uploads
        .values()
        .any(|upload| matches!(upload, Upload::Pending))
    {
        return;
    }
    let next = bots
        .iter()
        .find(|bot| !uploads.contains_key(&avatar_key(bot)))
        .cloned();
    drop(uploads);
    if let Some(bot) = next {
        avatar_url(&bot);
    }
}

/// Discord's large image: the app's logo, sent like the avatars because the
/// Discord application may have no art asset. The asset key is the fallback.
fn logo_url() -> Option<String> {
    upload_once("v1-logo".into(), || {
        Some(include_bytes!("../../assets/icon.png").to_vec())
    })
}

/// Public URL of a picture. The first time, it starts the upload in the
/// background and returns None; a failed upload is tried again 2 minutes later.
fn upload_once(
    key: String,
    png: impl FnOnce() -> Option<Vec<u8>> + Send + 'static,
) -> Option<String> {
    let mut uploads = AVATAR_UPLOADS.lock().ok()?;
    match uploads.get(&key) {
        Some(Upload::Done(url)) => return Some(url.clone()),
        Some(Upload::Pending) => return None,
        Some(Upload::Failed(at)) if now_ms().saturating_sub(*at) < AVATAR_RETRY_MS => return None,
        _ => {}
    }
    uploads.insert(key.clone(), Upload::Pending);
    thread::spawn(move || {
        let url = png().and_then(|png| upload_avatar(&key, &png));
        if let Ok(mut uploads) = AVATAR_UPLOADS.lock() {
            uploads.insert(
                key,
                url.map_or_else(|| Upload::Failed(now_ms()), Upload::Done),
            );
            let saved: BTreeMap<&String, &String> = uploads
                .iter()
                .filter_map(|(key, upload)| match upload {
                    Upload::Done(url) => Some((key, url)),
                    _ => None,
                })
                .collect();
            if let Ok(json) = serde_json::to_vec_pretty(&saved) {
                let _ = fs::write(avatar_urls_path(), json);
            }
        }
    });
    None
}

/// The picture to send: Grok Bot's copy of the custom image, or the face drawn
/// for the settings window, enlarged. Both are re-encoded here, so only pixels
/// that decoded as a picture are uploaded, never the stored file's own bytes.
fn avatar_png(bot: &BotInfo) -> Option<Vec<u8>> {
    if let Some(photo) = bot
        .photo
        .as_deref()
        .and_then(|key| crate::avatars::photo_rgba(key, PHOTO_UPLOAD_SIZE))
    {
        return encode_png(&photo, PHOTO_UPLOAD_SIZE);
    }
    let size = crate::avatars::SIZE;
    let face = crate::avatars::avatar_rgba(&bot.shape, crate::avatars::avatar_rgb(&bot.color))?;
    let big = crate::avatars::shrink(&face, size, size, AVATAR_UPLOAD_SIZE);
    encode_png(&big, AVATAR_UPLOAD_SIZE)
}

fn encode_png(rgba: &[u8], size: usize) -> Option<Vec<u8>> {
    let mut png = Vec::new();
    let mut encoder = png::Encoder::new(&mut png, size as u32, size as u32);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header().ok()?;
    writer.write_image_data(rgba).ok()?;
    writer.finish().ok()?;
    Some(png)
}

/// Sends the picture to freeimage.host anonymously with Windows' own curl and returns its URL.
#[cfg(windows)]
fn upload_avatar(key: &str, png: &[u8]) -> Option<String> {
    use std::os::windows::process::CommandExt;
    let dir = app_data_dir().join("avatars");
    fs::create_dir_all(&dir).ok()?;
    // The key holds only letters, digits and dashes, so the path is safe for curl's -F.
    let file = dir.join(format!("{key}.png"));
    fs::write(&file, png).ok()?;
    let root = std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into());
    let output = std::process::Command::new(Path::new(&root).join("System32").join("curl.exe"))
        .creation_flags(0x08000000)
        .args(["-fsS", "--max-time", "30", "-H", "User-Agent: grokbot-rpc"])
        .args(["--form-string", AVATAR_HOST_KEY])
        .args([
            "--form-string",
            "action=upload",
            "--form-string",
            "format=txt",
            "-F",
        ])
        .arg(format!("source=@{};type=image/png", file.display()))
        .arg(AVATAR_HOST)
        .output()
        .ok()?;
    let url = String::from_utf8_lossy(&output.stdout).trim().to_string();
    (output.status.success() && is_avatar_url(&url)).then_some(url)
}

fn avatar_urls_path() -> PathBuf {
    app_data_dir().join("avatar-urls.json")
}

// ---------- Discord activity ----------

fn build_activity(result: &DetectionResult, settings: &RpcSettings) -> Option<Value> {
    if !result.running {
        return None;
    }
    let mode = normalize_mode(&settings.mode);
    let activity_type = match mode.as_str() {
        "watching" => ACTIVITY_WATCHING,
        "listening" => ACTIVITY_LISTENING,
        "competing" => ACTIVITY_COMPETING,
        _ => ACTIVITY_PLAYING,
    };

    let mut activity = json!({
        "name": "Grok Bot",
        "type": activity_type,
        "created_at": now_ms(),
        "instance": false,
        "details": build_details(result, &mode, settings.hide_bot),
        "state": build_state_line(result, settings),
        "assets": {
            "large_image": result.logo_url.as_deref().unwrap_or(LARGE_IMAGE_KEY),
            "large_text": build_large_image_text(result),
        },
    });

    if let (Some(url), Some(bot)) = (&result.avatar_url, &result.bot) {
        activity["assets"]["small_image"] = json!(url);
        activity["assets"]["small_text"] = json!(sanitize_field(Some(&bot.name), 64));
    }
    if let Some(started_at_ms) = result.started_at_ms.filter(|_| settings.show_elapsed) {
        activity["timestamps"] = json!({ "start": started_at_ms / 1000 });
    }
    if mode == "watching" && !settings.buttons.is_empty() {
        activity["buttons"] =
            serde_json::to_value(settings.buttons.iter().take(2).collect::<Vec<_>>()).ok()?;
    }

    Some(activity)
}

/// "Chatting with <bot>"; "Hide bot name" leaves only the app.
fn build_details(result: &DetectionResult, mode: &str, hide_bot: bool) -> String {
    let watching = mode == "watching";
    let bot = result
        .bot
        .as_ref()
        .filter(|_| !hide_bot)
        .and_then(|bot| sanitize_field(Some(&bot.name), 64));
    match bot {
        Some(name) if watching => format!("Watching {name}"),
        Some(name) => format!("Chatting with {name}"),
        None if watching => "Watching Grok Bot".into(),
        None => "Using Grok Bot".into(),
    }
}

fn build_state_line(result: &DetectionResult, settings: &RpcSettings) -> String {
    if let Some(custom) = render_state_template(result, settings) {
        return custom;
    }
    let parts = compact_usage_parts(result);
    if parts.is_empty() {
        "Desktop app".into()
    } else {
        // Discord's state field allows 128 characters.
        truncate(parts.join(" - "), 128)
    }
}

/// Fills `settings.custom_state`. Tokens without a value are dropped with their
/// separator, so `{bot} · {plan}` never ends with a dangling `·`.
fn render_state_template(result: &DetectionResult, settings: &RpcSettings) -> Option<String> {
    let template = settings.custom_state.trim();
    if template.is_empty() {
        return None;
    }
    let usage = result.usage.as_ref();
    let values = [
        (
            "{bot}",
            result
                .bot
                .as_ref()
                .filter(|_| !settings.hide_bot)
                .and_then(|bot| sanitize_field(Some(&bot.name), 64)),
        ),
        (
            "{week}",
            usage
                .and_then(|usage| usage.limit.as_ref())
                .map(|limit| format!("{}%", used_percent(limit))),
        ),
        ("{plan}", usage.and_then(|usage| usage.plan.clone())),
    ];
    let mut text = template.to_string();
    for (token, value) in values {
        text = text.replace(token, value.as_deref().unwrap_or(""));
    }
    let rendered = sanitize_field(Some(&drop_dangling_separators(&text)), 128)?;
    (rendered.chars().count() >= 2).then_some(rendered)
}

fn drop_dangling_separators(text: &str) -> String {
    let is_separator = |word: &str| {
        word.chars()
            .all(|ch| matches!(ch, '·' | '-' | '|' | '/' | '•' | '—'))
    };
    let mut words: Vec<&str> = Vec::new();
    for word in text.split_whitespace() {
        if is_separator(word) && words.last().is_none_or(|last| is_separator(last)) {
            continue;
        }
        words.push(word);
    }
    while words.last().is_some_and(|last| is_separator(last)) {
        words.pop();
    }
    words.join(" ")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Presence {
    Off,
    Paused,
    Idle,
    Live,
}

impl Presence {
    fn as_str(self) -> &'static str {
        match self {
            Presence::Off => "off",
            Presence::Paused => "paused",
            Presence::Idle => "idle",
            Presence::Live => "live",
        }
    }
}

fn presence_state(result: &DetectionResult, settings: &RpcSettings, now: u64) -> Presence {
    if !result.running {
        return Presence::Off;
    }
    if settings.is_paused(now) {
        return Presence::Paused;
    }
    if settings.idle_clear_minutes > 0 {
        let last_activity = result
            .last_activity_ms
            .max(result.started_at_ms.unwrap_or(0));
        if now.saturating_sub(last_activity) >= settings.idle_clear_minutes.saturating_mul(60_000) {
            return Presence::Idle;
        }
    }
    Presence::Live
}

fn build_large_image_text(result: &DetectionResult) -> String {
    let usage = compact_usage_parts(result);
    if usage.is_empty() {
        "Grok Bot".into()
    } else {
        truncate(format!("Grok Bot - {}", usage.join(" - ")), 128)
    }
}

/// "week 34% used" and the plan, when `filter_usage` kept them.
fn compact_usage_parts(result: &DetectionResult) -> Vec<String> {
    let mut parts = Vec::new();
    if let Some(usage) = &result.usage {
        if let Some(limit) = &usage.limit {
            parts.push(format!("week {}% used", used_percent(limit)));
        }
        if let Some(plan) = &usage.plan {
            parts.push(plan.clone());
        }
    }
    parts
}

#[derive(Debug, Clone, Copy)]
enum DiscordLink<'a> {
    NoApp,
    Disconnected,
    Connected(Option<&'a str>),
}

/// `state|bot|usage|discord|plan|presence|resets|since`, read by the tray and the settings window.
fn format_status_line(
    result: &DetectionResult,
    discord: DiscordLink,
    presence: Presence,
) -> String {
    let field = |value: &str, max: usize| {
        sanitize_field(Some(&value.replace('|', "/")), max).unwrap_or_default()
    };
    let state = if result.running {
        "Grok Bot: Running"
    } else {
        "Grok Bot: Off"
    };
    // The settings window applies "Hide bot name" itself, for its live preview.
    let bot = result
        .bot
        .as_ref()
        .map(|bot| field(&bot.name, 64))
        .unwrap_or_default();
    let limit = result.usage.as_ref().and_then(|usage| usage.limit.as_ref());
    let usage_line = limit
        .map(|limit| format!("Usage: week {}% left", remaining_percent(limit)))
        .unwrap_or_default();
    let discord = match discord {
        DiscordLink::NoApp => "Discord: No application ID".to_string(),
        DiscordLink::Disconnected => "Discord: Not connected".into(),
        DiscordLink::Connected(user) => format!(
            "Discord: Connected ({})",
            user.map(|user| field(user, 32)).unwrap_or_default()
        ),
    };
    let plan = result
        .usage
        .as_ref()
        .and_then(|usage| usage.plan.as_deref())
        .map(|plan| field(plan, 24))
        .unwrap_or_default();
    let resets = limit
        .and_then(|limit| limit.resets_at_ms)
        .filter(|reset| *reset > now_ms())
        .map(|reset| format!("week={reset}"))
        .unwrap_or_default();
    let since = result
        .started_at_ms
        .map(|ms| ms.to_string())
        .unwrap_or_default();
    format!(
        "{state}|{bot}|{usage_line}|{discord}|{plan}|{}|{resets}|{since}",
        presence.as_str()
    )
}

fn read_rpc_settings(path: &Path) -> RpcSettings {
    let raw = match fs::read_to_string(path) {
        Ok(raw) => raw,
        Err(_) => return RpcSettings::default(),
    };
    normalize_settings(
        serde_json::from_str::<RpcSettings>(raw.trim_start_matches('\u{feff}')).unwrap_or_default(),
    )
}

pub(crate) fn normalize_settings(mut settings: RpcSettings) -> RpcSettings {
    settings.mode = normalize_mode(&settings.mode);
    if !is_bot_id(&settings.bot) {
        settings.bot.clear();
    }
    settings.idle_clear_minutes = settings.idle_clear_minutes.min(24 * 60);
    settings.paused_until_ms = settings.paused_until_ms.min(PAUSE_FOREVER);
    settings.custom_state = settings
        .custom_state
        .chars()
        .filter(|ch| !ch.is_control())
        .take(128)
        .collect();
    settings.buttons = settings
        .buttons
        .into_iter()
        .filter_map(|button| {
            let label = clean_label(&button.label)?;
            let url = clean_url(&button.url)?;
            Some(RpcButton { label, url })
        })
        .take(2)
        .collect();
    settings
}

fn filter_usage(result: &mut DetectionResult, settings: &RpcSettings) {
    if let Some(usage) = result.usage.as_mut() {
        if !settings.show_usage {
            usage.limit = None;
        }
        if !settings.show_plan {
            usage.plan = None;
        }
    }
}

// ---------- Discord IPC ----------

struct DiscordIpc {
    connection: IpcConnection,
    username: Option<String>,
    nonce: u64,
}

enum IpcConnection {
    #[cfg(windows)]
    File(File),
}

impl Read for IpcConnection {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        match self {
            #[cfg(windows)]
            Self::File(file) => {
                wait_pipe_readable(file, IPC_READ_TIMEOUT_MS)?;
                file.read(buf)
            }
        }
    }
}

// Named pipes opened as files block forever on read; poll with PeekNamedPipe
// so a stalled Discord client cannot hang the daemon loop.
#[cfg(windows)]
fn wait_pipe_readable(file: &impl AsRawHandle, timeout_ms: u64) -> std::io::Result<()> {
    let handle = HANDLE(file.as_raw_handle());
    let deadline = now_ms() + timeout_ms;
    loop {
        let mut available = 0u32;
        unsafe { PeekNamedPipe(handle, None, 0, None, Some(&mut available), None) }.map_err(
            |_| std::io::Error::new(std::io::ErrorKind::ConnectionAborted, "discord ipc closed"),
        )?;
        if available > 0 {
            return Ok(());
        }
        if now_ms() >= deadline {
            return Err(std::io::Error::new(
                std::io::ErrorKind::TimedOut,
                "discord ipc read timeout",
            ));
        }
        thread::sleep(Duration::from_millis(25));
    }
}

impl Write for IpcConnection {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        match self {
            #[cfg(windows)]
            Self::File(file) => file.write(buf),
        }
    }

    fn flush(&mut self) -> std::io::Result<()> {
        match self {
            #[cfg(windows)]
            Self::File(file) => file.flush(),
        }
    }
}

impl DiscordIpc {
    fn connect(client_id: &str) -> std::io::Result<Self> {
        let mut client = Self {
            connection: connect_discord_ipc()?,
            username: None,
            nonce: 0,
        };
        client.send_frame(0, &json!({ "v": 1, "client_id": client_id }))?;
        let ready = client.read_frame()?;
        client.username = ready
            .get("data")
            .and_then(|data| data.get("user"))
            .and_then(|user| user.get("username"))
            .and_then(Value::as_str)
            .map(str::to_string);
        Ok(client)
    }

    fn set_activity(&mut self, activity: Value) -> std::io::Result<()> {
        let nonce = self.next_nonce();
        self.send_frame(
            1,
            &json!({
                "cmd": "SET_ACTIVITY",
                "args": { "pid": std::process::id(), "activity": activity },
                "nonce": nonce,
            }),
        )?;
        self.read_response(&nonce)
    }

    fn clear_activity(&mut self) -> std::io::Result<()> {
        let nonce = self.next_nonce();
        self.send_frame(
            1,
            &json!({
                "cmd": "SET_ACTIVITY",
                "args": { "pid": std::process::id() },
                "nonce": nonce,
            }),
        )?;
        self.read_response(&nonce)
    }

    fn read_response(&mut self, nonce: &str) -> std::io::Result<()> {
        for _ in 0..4 {
            let frame = self.read_frame()?;
            if frame.get("nonce").and_then(Value::as_str) == Some(nonce) {
                if frame.get("evt").and_then(Value::as_str) == Some("ERROR") {
                    return Err(std::io::Error::other("discord rpc error"));
                }
                return Ok(());
            }
        }
        Ok(())
    }

    fn next_nonce(&mut self) -> String {
        self.nonce += 1;
        format!("grokbot-rpc-{}-{}", std::process::id(), self.nonce)
    }

    fn send_frame(&mut self, opcode: u32, payload: &Value) -> std::io::Result<()> {
        let data = serde_json::to_vec(payload)?;
        self.connection.write_all(&opcode.to_le_bytes())?;
        self.connection
            .write_all(&(data.len() as u32).to_le_bytes())?;
        self.connection.write_all(&data)?;
        self.connection.flush()
    }

    fn read_frame(&mut self) -> std::io::Result<Value> {
        loop {
            let mut header = [0u8; 8];
            self.connection.read_exact(&mut header)?;
            let opcode = u32::from_le_bytes(header[0..4].try_into().unwrap());
            let len = u32::from_le_bytes(header[4..8].try_into().unwrap()) as usize;
            if len > 1024 * 1024 {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "discord ipc frame too large",
                ));
            }
            let mut payload = vec![0u8; len];
            self.connection.read_exact(&mut payload)?;
            let value: Value = serde_json::from_slice(&payload)?;
            match opcode {
                1 => return Ok(value),
                2 => {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::ConnectionAborted,
                        "discord closed ipc",
                    ));
                }
                3 => {
                    let _ = self.send_frame(4, &value);
                }
                _ => {}
            }
        }
    }
}

/// An identification-level pipe handle: a server posing as Discord cannot act
/// as this user. std adds `SECURITY_SQOS_PRESENT` along with it.
#[cfg(windows)]
const SECURITY_IDENTIFICATION: u32 = 1 << 16;
/// Discord's own clients and the third-party ones that host its RPC pipe.
const DISCORD_HOSTS: [&str; 4] = ["discord", "vesktop", "legcord", "webcord"];

#[cfg(windows)]
fn connect_discord_ipc() -> std::io::Result<IpcConnection> {
    use std::os::windows::fs::OpenOptionsExt;
    for id in 0..10 {
        let path = format!(r"\\?\pipe\discord-ipc-{id}");
        let Ok(candidate) = OpenOptions::new()
            .read(true)
            .write(true)
            .security_qos_flags(SECURITY_IDENTIFICATION)
            .open(path)
        else {
            continue;
        };
        // Any program can take the pipe name first: talk only to a Discord client
        // running in this session.
        if pipe_server_is_discord(&candidate) {
            return Ok(IpcConnection::File(candidate));
        }
    }
    Err(std::io::Error::new(
        std::io::ErrorKind::NotFound,
        "discord ipc",
    ))
}

#[cfg(windows)]
fn pipe_server_is_discord(pipe: &std::fs::File) -> bool {
    let handle = HANDLE(pipe.as_raw_handle());
    let (mut pid, mut session) = (0u32, 0u32);
    let known = unsafe {
        GetNamedPipeServerProcessId(handle, &mut pid).is_ok()
            && GetNamedPipeServerSessionId(handle, &mut session).is_ok()
    };
    known
        && session_of(unsafe { GetCurrentProcessId() }) == Some(session)
        && process_exe_name(pid).is_some_and(|exe| is_discord_host(&exe))
}

/// File name of a process's executable, when this user may query it.
#[cfg(windows)]
fn process_exe_name(process_id: u32) -> Option<String> {
    let handle =
        unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, process_id) }.ok()?;
    let mut buffer = [0u16; 1024];
    let mut len = buffer.len() as u32;
    let result = unsafe {
        QueryFullProcessImageNameW(
            handle,
            PROCESS_NAME_WIN32,
            PWSTR(buffer.as_mut_ptr()),
            &mut len,
        )
    };
    close_handle(handle);
    result.ok()?;
    let path = String::from_utf16_lossy(&buffer[..len as usize]);
    Path::new(&path).file_name()?.to_str().map(str::to_string)
}

fn is_discord_host(exe: &str) -> bool {
    let exe = exe.to_ascii_lowercase();
    exe.ends_with(".exe") && DISCORD_HOSTS.iter().any(|host| exe.starts_with(host))
}

// ---------- Helpers ----------

fn clean_label(value: &str) -> Option<String> {
    let cleaned = value
        .chars()
        .filter(|ch| !ch.is_control())
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    if cleaned.is_empty() {
        None
    } else {
        Some(cleaned.chars().take(32).collect())
    }
}

fn clean_url(value: &str) -> Option<String> {
    let value = value.trim();
    if value.starts_with("http://") || value.starts_with("https://") {
        Some(value.to_string())
    } else {
        None
    }
}

fn clean_status_line(line: &str) -> String {
    line.replace(['\r', '\n'], " ").chars().take(512).collect()
}

fn write_status(path: &Path, line: &str) {
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let tmp = path.with_extension("txt.tmp");
    if fs::write(&tmp, clean_status_line(line)).is_ok() {
        let _ = fs::rename(tmp, path);
    }
}

fn clear_status(path: &Path) {
    let _ = fs::remove_file(path);
}

fn normalize_mode(value: &str) -> String {
    match value.trim().to_ascii_lowercase().as_str() {
        "watching" | "tv" => "watching",
        "listening" | "listen" => "listening",
        "competing" | "compete" => "competing",
        _ => "playing",
    }
    .into()
}

fn sanitize_field(raw: Option<&str>, max_len: usize) -> Option<String> {
    let cleaned = raw?
        .chars()
        .filter(|ch| !ch.is_control() && !matches!(*ch as u32, 0x061C | 0x200B..=0x200F | 0x202A..=0x202E | 0x2060..=0x2069 | 0xFEFF))
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    if cleaned.is_empty() {
        None
    } else {
        Some(truncate(cleaned, max_len))
    }
}

fn truncate(value: String, max_len: usize) -> String {
    if value.chars().count() <= max_len {
        return value;
    }
    let mut result = value
        .chars()
        .take(max_len.saturating_sub(3))
        .collect::<String>();
    result.push_str("...");
    result
}

fn presence_key(result: &DetectionResult, settings: &RpcSettings) -> String {
    // Opening a bot updates the activity time; that alone must not trigger a Discord update.
    let mut stable = result.clone();
    stable.last_activity_ms = 0;
    format!(
        "{:?}|{}",
        stable,
        serde_json::to_string(settings).unwrap_or_default()
    )
}

fn modified_ms(path: &Path) -> Option<u64> {
    fs::metadata(path)
        .ok()?
        .modified()
        .ok()?
        .duration_since(UNIX_EPOCH)
        .ok()
        .map(|duration| duration.as_millis() as u64)
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

fn remaining_percent(limit: &LimitSnapshot) -> i64 {
    // A reset that passed since Grok Bot last read the usage means a full allowance.
    if limit
        .resets_at_ms
        .is_some_and(|reset| reset <= now_ms() && limit.observed_at_ms < reset)
    {
        return 100;
    }
    (100.0 - limit.used_percent).max(0.0).round() as i64
}

/// Share of the weekly limit used, as Grok Bot itself shows it.
fn used_percent(limit: &LimitSnapshot) -> i64 {
    100 - remaining_percent(limit)
}

fn parse_env_u64(name: &str, fallback: u64, min: u64) -> u64 {
    std::env::var(name)
        .ok()
        .and_then(|value| value.parse::<u64>().ok())
        .filter(|value| *value >= min)
        .unwrap_or(fallback)
}

fn sleep_polling(stop: &AtomicBool, total_ms: u64) {
    let mut remaining = total_ms;
    while remaining > 0 && !stop.load(Ordering::SeqCst) {
        let chunk = remaining.min(200);
        thread::sleep(Duration::from_millis(chunk));
        remaining -= chunk;
    }
}

fn app_data_dir() -> PathBuf {
    std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
        .join("grokbot-rich-presence")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bot(id: &str, name: &str) -> BotInfo {
        BotInfo {
            id: id.into(),
            name: name.into(),
            shape: "hex".into(),
            color: "green".into(),
            photo: None,
        }
    }

    fn active_result() -> DetectionResult {
        DetectionResult {
            running: true,
            started_at_ms: Some(1_000),
            bot: Some(bot("b-1", "Spotify Pilot")),
            last_activity_ms: 1_000,
            usage: Some(WeeklyUsage {
                limit: Some(LimitSnapshot {
                    used_percent: 34.1,
                    resets_at_ms: Some(u64::MAX / 2),
                    observed_at_ms: 0,
                }),
                plan: Some("Premium".into()),
            }),
            avatar_url: None,
            logo_url: None,
        }
    }

    #[test]
    fn file_names_match_grok_bot_keys() {
        // Names seen in a real sand-client-persistence folder.
        assert_eq!(
            base32(b"sand.client.slice.ui-layout"),
            "onqw4zbomnwgszlooqxhg3djmnss45ljfvwgc6lpov2a"
        );
        assert_eq!(base32(b"f"), "my");
        assert_eq!(base32(b"foobar"), "mzxw6ytboi");
        assert_eq!(uri_component("github|user_01K"), "github%7Cuser_01K");
        assert_eq!(uri_component("a b/é"), "a%20b%2F%C3%A9");
    }

    #[test]
    fn reads_bots_selection_and_usage_from_the_state_folder() {
        let dir = std::env::temp_dir().join(format!(
            "grokbot-rpc-state-{}-{}",
            std::process::id(),
            now_ms()
        ));
        fs::create_dir_all(&dir).unwrap();
        let write = |key: &str, value: Value| {
            let blob = json!({ "schemaVersion": 1, "value": value });
            fs::write(blob_path(&dir, key), blob.to_string()).unwrap();
        };
        let account = "sand.client.slice.account.github%7Cuser_TEST.";
        write(
            "sand.client.slice.client-meta.account-slot",
            json!("github|user_TEST"),
        );
        write(
            &format!("{account}roster.last-roster"),
            json!({"rows": [
                {"id": "b-1", "name": "Spotify  Pilot", "avatarColor": "green", "avatarShape": "Hex",
                 "lastViewedAt": 5_000, "localActivityAt": 4_000, "lastActivityAt": 9_000,
                 "lastEntry": {"text": "private message"}},
                {"id": "b-2", "name": "English Coach", "avatarColor": "red", "lastViewedAt": 6_000,
                 "avatarPhoto": {"kind": "protocol", "key": "330a8d6ba7183dd6"}},
                {"id": "b-4", "name": "Sneaky", "avatarPhoto": {"kind": "file", "key": "../../x"}},
                {"id": "b-3", "name": "Gone", "isRemovedFromSidebar": true},
                {"id": "bad id!", "name": "Broken"},
            ]}),
        );
        write(
            &format!("{account}selection.last-agent"),
            json!({"agentId": "b-2"}),
        );
        write(
            &format!("{account}weekly-usage.cache"),
            json!({"kind": "present", "reading": {"readAtMs": 7_000, "usage": {
                "percentUsed": 34.138, "nextResetMs": 8_000.0,
                "grokPlanLabel": "Grok Bot Plan", "unifiedPlanName": "Premium"}}}),
        );

        let data = read_grok_data(&dir);
        let names: Vec<&str> = data.roster.iter().map(|bot| bot.name.as_str()).collect();
        assert_eq!(names, ["Spotify Pilot", "English Coach", "Sneaky"]);
        let photos: Vec<Option<&str>> =
            data.roster.iter().map(|bot| bot.photo.as_deref()).collect();
        assert_eq!(photos, [None, Some("330a8d6ba7183dd6"), None]);
        let looks: Vec<(&str, &str)> = data
            .roster
            .iter()
            .map(|bot| (bot.shape.as_str(), bot.color.as_str()))
            .collect();
        assert_eq!(
            looks,
            [("hex", "green"), ("blob", "red"), ("blob", "black")]
        );
        assert_eq!(data.selected.as_deref(), Some("b-2"));
        assert!(data.selected_at_ms.is_some());
        // The selection file's own time counts too; a bot working alone does not.
        assert!(data.last_activity_ms >= 6_000);
        let usage = data.usage.as_ref().unwrap();
        assert_eq!(usage.plan.as_deref(), Some("Premium"));
        let limit = usage.limit.as_ref().unwrap();
        assert_eq!(
            (limit.resets_at_ms, limit.observed_at_ms),
            (Some(8_000), 7_000)
        );
        // The reset passed after Grok Bot last read the usage: full allowance.
        assert_eq!(remaining_percent(limit), 100);

        // Follows Grok Bot, a pinned bot wins, a pinned bot that is gone falls back.
        assert_eq!(data.shown_bot("").unwrap().name, "English Coach");
        assert_eq!(data.shown_bot("b-1").unwrap().name, "Spotify Pilot");
        assert_eq!(data.shown_bot("b-3").unwrap().name, "English Coach");
        fs::remove_dir_all(&dir).ok();
        assert!(read_grok_data(&dir).roster.is_empty());
    }

    #[test]
    fn details_show_the_bot_unless_hidden() {
        let result = active_result();
        assert_eq!(
            build_details(&result, "playing", false),
            "Chatting with Spotify Pilot"
        );
        assert_eq!(
            build_details(&result, "watching", false),
            "Watching Spotify Pilot"
        );
        assert_eq!(build_details(&result, "playing", true), "Using Grok Bot");
        let no_bot = DetectionResult {
            bot: None,
            ..active_result()
        };
        assert_eq!(
            build_details(&no_bot, "watching", false),
            "Watching Grok Bot"
        );
    }

    #[test]
    fn state_line_follows_usage_and_plan_options() {
        let defaults = RpcSettings::default();
        let mut shown = active_result();
        filter_usage(&mut shown, &defaults);
        assert_eq!(build_state_line(&shown, &defaults), "week 34% used");
        let with_plan = RpcSettings {
            show_plan: true,
            ..RpcSettings::default()
        };
        let mut shown = active_result();
        filter_usage(&mut shown, &with_plan);
        assert_eq!(
            build_state_line(&shown, &with_plan),
            "week 34% used - Premium"
        );
        let nothing = RpcSettings {
            show_usage: false,
            ..RpcSettings::default()
        };
        let mut shown = active_result();
        filter_usage(&mut shown, &nothing);
        assert_eq!(build_state_line(&shown, &nothing), "Desktop app");
        let activity = build_activity(&shown, &nothing).unwrap();
        assert_eq!(activity["assets"]["large_text"], "Grok Bot");
        // Without uploaded pictures: the asset key, and no small image.
        assert_eq!(activity["assets"]["large_image"], LARGE_IMAGE_KEY);
        assert!(activity["assets"].get("small_image").is_none());
        shown.logo_url = Some("https://iili.io/logo00.png".into());
        shown.avatar_url = Some("https://iili.io/ab12cd.png".into());
        let activity = build_activity(&shown, &nothing).unwrap();
        assert_eq!(
            activity["assets"]["small_image"],
            "https://iili.io/ab12cd.png"
        );
        assert_eq!(activity["assets"]["small_text"], "Spotify Pilot");
        assert_eq!(
            activity["assets"]["large_image"],
            "https://iili.io/logo00.png"
        );
    }

    #[test]
    fn custom_template_fills_tokens_and_drops_empty_ones() {
        let settings = RpcSettings {
            custom_state: "{bot} · {plan} · {week} used".into(),
            ..RpcSettings::default()
        };
        let mut result = active_result();
        filter_usage(&mut result, &settings);
        assert_eq!(
            build_state_line(&result, &settings),
            "Spotify Pilot · 34% used"
        );
        let hidden = RpcSettings {
            hide_bot: true,
            ..settings
        };
        assert_eq!(build_state_line(&result, &hidden), "34% used");
        let blank = RpcSettings {
            custom_state: "{plan}".into(),
            ..RpcSettings::default()
        };
        assert_eq!(build_state_line(&result, &blank), "week 34% used");
    }

    #[test]
    fn elapsed_timer_and_buttons_follow_the_settings() {
        let result = active_result();
        let shown = build_activity(&result, &RpcSettings::default()).unwrap();
        assert!(shown.get("timestamps").is_some());
        // Discord only shows buttons in Watching mode.
        assert!(shown.get("buttons").is_none());
        let settings = RpcSettings {
            show_elapsed: false,
            mode: "watching".into(),
            ..RpcSettings::default()
        };
        let watching = build_activity(&result, &settings).unwrap();
        assert!(watching.get("timestamps").is_none());
        assert_eq!(
            watching["buttons"][0]["url"],
            "https://grok.com/product/bot"
        );
        assert!(build_activity(&DetectionResult::default(), &settings).is_none());
    }

    #[test]
    fn presence_honours_pause_and_idle_timeout() {
        let result = active_result();
        let now = 1_000 + 20 * 60_000;
        assert_eq!(
            presence_state(&result, &RpcSettings::default(), now),
            Presence::Live
        );
        let paused = RpcSettings {
            paused_until_ms: PAUSE_FOREVER,
            ..RpcSettings::default()
        };
        assert_eq!(presence_state(&result, &paused, now), Presence::Paused);
        let expired = RpcSettings {
            paused_until_ms: now - 1,
            ..RpcSettings::default()
        };
        assert_eq!(presence_state(&result, &expired, now), Presence::Live);
        let idle = RpcSettings {
            idle_clear_minutes: 15,
            ..RpcSettings::default()
        };
        assert_eq!(presence_state(&result, &idle, now), Presence::Idle);
        let patient = RpcSettings {
            idle_clear_minutes: 30,
            ..RpcSettings::default()
        };
        assert_eq!(presence_state(&result, &patient, now), Presence::Live);
        assert_eq!(
            presence_state(&DetectionResult::default(), &paused, now),
            Presence::Off
        );
    }

    #[test]
    fn timer_keeps_running_when_another_bot_is_shown() {
        let mut machine = StateMachine::default();
        let first = machine.step(active_result(), 0);
        assert_eq!(first.started_at_ms, Some(1_000));
        let again = machine.step(active_result(), 0);
        assert_eq!(again.started_at_ms, Some(1_000));
        let other = DetectionResult {
            bot: Some(bot("b-2", "English Coach")),
            ..active_result()
        };
        let switched = machine.step(other, 0);
        assert_eq!(switched.bot.unwrap().name, "English Coach");
        assert_eq!(switched.started_at_ms, Some(1_000));
        let closed = machine.step(DetectionResult::default(), 0);
        assert!(!closed.running && closed.started_at_ms.is_none());
    }

    #[test]
    fn status_line_carries_every_field() {
        let mut result = active_result();
        result.bot = Some(bot("b-1", "Pipe | Bot"));
        let line = format_status_line(
            &result,
            DiscordLink::Connected(Some("me")),
            Presence::Paused,
        );
        let fields: Vec<&str> = line.split('|').collect();
        let reset = format!("week={}", u64::MAX / 2);
        assert_eq!(
            fields,
            [
                "Grok Bot: Running",
                "Pipe / Bot",
                "Usage: week 66% left",
                "Discord: Connected (me)",
                "Premium",
                "paused",
                reset.as_str(),
                "1000",
            ]
        );
        let off = format_status_line(
            &DetectionResult::default(),
            DiscordLink::NoApp,
            Presence::Off,
        );
        assert_eq!(off, "Grok Bot: Off|||Discord: No application ID||off||");
    }

    #[test]
    fn only_discord_clients_may_serve_the_pipe() {
        for exe in [
            "Discord.exe",
            "DiscordCanary.exe",
            "DiscordPTB.exe",
            "Vesktop.exe",
        ] {
            assert!(is_discord_host(exe), "{exe}");
        }
        for exe in ["evil.exe", "Grok Bot.exe", "discord", "notdiscord.exe", ""] {
            assert!(!is_discord_host(exe), "{exe}");
        }
    }

    #[test]
    fn avatar_keys_and_urls_are_checked() {
        let mut bot = bot("b-1", "Spotify Pilot");
        assert_eq!(avatar_key(&bot), "v1-hex-green");
        bot.photo = Some("330a8d6b".into());
        assert_eq!(avatar_key(&bot), "photo-330a8d6b");
        assert!(is_avatar_url("https://iili.io/ab12cd.png"));
        for bad in [
            "http://iili.io/ab12cd.png",
            "https://iili.io/a b.png",
            "https://iili.io/../x",
            "<html>error</html>",
        ] {
            assert!(!is_avatar_url(bad), "{bad}");
        }
        // The face is enlarged into a valid PNG.
        if crate::grok_bot_dir().is_some() {
            let png = avatar_png(&BotInfo { photo: None, ..bot }).unwrap();
            assert!(png.starts_with(b"\x89PNG"));
        }
    }

    #[test]
    #[ignore = "Uploads a picture to freeimage.host"]
    fn live_avatar_upload() {
        let png = avatar_png(&bot("b-1", "Spotify Pilot")).unwrap();
        let url = upload_avatar("test-hex-green", &png).expect("upload failed");
        println!("{url}");
    }

    #[test]
    fn activity_time_does_not_change_the_presence_key() {
        let settings = RpcSettings::default();
        let mut result = active_result();
        let before = presence_key(&result, &settings);
        result.last_activity_ms = 99_999;
        assert_eq!(presence_key(&result, &settings), before);
    }

    #[test]
    fn settings_are_normalized() {
        let settings = normalize_settings(RpcSettings {
            bot: "../etc".into(),
            mode: "TV".into(),
            paused_until_ms: u64::MAX,
            buttons: vec![
                RpcButton {
                    label: "  Hi  ".into(),
                    url: "javascript:alert(1)".into(),
                },
                RpcButton {
                    label: "Ok".into(),
                    url: "https://spacexsi.com".into(),
                },
            ],
            ..RpcSettings::default()
        });
        assert_eq!(settings.bot, "");
        assert_eq!(settings.mode, "watching");
        assert_eq!(settings.paused_until_ms, PAUSE_FOREVER);
        assert_eq!(settings.buttons.len(), 1);
        let pinned = normalize_settings(RpcSettings {
            bot: "b68bca06-374d-4d45-b80f-0550cac3c78e".into(),
            ..RpcSettings::default()
        });
        assert_eq!(pinned.bot.len(), 36);
    }

    #[test]
    fn endless_pause_survives_a_javascript_round_trip() {
        let js_u64_max =
            r#"{"mode":"playing","buttons":[],"paused_until_ms":18446744073709552000}"#;
        assert!(serde_json::from_str::<RpcSettings>(js_u64_max).is_err());
        let js_forever = format!(
            r#"{{"mode":"playing","buttons":[],"paused_until_ms":{}}}"#,
            PAUSE_FOREVER as f64
        );
        let settings: RpcSettings = serde_json::from_str(&js_forever).unwrap();
        assert!(settings.is_paused(now_ms()));
    }

    #[test]
    fn older_settings_files_get_defaults_for_new_fields() {
        let settings: RpcSettings = serde_json::from_str(r#"{"mode":"watching"}"#).unwrap();
        assert!(settings.show_elapsed && settings.notify_low && settings.check_updates);
        assert!(settings.show_usage && !settings.hide_bot && settings.bot.is_empty());
        assert_eq!(settings.buttons.len(), 1);
    }

    #[test]
    #[ignore = "Reads the local Grok Bot state"]
    fn live_grok_bot_state() {
        let (roster, selected) = bot_choices();
        let data = persistence_dir().map(|dir| read_grok_data(&dir)).unwrap();
        println!(
            "{} bots, selected {:?}, shown {:?}, usage {:?}, running {}",
            roster.len(),
            selected,
            data.shown_bot("").map(|bot| bot.name),
            data.usage,
            !grok_bot_start_times().is_empty()
        );
        assert!(!roster.is_empty());
    }
}

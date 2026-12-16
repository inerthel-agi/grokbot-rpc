//! Text and numbers shown in the settings window and the tray panel, derived
//! from the daemon's status line and the saved settings.

use crate::{daemon::RpcSettings, monitor::humanize_duration, AppStatus, UsageEntry};
use std::collections::BTreeMap;

const DAY_MS: i64 = 86_400_000;

pub(crate) fn is_active(state: &str) -> bool {
    state == "Grok Bot: Running"
}

pub(crate) fn source_label(state: &str) -> &'static str {
    if is_active(state) {
        "Running"
    } else {
        "Offline"
    }
}

/// The weekly limit; `available` is false while Grok Bot has not reported it yet.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Limit {
    pub(crate) available: bool,
    /// Left, as the status line carries it; the window shows the share used.
    pub(crate) percent: f64,
    pub(crate) resets_at: Option<u64>,
}

impl Limit {
    /// 0 fine, 1 low, 2 critical, 3 unavailable.
    pub(crate) fn level(&self) -> i32 {
        match self.percent {
            _ if !self.available => 3,
            percent if percent <= 10.0 => 2,
            percent if percent <= 25.0 => 1,
            _ => 0,
        }
    }

    /// Share used, as Grok Bot shows it.
    pub(crate) fn used(&self) -> f64 {
        100.0 - self.percent.round()
    }

    pub(crate) fn figure(&self) -> String {
        if self.available {
            format!("{}%", self.used())
        } else {
            "—".into()
        }
    }

    pub(crate) fn caption(&self) -> String {
        if self.available {
            "of weekly limit used".into()
        } else {
            "Weekly limit unavailable".into()
        }
    }

    pub(crate) fn reset_in(&self, now: u64) -> String {
        self.resets_at
            .filter(|reset| *reset > now)
            .map(|reset| format!("Resets in {}", humanize_duration(reset - now)))
            .unwrap_or_default()
    }

    pub(crate) fn view(&self, now: u64) -> LimitView {
        LimitView {
            figure: self.figure(),
            caption: self.caption(),
            percent: (self.used() / 100.0) as f32,
            level: self.level(),
            reset_in: self.reset_in(now),
            reset_date: self
                .resets_at
                .map(|reset| local_date_time(reset, local_offset_ms()))
                .unwrap_or_default(),
        }
    }
}

pub(crate) fn weekly_limit(entries: &[UsageEntry]) -> Option<Limit> {
    let entry = entries
        .iter()
        .find(|entry| entry.label.eq_ignore_ascii_case("week") && entry.percent.is_finite())?;
    Some(Limit {
        available: true,
        percent: entry.percent.clamp(0.0, 100.0),
        resets_at: entry.resets_at_ms,
    })
}

fn drop_dangling_separators(text: &str) -> String {
    let separator = |word: &str| !word.is_empty() && word.chars().all(|ch| "·-|/•—".contains(ch));
    let mut words: Vec<&str> = Vec::new();
    for word in text.split_whitespace() {
        if separator(word) && words.last().is_none_or(|last| separator(last)) {
            continue;
        }
        words.push(word);
    }
    while words.last().is_some_and(|last| separator(last)) {
        words.pop();
    }
    words.join(" ")
}

/// Discord's state line; mirrors daemon.rs `build_state_line` for the live preview.
pub(crate) fn preview_state(status: &AppStatus, settings: &RpcSettings) -> String {
    let week = weekly_limit(&status.usage)
        .filter(|_| settings.show_usage)
        .map(|limit| format!("{}%", limit.used()))
        .unwrap_or_default();
    let plan = if settings.show_plan {
        status.plan.as_str()
    } else {
        ""
    };
    let bot = if settings.hide_bot {
        ""
    } else {
        status.bot.as_str()
    };

    let template = settings.custom_state.trim();
    if !template.is_empty() {
        let mut text = template.to_string();
        for (token, value) in [("{bot}", bot), ("{week}", week.as_str()), ("{plan}", plan)] {
            text = text.replace(token, value);
        }
        let text = drop_dangling_separators(&text);
        if text.chars().count() >= 2 {
            return text.chars().take(128).collect();
        }
    }

    let parts: Vec<String> = [
        if week.is_empty() {
            String::new()
        } else {
            format!("week {week} used")
        },
        plan.to_string(),
    ]
    .into_iter()
    .filter(|part| !part.is_empty())
    .collect();
    if parts.is_empty() {
        "Desktop app".into()
    } else {
        parts.join(" - ")
    }
}

/// Discord's details line; mirrors daemon.rs `build_details`.
fn preview_details(status: &AppStatus, settings: &RpcSettings) -> String {
    let watching = settings.mode == "watching";
    if !is_active(&status.state) {
        return "Grok Bot is not running".into();
    }
    match status.bot.as_str() {
        bot if !bot.is_empty() && !settings.hide_bot && watching => format!("Watching {bot}"),
        bot if !bot.is_empty() && !settings.hide_bot => format!("Chatting with {bot}"),
        _ if watching => "Watching Grok Bot".into(),
        _ => "Using Grok Bot".into(),
    }
}

/// "00:12:07 elapsed", or empty when the timer is hidden.
pub(crate) fn elapsed(status: &AppStatus, settings: &RpcSettings, now: u64) -> String {
    match status.started_at_ms {
        Some(started) if settings.show_elapsed && is_active(&status.state) => {
            let seconds = now.saturating_sub(started) / 1000;
            format!(
                "{:02}:{:02}:{:02} elapsed",
                seconds / 3600,
                seconds / 60 % 60,
                seconds % 60
            )
        }
        _ => String::new(),
    }
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct LimitView {
    pub(crate) figure: String,
    pub(crate) caption: String,
    pub(crate) percent: f32,
    pub(crate) level: i32,
    pub(crate) reset_in: String,
    pub(crate) reset_date: String,
}

/// Everything in the settings window that follows the status line, except the
/// elapsed timer, so the window is only repainted when something changed.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct StatusView {
    pub(crate) active: bool,
    pub(crate) source_label: &'static str,
    pub(crate) plan_label: String,
    pub(crate) has_plan: bool,
    pub(crate) discord_status: String,
    pub(crate) limits: Vec<LimitView>,
    pub(crate) dc_activity: &'static str,
    pub(crate) dc_details: String,
    pub(crate) dc_state: String,
    pub(crate) dc_note: &'static str,
    pub(crate) dc_buttons: Vec<String>,
}

impl StatusView {
    pub(crate) fn new(status: &AppStatus, settings: &RpcSettings, now: u64) -> Self {
        let active = is_active(&status.state);
        let watching = settings.mode == "watching";
        Self {
            active,
            source_label: source_label(&status.state),
            plan_label: status.plan.clone(),
            has_plan: !status.plan.is_empty(),
            discord_status: if status.discord.is_empty() {
                "Not connected".into()
            } else {
                status.discord.clone()
            },
            limits: weekly_limit(&status.usage)
                .iter()
                .map(|limit| limit.view(now))
                .collect(),
            dc_activity: match settings.mode.as_str() {
                "watching" => "WATCHING",
                "listening" => "LISTENING TO",
                "competing" => "COMPETING IN",
                _ => "PLAYING",
            },
            dc_details: preview_details(status, settings),
            dc_state: if active {
                preview_state(status, settings)
            } else {
                "Nothing is shown on Discord right now".into()
            },
            dc_note: match status.presence.as_str() {
                _ if status.discord.ends_with("No application ID") => {
                    "No Discord application ID yet: see “Discord application” in the README."
                }
                _ if !active => "",
                "paused" => "Paused from the tray menu: Discord shows nothing until you resume.",
                "idle" => "Grok Bot is idle, so the presence is cleared for now.",
                _ => "",
            },
            dc_buttons: settings
                .buttons
                .iter()
                .filter(|_| watching)
                .map(|button| button.label.clone())
                .collect(),
        }
    }
}

/// What the tray panel shows (Windows).
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct PanelView {
    /// The bot on Discord, or what Grok Bot is doing when no bot is known.
    pub(crate) bot_line: String,
    pub(crate) pill: &'static str,
    /// 0 off, 1 live, 2 paused or idle.
    pub(crate) pill_kind: i32,
    pub(crate) hero: Option<LimitView>,
    pub(crate) plan: String,
    pub(crate) banner: String,
    pub(crate) banner_level: i32,
    pub(crate) paused: bool,
    pub(crate) pause_label: String,
    pub(crate) hide_bot: bool,
    pub(crate) update: String,
    /// Discord line as text before the user name, the name in bold, and the rest.
    pub(crate) discord: [String; 3],
    /// "", "reconnect" or "resume".
    pub(crate) discord_action: &'static str,
}

pub(crate) fn panel_view(
    status: &AppStatus,
    settings: &RpcSettings,
    update: Option<String>,
    now: u64,
) -> PanelView {
    let active = is_active(&status.state);
    let paused = settings.paused_until_ms > now;
    let resumes = if settings.paused_until_ms >= crate::daemon::PAUSE_FOREVER {
        String::new()
    } else {
        format!(
            "resumes in {}",
            humanize_duration(settings.paused_until_ms.saturating_sub(now))
        )
    };
    let (pill, pill_kind) = match status.presence.as_str() {
        _ if !active => ("Offline", 0),
        _ if paused => ("Paused", 2),
        "idle" => ("Idle", 2),
        _ => ("Live", 1),
    };
    let bot_line = match status.bot.as_str() {
        _ if !active => "Grok Bot is not running".into(),
        "" => "Connected to Grok Bot".into(),
        bot => bot.to_string(),
    };

    let limit = weekly_limit(&status.usage);
    let banner = match &limit {
        Some(limit) if limit.level() == 2 => {
            format!("{}% of your weekly limit used", limit.used())
        }
        Some(limit) if limit.level() == 1 => "Weekly limit is getting low".into(),
        _ => String::new(),
    };

    let user = status
        .discord
        .strip_suffix(')')
        .and_then(|text| text.split_once("Connected ("))
        .map(|(_, user)| user.to_string());
    let after = |text: String| {
        if text.is_empty() {
            text
        } else {
            format!(" · {text}")
        }
    };
    let (discord, discord_action) = match user {
        None if status.discord.ends_with("No application ID") => (
            [
                "No Discord application ID".into(),
                String::new(),
                String::new(),
            ],
            "",
        ),
        None => (
            ["Discord not connected".into(), String::new(), String::new()],
            "reconnect",
        ),
        Some(user) if !active => (
            [
                "Connected as ".into(),
                user,
                " · waiting for Grok Bot".into(),
            ],
            "",
        ),
        Some(user) if paused => (
            ["Hidden from ".into(), user, after(resumes.clone())],
            "resume",
        ),
        Some(user) if status.presence == "idle" => (
            ["Cleared from ".into(), user, " · Grok Bot is idle".into()],
            "",
        ),
        Some(user) => {
            let since = status
                .started_at_ms
                .map(|started| humanize_duration(now.saturating_sub(started)))
                .unwrap_or_default();
            (["Showing on ".into(), user, after(since)], "")
        }
    };

    PanelView {
        bot_line,
        pill,
        pill_kind,
        hero: limit.as_ref().map(|limit| limit.view(now)),
        plan: status.plan.clone(),
        banner_level: limit.as_ref().map_or(0, |limit| limit.level().min(2)),
        banner,
        paused,
        pause_label: if paused {
            format!("Presence paused{}", after(resumes))
        } else {
            "Pause Discord presence".into()
        },
        hide_bot: settings.hide_bot,
        update: update.unwrap_or_default(),
        discord,
        discord_action,
    }
}

/// Local time minus UTC. Read once: a DST change is picked up at the next start.
pub(crate) fn local_offset_ms() -> i64 {
    static OFFSET: std::sync::OnceLock<i64> = std::sync::OnceLock::new();
    *OFFSET.get_or_init(query_offset_minutes) * 60_000
}

#[cfg(windows)]
fn query_offset_minutes() -> i64 {
    use windows::Win32::System::SystemInformation::{GetLocalTime, GetSystemTime};
    let (local, utc) = unsafe { (GetLocalTime(), GetSystemTime()) };
    let minutes = |hour: u16, minute: u16| hour as i64 * 60 + minute as i64;
    let day_shift =
        match (local.wYear, local.wMonth, local.wDay).cmp(&(utc.wYear, utc.wMonth, utc.wDay)) {
            std::cmp::Ordering::Greater => 1440,
            std::cmp::Ordering::Less => -1440,
            std::cmp::Ordering::Equal => 0,
        };
    let offset = minutes(local.wHour, local.wMinute) - minutes(utc.wHour, utc.wMinute) + day_shift;
    // The two clocks are read a moment apart; real offsets are multiples of 15 minutes.
    (offset as f64 / 15.0).round() as i64 * 15
}

/// Days since 1970-01-01 to (month, day); Howard Hinnant's civil-from-days.
fn month_day(days: i64) -> (usize, i64) {
    let z = days + 719_468;
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    (month as usize, doy - (153 * mp + 2) / 5 + 1)
}

fn weekday(days: i64) -> &'static str {
    ["Thu", "Fri", "Sat", "Sun", "Mon", "Tue", "Wed"][days.rem_euclid(7) as usize]
}

/// "21:14" in local time.
pub(crate) fn local_clock(ms: u64, offset_ms: i64) -> String {
    let minutes = (ms as i64 + offset_ms).div_euclid(60_000);
    format!(
        "{:02}:{:02}",
        minutes.div_euclid(60).rem_euclid(24),
        minutes.rem_euclid(60)
    )
}

/// "Sun 29 Nov, 21:11" in local time.
pub(crate) fn local_date_time(ms: u64, offset_ms: i64) -> String {
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let days = (ms as i64 + offset_ms).div_euclid(DAY_MS);
    let (month, day) = month_day(days);
    format!(
        "{} {day} {}, {}",
        weekday(days),
        MONTHS[month - 1],
        local_clock(ms, offset_ms)
    )
}

/// Weekly-limit percentage used on each of the last seven local days, today last.
pub(crate) fn week_days(
    hours: &BTreeMap<u64, f64>,
    now: u64,
    offset_ms: i64,
) -> Vec<(&'static str, f64)> {
    let today = (now as i64 + offset_ms).div_euclid(DAY_MS);
    (today - 6..=today)
        .map(|day| {
            let used = hours
                .iter()
                .filter(|(hour, _)| {
                    (**hour as i64 * 3_600_000 + offset_ms).div_euclid(DAY_MS) == day
                })
                .map(|(_, used)| *used)
                .sum();
            (weekday(day), used)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn status(line: &str) -> AppStatus {
        crate::parse_status_line(line)
    }

    #[test]
    fn weekly_limit_levels_and_captions() {
        let low = status("Grok Bot: Running|Bot|Usage: week 7% left|Discord: x|Premium");
        let limit = weekly_limit(&low.usage).unwrap();
        assert_eq!(limit.figure(), "93%");
        assert_eq!(limit.caption(), "of weekly limit used");
        assert_eq!(limit.level(), 2);
        assert!(weekly_limit(&status("Grok Bot: Running|Bot||Discord: x|").usage).is_none());
    }

    #[test]
    fn preview_follows_the_profile_options() {
        let status = status(
            "Grok Bot: Running|Spotify Pilot|Usage: week 66% left|Discord: Connected (user)|Premium",
        );
        let mut settings = RpcSettings::default();
        assert_eq!(
            preview_details(&status, &settings),
            "Chatting with Spotify Pilot"
        );
        assert_eq!(preview_state(&status, &settings), "week 34% used");
        settings.show_plan = true;
        assert_eq!(preview_state(&status, &settings), "week 34% used - Premium");
        settings.custom_state = "{bot} · {week} used".into();
        assert_eq!(
            preview_state(&status, &settings),
            "Spotify Pilot · 34% used"
        );
        settings.hide_bot = true;
        assert_eq!(preview_state(&status, &settings), "34% used");
        assert_eq!(preview_details(&status, &settings), "Using Grok Bot");
        settings.mode = "watching".into();
        settings.hide_bot = false;
        assert_eq!(
            preview_details(&status, &settings),
            "Watching Spotify Pilot"
        );
        settings.show_usage = false;
        settings.show_plan = false;
        settings.custom_state.clear();
        assert_eq!(preview_state(&status, &settings), "Desktop app");
    }

    #[test]
    fn panel_explains_usage_and_discord() {
        let status = status(
            "Grok Bot: Running|Spotify Pilot|Usage: week 8% left|Discord: Connected (user)|Premium|live|week=7200000|0",
        );
        let mut settings = RpcSettings::default();
        let panel = panel_view(&status, &settings, Some("0.2.0".into()), 3_600_000);
        assert_eq!(panel.bot_line, "Spotify Pilot");
        assert_eq!((panel.pill, panel.pill_kind), ("Live", 1));
        assert_eq!(panel.hero.as_ref().unwrap().figure, "92%");
        assert_eq!(panel.plan, "Premium");
        assert_eq!(panel.banner, "92% of your weekly limit used");
        assert_eq!(panel.banner_level, 2);
        assert_eq!(panel.discord, ["Showing on ", "user", " · 1h 0m"]);
        assert_eq!(panel.discord_action, "");
        assert_eq!(panel.update, "0.2.0");

        settings.paused_until_ms = crate::daemon::PAUSE_FOREVER;
        let paused = panel_view(&status, &settings, None, 3_600_000);
        assert_eq!((paused.pill, paused.pill_kind), ("Paused", 2));
        assert_eq!(paused.pause_label, "Presence paused");
        assert_eq!(paused.discord, ["Hidden from ", "user", ""]);
        assert_eq!(paused.discord_action, "resume");

        let off = panel_view(&crate::parse_status_line(""), &settings, None, 0);
        assert_eq!(
            (off.pill, off.bot_line.as_str()),
            ("Offline", "Grok Bot is not running")
        );
        assert!(off.hero.is_none() && off.banner.is_empty());
        assert_eq!(off.discord_action, "reconnect");

        let no_app = panel_view(
            &crate::parse_status_line("Grok Bot: Off|||Discord: No application ID||off||"),
            &settings,
            None,
            0,
        );
        assert_eq!(no_app.discord[0], "No Discord application ID");
        assert_eq!(no_app.discord_action, "");
    }

    #[test]
    fn local_dates_and_week_days_use_the_offset() {
        // 2026-11-22 22:10:00 UTC is a Sunday; +01:00 keeps the day, +02:00 moves to Monday.
        let ms = 1_795_385_400_000;
        assert_eq!(local_date_time(ms, 3_600_000), "Sun 22 Nov, 23:10");
        assert_eq!(local_date_time(ms, 2 * 3_600_000), "Mon 23 Nov, 00:10");
        assert_eq!(local_clock(ms, -5 * 3_600_000), "17:10");

        let hour = ms / 3_600_000;
        let hours = BTreeMap::from([(hour, 4.0), (hour - 1, 2.0), (hour - 30, 1.0)]);
        let days = week_days(&hours, ms, 3_600_000);
        assert_eq!(days.len(), 7);
        assert_eq!(days[6], ("Sun", 6.0));
        assert_eq!(days[5], ("Sat", 1.0));
        assert_eq!(days[0].0, "Mon");
    }

    #[test]
    fn elapsed_is_formatted() {
        let mut status = status("Grok Bot: Running|Bot|Usage: week 7% left|Discord: x|");
        status.started_at_ms = Some(1_000);
        assert_eq!(
            elapsed(&status, &RpcSettings::default(), 1_000 + 3_727_000),
            "01:02:07 elapsed"
        );
    }
}

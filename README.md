# Grok Bot RPC

Grok Bot RPC shows the bot you use in the Grok Bot desktop app as your Discord Rich Presence. It runs in the Windows notification area and also shows your Grok Bot weekly limit. It is an unofficial tool, not affiliated with SpaceX Super Intelligence (SpaceXSI, formerly xAI).

## Requirements

- Windows 10 or 11 with the Grok Bot desktop app (`Grok Bot.exe`) and the Discord desktop client.
- Source builds: Node.js 22, Rust/Cargo, Visual Studio 2022 Build Tools with MSVC v143, and the Windows SDK. The installer also needs NSIS (`makensis`).
- TODO: Document the minimum supported Rust version.

## Install

Build from source:

```powershell
npm run build
```

The build places the portable executable at `bin/grokbot-rich-presence.exe` and the installer under `src-tauri/target/release/bundle/nsis/`. Without NSIS it builds the executable only.

Run the unit tests:

```powershell
npm test
```

### Discord application

Discord shows the name and the picture of the application that sends the presence. The build uses the application `1582559619710980239` (`DEFAULT_DISCORD_CLIENT_ID` in `src-tauri/src/daemon.rs`). The large image is `assets/icon.png`, uploaded once to freeimage.host like the bot avatars (see [Data sources](#data-sources)). Until that upload succeeds, the app asks Discord for the art asset `grokbot_logo`, which you can add under **Rich Presence > Art Assets** in the [Discord Developer Portal](https://discord.com/developers/applications).

To use another application, set `DISCORD_CLIENT_ID` or change the constant and rebuild. An empty `DISCORD_CLIENT_ID` falls back to the default application.

## Usage

```powershell
.\bin\grokbot-rich-presence.exe
```

The app starts in the system tray. Left-click its icon to open settings. Right-click it to open the tray panel. Launching it again while it runs opens the settings window. To open the settings window at launch:

```powershell
.\bin\grokbot-rich-presence.exe --settings
```

### Discord card

While `Grok Bot.exe` runs, Discord shows:

- **Details**: `Chatting with <bot>`, or `Watching <bot>` in Watching mode. With **Hide bot name**, `Using Grok Bot`.
- **State**: the share of the weekly limit used (`week 35% used`, as Grok Bot shows it) and, if ticked, the plan. With nothing to show: `Desktop app`.
- **Small image**: the bot's avatar, its face or its custom image, unless **Bot avatar** is off or **Hide bot name** is on.
- **Timer**: time since you opened a bot in Grok Bot. It keeps running when you switch bots and restarts when Grok Bot closes.

### Choosing the bot

**Settings > Presence > Bot shown** lists the bots of your Grok Bot account:

- **Follow Grok Bot** shows the bot open in Grok Bot and follows each switch within a second.
- Picking a bot pins it: Discord shows it whatever is open in Grok Bot. If that bot is deleted, the app follows Grok Bot again.
- Each bot shows its Grok Bot face: its shape and colour, with the face taken from the pictures inside the installed Grok Bot (`resources\app.asar`). A bot with a custom image shows that image, read from the copy Grok Bot keeps in `%APPDATA%\Grok Bot\roster-avatars`. A shape Grok Bot has no picture for shows as a dot of the bot's colour.

### Tray panel

- Opened from the hidden-icons flyout (`^`), the panel sits on top of the flyout, at least as wide as it. Opened from an icon on the taskbar, it docks above the taskbar.
- The header shows the bot and a Live, Paused, Idle or Offline pill.
- The usage block shows the share of the weekly limit used, the plan, and the reset time. A warning appears at 75% and at 90% used.
- **Pause Discord presence** hides the activity for 30 minutes, 1 hour, or until you resume it.
- **Hide bot name** replaces the bot with `Using Grok Bot` on Discord.
- **Open Grok Bot** starts the app or brings it forward. Without an install, it opens [grok.com/bot/download](https://grok.com/bot/download). **Settings…** also opens with `Ctrl+,`.
- The bottom line shows the Discord connection, with **Reconnect** or **Resume** when one is needed.
- The tray icon turns grey when Grok Bot is closed and shows a dot when the presence is paused or the limit is low.

### Settings

**Presence** previews the Discord card, picks the bot, the activity type, the details (weekly limit, bot avatar, plan), the elapsed timer, clearing the presence after 15, 30 or 60 idle minutes, and an optional custom status line. The custom line accepts `{bot}`, `{week}` and `{plan}`.

**Usage** shows the weekly limit with its reset time, usage today and over the last 7 days, and a daily chart. The history is stored locally. It also turns on notifications when usage reaches 75% and 90%, or when the limit resets.

**Profile buttons** holds up to two links. The default is **Get Grok Bot** ([grok.com/product/bot](https://grok.com/product/bot)); presets add Grok ([grok.com](https://grok.com)), SpaceXSI ([spacexsi.com](https://spacexsi.com)) or the GitHub repo. Discord shows them only in Watching mode, and other people see them only with Discord Nitro. **General** sets the theme (Dark, OLED, System, Light), the UI style, start at login and the daily update check. The six styles, named after the SpaceXSI fleet, change the colours, the font and the shapes of the settings window and the tray panel: Grok (monochrome, the default), Starlink (navy, borderless cards), Mission Control (green telemetry in a monospace font), Starship (stainless steel, Segoe UI Variable on Windows 11), Mars (rust) and Dragon (ocean teal). OLED keeps each style's accent on pure black. It also reconnects Discord and opens the data folder.

### Data sources

- Detection: a process named `Grok Bot.exe` is running.
- Bots, the bot open in Grok Bot, activity times and the weekly usage come from Grok Bot's local state in `%APPDATA%\Grok Bot\sand-client-persistence`. Each file there holds one JSON value and is named after its key in base32 (for example `selection.last-agent`, `roster.last-roster`, `weekly-usage.cache`).
- Only bot names, avatar colours, ids, view times and usage figures are read. Conversation text in those files is never stored, logged or sent.
- Discord shows a picture only from an asset of its application or from a public link. The app logo, and with **Bot avatar** on each bot avatar, is uploaded once, anonymously, to [freeimage.host](https://freeimage.host) with its guest API key and Windows' `curl.exe`. Anyone with the link can see it. The links are kept in `%LOCALAPPDATA%\grokbot-rich-presence\avatar-urls.json`, so a picture is never sent twice. While the presence is shown, the avatars of the other bots are uploaded too, one at a time, so a bot switch shows its picture at once. Nothing is uploaded while the presence is paused, idle or hidden.
- A custom image is decoded as a PNG and re-encoded at 256 px before upload, so only its pixels leave the machine, never the stored file. A file that is not a PNG, or is larger than 8 MiB, is skipped and the bot's shape is sent instead.
- The other network calls are Discord's local IPC pipe and the optional GitHub release check. The pipe is opened at identification level, so its server cannot act as you, and only a Discord client running in your Windows session is accepted: `Discord*.exe`, `Vesktop.exe`, `Legcord.exe` or `WebCord.exe`.

## Configuration

The settings window saves every option above in `%LOCALAPPDATA%\grokbot-rich-presence\settings.json`. The theme and the UI style are stored next to it in `theme.txt` and `style.txt`.

| Variable or flag | Type | Default | Effect |
| --- | --- | --- | --- |
| `--settings` | flag | off | Opens the settings window at launch. |
| `DISCORD_CLIENT_ID` | string | `1582559619710980239` | Discord application ID. |
| `SCAN_INTERVAL_MS` | integer, milliseconds | `1000` | Detection interval; minimum `1000`. |
| `IDLE_GRACE_MS` | integer, milliseconds | `10000` | Delay before clearing the activity after Grok Bot exits. |

## Limitations

- Windows only.
- Grok Bot's local state format is not documented. A Grok Bot update can change it; the presence then falls back to `Using Grok Bot`.
- Grok Bot keeps running in the background when its window is closed. The presence stays until the app quits, unless **Clear when idle** is set.
- "Idle" uses the times Grok Bot records when you open or write to a bot. Bots that work on their own do not count as activity.
- The model behind each bot is not stored locally, so it is not shown.
- Avatars are flat: Grok Bot's 3D shading is not reproduced.
- A custom image shows only once Grok Bot has downloaded its copy. Until then, the bot shows its shape. Grok Bot RPC never downloads it itself, since that needs your Grok Bot session.
- The Grok CLI (`grok.exe`) is not detected.
- The bot shown cannot be chosen from the tray panel, only from the settings window.
- Other Discord clients that host the RPC pipe under another program name are not connected to.

## License

MIT. See [LICENSE](LICENSE).

The interface embeds the [Geist](https://github.com/vercel/geist-font) font under the SIL Open Font License 1.1; see [`src-tauri/ui/fonts/OFL.txt`](src-tauri/ui/fonts/OFL.txt).

The interface uses [Slint](https://slint.dev) under the Slint Royalty-free Desktop, Mobile, and Web Applications License 2.0. This badge is the attribution that license requires:

[![Made with Slint](https://raw.githubusercontent.com/slint-ui/slint/master/logo/MadeWithSlint-logo-whitebg.png)](https://slint.dev)

Grok and Grok Bot are trademarks of SpaceX Super Intelligence (SpaceXSI, formerly xAI). The app icon comes from the Grok Bot app and identifies the app it reports on.

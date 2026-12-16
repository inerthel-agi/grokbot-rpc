# Changelog

## 0.1.0 (2026-12-16)

First version, built on the Codex RPC interface (Rust, Slint, Windows tray).

- Discord Rich Presence while `Grok Bot.exe` runs: `Chatting with <bot>`, the share of the weekly limit used, and a timer that keeps running across bot switches.
- Bot choice in Settings > Presence: follow the bot open in Grok Bot, or pin one bot of the account. Each bot shows its Grok Bot face (shape, colour and eyes), drawn from the installed app's pictures, or its custom image from Grok Bot's local copy.
- The bot's avatar as Discord's small image, uploaded once to freeimage.host so Discord can load it (Bot avatar option, on by default). The avatars of all bots are uploaded ahead, one at a time, so a bot switch shows its picture at once.
- Six UI styles from Claude RPC's style system, redrawn in the SpaceXSI universe: Grok, Starlink, Mission Control, Starship, Mars and Dragon (Settings > General), each with dark and light palettes and its own font and shapes, on top of the Dark, OLED, System and Light themes.
- Security: custom avatars are decoded and re-encoded before upload, never sent as stored; the Discord pipe is opened at identification level and only a Discord client of the same Windows session is accepted; only a `Grok Bot.exe` in your own session turns the presence on.
- Hide bot name, pause, clear when idle, custom status line with `{bot}`, `{week}` and `{plan}`.
- Usage page with the weekly limit, reset time, 7-day history and low-limit notifications.
- Compact tray panel with the bot, the weekly limit, pause and Open Grok Bot (download page when Grok Bot is not installed). Opened from the hidden-icons flyout, it sits on top of the flyout.
- Links follow the SpaceXSI rename (formerly xAI): default button Get Grok Bot (`grok.com/product/bot`), presets Grok (`grok.com`) and SpaceXSI (`spacexsi.com`).

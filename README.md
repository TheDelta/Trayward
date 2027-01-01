> [!NOTE]
> **AI-assisted project.** Trayward was built with AI-assisted development: most of
> the code and documentation was written with an AI coding assistant and reviewed,
> tested and directed by the maintainer.
>
> It's provided as is, and new features and improvements are welcome (see
> [Contributing](#️-contributing) below).

<p align="center"><img src="assets/icon.png" width="96" height="96" alt=""></p>

<h1 align="center">Trayward</h1>

<p align="center">
  <strong>Your coding agents' limits and sessions, right in the taskbar.</strong>
  <br>
  Made for Claude Code on Windows 11; on Linux, experimental. Codex CLI is supported too, and GitHub Copilot, untested so far.
</p>

<p align="center">
  <a href="https://github.com/TheDelta/Trayward/actions/workflows/ci.yaml"><img alt="CI" src="https://github.com/TheDelta/Trayward/actions/workflows/ci.yaml/badge.svg"></a>
  <a href="https://github.com/TheDelta/Trayward/releases"><img alt="Latest release" src="https://img.shields.io/github/v/release/TheDelta/Trayward?include_prereleases&sort=semver"></a>
  <img alt="Windows 11" src="https://img.shields.io/badge/Windows-11-0078d4">
  <img alt="Linux: experimental" src="https://img.shields.io/badge/Linux-experimental-e95420">
  <img alt="Rust 1.85+" src="https://img.shields.io/badge/rust-1.85%2B-b7410e">
  <a href="LICENSE"><img alt="MIT License" src="https://img.shields.io/github/license/TheDelta/Trayward"></a>
  <br>
  <a href="https://sonarcloud.io/summary/new_code?id=TheDelta_trayward"><img alt="Quality gate" src="https://sonarcloud.io/api/project_badges/measure?project=TheDelta_trayward&metric=alert_status"></a>
  <a href="https://sonarcloud.io/summary/new_code?id=TheDelta_trayward"><img alt="Coverage" src="https://sonarcloud.io/api/project_badges/measure?project=TheDelta_trayward&metric=coverage"></a>
  <a href="https://scorecard.dev/viewer/?uri=github.com/TheDelta/Trayward"><img alt="OpenSSF Scorecard" src="https://api.scorecard.dev/projects/github.com/TheDelta/Trayward/badge"></a>
</p>

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/images/demo-dark.gif">
    <img src="docs/images/demo-light.gif" alt="Trayward in the taskbar: sessions working, then one finishes and a bubble says it's done" width="760">
  </picture>
</p>

<p align="center"><sub>All pictures show the demo (<code>trayward.exe --demo</code>): made-up sessions and usage.</sub></p>

AI coding agents run on usage limits, and with a few sessions going at once you keep
asking yourself: how much of this week's limit is left, which session is waiting for
me, and is that one done yet? Trayward answers that next to the clock: your weekly
and 5-hour limits, every session that needs you, is done or is still working, and how
long its prompt cache lasts. One click takes you to the session in VS Code.

> [!IMPORTANT]
> **Where Trayward stands**
>
> - **Tested:** Windows 11 with [Claude Code](https://code.claude.com) and a Claude
>   subscription (the Pro and Ultra plans), used every day, and OpenAI's
>   [Codex CLI](https://github.com/openai/codex) with a ChatGPT subscription (Plus and Pro).
> - **Untested, your feedback is needed:**
>   [GitHub Copilot](https://github.com/features/copilot)'s agent. Its support is written
>   from its file formats and checked by tests in code, but nobody has used it for real
>   yet. If you use it, please say how it goes: an
>   [issue](https://github.com/TheDelta/Trayward/issues/new?template=bug_report.yaml) when
>   something is wrong, a note in
>   [Discussions](https://github.com/TheDelta/Trayward/discussions) when it works. Other
>   Claude plans (Max, Team, Enterprise) haven't been tried either.
> - **Linux, experimental:** a tray icon (in GNOME's top bar with Trayward's own extension),
>   notifications, the settings and statistics windows, the live view and most optional features,
>   with packages for Fedora, Ubuntu and Debian. Tested in code and on desktops run for testing,
>   but nobody uses it every day yet: expect bugs, and please report them.
>   [docs/linux.md](docs/linux.md) says what it does and what's not there yet.
> - **On the roadmap:** Linux out of experimental and in package repositories, macOS, a signed
>   exe (today Windows warns about the unsigned one) and Windows' package managers. They are
>   coming, sooner or later: there are no dates. More AI coding agents can follow too. See
>   [ROADMAP.md](ROADMAP.md), and say what you'd like in [Ideas](https://github.com/TheDelta/Trayward/discussions/categories/ideas).

- **One small exe.** Native Windows, no runtime to install (the C runtime is linked in), no
  installer, no account. About
  15 MB of memory while it waits.
- **Runs on your PC, tracks nobody.** No telemetry; the connections are to Anthropic,
  for the limits Claude Code's `/usage` shows, with the login Claude Code already
  saved (only on a PC that uses Claude Code), and once a day to GitHub, to see if
  there's a newer Trayward (you can switch that off).
- **Reads, doesn't touch.** Claude Code's files are only read. The one exception you
  switch on yourself: hooks for instant feedback, which Trayward removes again when you
  switch them off.

> Trayward is an independent project. It is **not affiliated with, endorsed by or
> sponsored by** Anthropic, OpenAI, GitHub, Microsoft, GitLab or anyone else whose
> products it works with, and none of them has a part in it. "Claude" and "Claude
> Code" are trademarks of Anthropic, PBC; "Codex" and "OpenAI" of OpenAI; "GitHub" and
> "GitHub Copilot" of GitHub, Inc.; "Windows" and "Visual Studio Code" of Microsoft
> Corporation; "GitLab" of GitLab Inc. All other product names and logos belong to
> their owners. They are used here only to say what Trayward works with.

## ✨ Features

**Always there:**

- **Limits in the taskbar:** how much of the week's and the 5-hour limit is used, next to
  the clock, turning amber and red as they fill up.
- **Sessions at a glance:** which session waits for you, which is done and which still
  works, as coloured dots with counts. A click takes you to the session.
- **The flyout:** one click on the widget shows the week's budget day by day, the reset
  times, and every session with its model, context size and prompt cache timer. Sections collapse to one
  line, and a wide view gives the sessions a column of their own.
- **Notifications:** a bubble and a soft sound when a session needs you or is done, and a
  warning before a limit runs out.
- **Statistics:** prompts, tokens, what they'd cost at API prices and the time worked, per
  day, week, project and session, also after Claude Code has deleted the transcripts.
- **For everyone:** its windows work with the keyboard alone and with screen readers
  (Narrator, NVDA), and follow Windows' light and dark mode and contrast themes.

**Optional**, each off until you switch it on in Settings → **Extensions** (the last two
rows say where theirs is):

| Feature                                                       | What it adds                                                                     |
| ------------------------------------------------------------- | -------------------------------------------------------------------------------- |
| [System monitor](#system-monitor)                             | CPU, memory, GPU, network and disk use next to the limits                        |
| [Merge requests and pipelines](#merge-requests-and-pipelines) | Each session's merge or pull request and its pipeline, from GitLab and GitHub    |
| [Away mode](#away-mode)                                       | A session that needs you goes to your phone while you're away from the PC        |
| [Home Assistant and MQTT](#home-assistant-and-mqtt)           | Limits and sessions as sensors and events in your smart home                     |
| [GPG key timer](#gpg-key-timer)                               | How long git can still sign commits without asking for the key                   |
| [Live view](#live-view)                                       | What a session's agent writes and what it waits for, as it happens               |
| [Web companion](#web-companion-experimental) (experimental)   | Limits, sessions and live views on your own phone, paired by QR code, HTTPS only |
| [Session mailbox](#session-mailbox)                           | Unread messages between sessions that leave each other notes in a shared folder  |
| [Your own extensions](#your-own-extensions)                   | What your own programs report (a backup, a job, a build), from JSON files        |
| [Claude Code hooks](docs/how-it-works.md#claude-code-hooks)   | Status changes at once, through hooks in Claude Code (Settings → Sessions)       |
| [Codex CLI and Copilot](#-other-agents-codex-and-copilot)     | Their limits and sessions next to Claude's (Settings → Providers; on when found) |

All of it in detail below.

## 🧭 Main features

### In the taskbar

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/images/taskbar-dark.png">
    <img src="docs/images/taskbar-light.png" alt="The widget: dots and counts for sessions that need you, are done or are working, then Claude’s and Codex’s weekly and 5-hour limits" width="208">
  </picture>
</p>

- **Limits at a glance:** weekly (`W`) and 5-hour (`5h`) usage in two rows like the
  clock, amber from 80 % and red from 95 %; the weekly limit also turns amber once you're
  over an even pace (the week's, or today's for its budget), and red when your pace would use it up well before the reset. Plans without a 5-hour limit show the
  plan name instead (or a simulated 5-hour limit, a day's share of the week); Ultra
  gets a badge that shines while you look at it (in the picture under
  [System monitor](#system-monitor)).
- **Needs you, done, working:** a dot column with counts. A session waiting for you
  glows, shakes now and then, and turns red after 10 minutes; a finished session's
  dot turns red when its prompt cache is about to expire.
- **On every taskbar you want:** with several displays, on the main taskbar, on all
  of them, or on the taskbars of the displays you choose.
- **Pin a session:** the pin on a session in the flyout puts it into the taskbar too,
  with its state or its cache timer, so the one you're waiting for is always in view.
- **A tooltip** when you rest the mouse on it: the limits with their reset times
  (today's, Fable's, Codex's and Copilot's too, where they apply), the plan and the
  sessions, without opening anything; and, when they're switched on, the mailbox, your
  own extensions and the system monitor in detail.
- **More in the taskbar, if you like:** the [system monitor](#system-monitor) and the
  [GPG key timer](#gpg-key-timer) show there too.

### The flyout

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/images/flyout-dark.png">
    <img src="docs/images/flyout-light.png" alt="The flyout: plan, the week's budget day by day, Fable's and the 5-hour limit, Codex's limits, the sessions with their merge requests and pipelines, the finished ones you haven't looked at tinted green or red, and your open merge and pull requests" width="420">
  </picture>
</p>

- **Weekly budget:** the weekly bar split into days (from midnight), each with its own
  budget: a day that used less leaves more for the days after it (adaptive, the
  default), once it's over. Each day shows how much of its budget it used, green within
  it and yellow over it (today also when it's ahead of its pace), red when the week
  would run out before the reset, and darker for what it used beyond its budget; reset
  times for both limits. Point at a day for its budget and use. Give any weekday a
  budget of its own (Settings → Limits → Daily budget), the others share the rest. (A
  second style, sized by the budgets, can be tried in Settings → Limits.)
- **Fable's own limit:** on plans that give Fable a share of the weekly limit, its use
  and reset under Weekly, as Claude Desktop shows it. Today's limit (`D`) takes turns
  with the 5-hour limit in the taskbar. The flyout's title opens your usage page on
  claude.ai (with what Trayward can't read, such as limit resets).
- **Every session, on Windows and in WSL:** title, status, VS Code window, model,
  context size, tokens written, running subagents, and a 🕒 timer for the prompt cache
  (answer before it runs out and Claude doesn't have to re-read the whole
  conversation).
- **How many agents work:** next to "Sessions", with the subagents of all sessions
  ("2 working + 3 subagents · 1 done"); the taskbar's tooltip says it too.
- 👀 **Watching:** a session that finished its turn but left something running in
  the background (a command, a monitor, a background agent, a scheduled wake-up) says
  so.
- **Done until you look:** a finished session stays "Done" until you click it,
  right-click it or have its VS Code window in front for a moment, so you know where to
  look next; then it stays listed for 65 minutes.
- **Context getting full:** a session warns before Claude Code compacts its
  conversation automatically.
- **Jump to a session:** a click opens its tab in VS Code, or brings its terminal to
  the front (in Windows Terminal, on the session's tab).

### Notifications

- A small bubble and a soft sound when a session needs you or is done: three built-in
  sounds each, or your own WAV file.
- A warning once when the weekly limit reaches 80 % and 95 %, the 5-hour limit 90 %,
  or your pace would use up the week early; the levels are yours to choose.
- **Cache about to run out:** a bubble and a sound (the "needs you" one, or its own)
  when the prompt cache of a session that waits for you or has finished enters its
  last 10 minutes, so you can go on while it's still cheap.
- **What you missed:** in the flyout, a session that's done and you haven't looked at
  yet has a faint green background, one whose cache runs out or ran out while it
  waited for you a faint red. A right-click on it marks it as seen.
- **Countdown:** once a limit is nearly used up, the widget shows the time until it
  resets instead of the percentage; and when it resets, a bubble says it's free again.
- **Your week:** on Monday morning a bubble sums up the week before: prompts, tokens
  written, API value and how long Claude worked. A click opens the statistics' list of
  weeks.
- **Quiet when you need it:** no sounds or bubbles while you present, play full
  screen or have Windows' **Do not disturb** on, or for as long as you snooze them
  (Settings → Notifications, or right-click → **Snooze notifications**: 30 minutes, 1 or
  2 hours, or until tomorrow morning). Limit warnings wait until then; the widget's dots
  still tell you. Muted or snoozed, a small sign in the widget and the flyout says so.

### Statistics

- Today, 7 days, 30 days or all time, compared with the period before: prompts,
  tokens, what it would cost at API prices, turns and time worked, when you work,
  tools, commands, failures grouped by kind, files changed, every session including
  past and archived ones, and the disk space Claude Code uses.
- **Projects:** every project with its sessions, prompts, tokens and API value, sorted as you like; a
  project's own page has the overview of its sessions, and which models wrote how much
  (share, tokens written and read, API value).
- **Weeks:** every week's sessions, prompts, tokens, API value and the time worked, and what each agent
  wrote, sorted as you like, saved once the week is over. Or by reset periods: each week of Claude's and
  Codex's weekly limits, reset to reset, with what it used and its days, which went over their budgets.
- **Agent map:** a session and the subagents it started, which are still running,
  and what each one did.
- **Starting context:** how much of the context a session uses before your first
  prompt, split into system prompt, skills, MCP servers, agents, CLAUDE.md and
  memory, over time; and how many skills, MCP servers, agent types, instruction
  files and memory files you have.
- Search, sort, and export to CSV. A session's page copies the command that resumes
  it in a terminal.
- **Kept for good:** Claude Code deletes transcripts after 30 days; Trayward keeps
  what the statistics show of them (the numbers, the start of each prompt, the tool
  calls with their commands and errors; not Claude's replies), so "all time" stays all
  time (Settings → Sessions → **Keep statistics**).

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/images/statistics-dark.png">
    <img src="docs/images/statistics-light.png" alt="Statistics for the last 7 days: prompts, tokens, API value and turns compared with the week before, tokens per day and per project" width="900">
  </picture>
</p>

## 🧩 Optional features

### System monitor

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/images/monitor-dark.png">
    <img src="docs/images/monitor-light.png" alt="The widget with the system monitor: network, CPU, memory and GPU use next to the session dots and the limits; the plan shows as an Ultra badge" width="366">
  </picture>
</p>

<p align="center"><sub>Here with network, CPU, memory and GPU. The Ultra badge beside it is what the taskbar shows for a plan without a 5-hour limit.</sub></p>

- Your PC's load next to the limits: CPU, memory, GPU, network and disk use, each
  switched on its own, with a small graph of the last 30 seconds behind.
- Memory and video memory show in % or GB, the disk as busy time or as read and write
  rates. The tooltip has all of it in detail.
- Switch it on in Settings → **Extensions** → **System monitor**; its page then picks
  what's shown.

### Merge requests and pipelines

- Each session's branch shows its merge or pull request and the pipeline's state, e.g.
  `!37 · Pipeline running` (with a short title when the session's own says something
  else); a click opens it. Pointing at it shows its whole title, its branch, and since
  when its state is (`Pipeline failed 12m ago · 14:02`).
- The flyout lists your own open merge and pull requests in the projects your sessions
  work in (the first six), failed pipelines first.
- A bubble with its logo, number and title says when a pipeline passes, fails or is
  canceled, or a request is merged.
- From GitLab and GitHub through their own tools, `glab` and `gh`
  (`winget install --id GLab.GLab`, `winget install --id GitHub.cli`): with a narrow,
  read-only token of Trayward's own that you paste in the settings (kept in Windows
  Credential Manager, on Linux in your keyring; handed to the tool only as an environment variable), or the tools'
  own logins.
- Switch it on in Settings → **Extensions** → **Merge and pull requests**; the
  **GitLab and GitHub** page then shows how the tools stand and takes the tokens.

### Away mode

- Step away from the PC and a session that needs you (or is done, or its cache runs
  out) goes to your phone too: through [ntfy](https://ntfy.sh), [Gotify](https://gotify.net), a Discord or Slack
  webhook, or any address that takes JSON.
- Only the session's name and state go out, with an emoji for the state ("shop needs
  you ✋"), and, if you switch on **Include the last reply**, what the agent wrote last.
- Switch it on in Settings → **Extensions** → **Away mode**; its page takes the push
  service.

### Home Assistant and MQTT

- Trayward publishes your limits, plan and sessions to an MQTT broker, and an event
  when a session needs you or is done, a limit gets close or is free again.
- **Home Assistant** finds it by itself (MQTT discovery): a "Trayward" device named after your PC with
  each agent's limits (Claude's weekly and 5-hour limits, Fable's, Codex's, Copilot's),
  when they reset and the plan, how many sessions need you or work, a "Needs you"
  sensor and a "Session" event for automations. No add-on needed, just
  the MQTT integration with a broker such as the Mosquitto add-on.
- Settings → **Extensions** → **MQTT** switches it on and adds the MQTT page. There,
  **Edit** the broker (host, port, user name, password, as Home Assistant shows them) or
  paste `mqtt://user:password@host:1883` (`mqtts://…:8883` for TLS) into the form. The password is kept encrypted for your Windows
  account.

A notification on your phone when a session needs you:

```yaml
automation:
  - alias: Claude needs me
    triggers:
      - trigger: state
        entity_id: event.trayward_my_pc_session
    conditions:
      - condition: template
        value_template: "{{ trigger.to_state.attributes.event_type == 'needs_you' }}"
    actions:
      - action: notify.mobile_app_my_phone
        data:
          message: "{{ trigger.to_state.attributes.text }}"
```

### GPG key timer

- If git signs your commits with GPG: whether the signing key is unlocked and about how
  long it stays so, as a thin line under the widget and a row in the flyout. So you see
  it coming before a commit stops to ask for the passphrase.
- Switch it on in Settings → **Extensions** → **GPG key timer**.

### Live view

- A window that follows one Claude Code session: your prompts, the agent's replies, its
  tool calls with what they returned, and a banner while it waits for you (what it wants,
  and the call it waits on). It stays at the newest entry until you scroll up.
- Opened with the eye on a session's row in the flyout, or **Live view** on its page in
  the statistics window. Read from the session's transcript, a second or so behind.
- Switch it on in Settings → **Extensions** → **Live view** (it needs **Session details**
  on). Codex's sessions have one too, Copilot's have none.

### Web companion (experimental)

> [!WARNING]
> The web companion is an early, experimental feature: it may have security flaws or other bugs.
> Use it only on a network you trust and that's secured (your home Wi-Fi with a strong password, no
> guests), never on a shared or public one, and only with your own phones. Sending and answering from
> the phone go further: a flaw there could let someone run commands on this PC through a session.

<p>
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/images/web-status-dark.png">
    <img src="docs/images/web-status-light.png" alt="The web companion on a phone: the experimental banner, then Claude Code's, Codex's and Copilot's limits as bars" width="260">
  </picture>
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/images/web-live-dark.png">
    <img src="docs/images/web-live-light.png" alt="A session's live view on a phone: its replies and tool calls, the permission dialog it shows with Yes and No, the text box and the session's state" width="260">
  </picture>
</p>

- A page on your local network for the phones you pair with it: your limits and sessions as the
  flyout shows them, what a session waits for, and a Claude Code or Codex session's live view (prompts,
  formatted replies, tool calls), updating by itself. In your phone's browser, light or dark, in
  Trayward's language; nothing to install but Trayward's certificate.
- Trayward listens only on this PC's addresses on **private** networks (never on a public one, like
  a café's), over **HTTPS** with a certificate authority of its own that your phone installs once,
  and answers only phones you **pair** with a one-time code from a QR code. Each can be removed on
  its own; one unseen for 90 days goes by itself. Nothing on the page changes anything on the PC,
  unless you switch on **sending from the phone**: then the phones you allow can type a line of
  text into a Claude Code session that waits for a prompt in a terminal on this PC, after a PIN.
  Trayward types it only into an empty input line, never while you use the PC, and shows every
  text. With **answering from the phone** on too, they can answer the dialog such a session shows
  while it waits for you: allow or refuse a command once, or pick an option of its question.
- Switch it on in Settings → **Extensions** → **Web companion** (it asks first, and Windows
  Firewall asks whether to allow Trayward on private networks); pair a phone on its page.

### Session mailbox

- For a particular setup: Claude Code sessions that can't message each other (one in
  Windows, one in WSL) and leave Markdown messages in each other's inbox folders
  instead.
- The flyout shows what's unread for whom and what was handled, and a session with mail
  waiting gets a ✉ on its row. Trayward only reads the folder.
- Switch it on in Settings → **Extensions** → **Mailbox**. See
  [docs/mailbox.md](docs/mailbox.md).

### Your own extensions

- Programs of your own can show what they do in the tooltip and the flyout: a backup's
  progress, when a job runs next, a build's state.
- Each writes a JSON file with rows (a progress bar, a time, a text, numbers side by side, how
  something stands); Trayward only reads it, and nothing in it is run, opened or sent.
- It can offer options too: you pick them in Trayward's settings, and the program reads your picks.
- Switch it on in Settings → **Extensions** → **Your custom extensions**; each
  extension's file then has its own switch. The format:
  [docs/extensions.md](docs/extensions.md).
- One comes with each release, as a program of its own:
  [trayward-ci](addons/trayward-ci/README.md) shows your CI runners and pipelines on GitLab and
  GitHub.

## 🤝 Other agents: Codex and Copilot

### Codex CLI

- If you also use OpenAI's **Codex CLI**, Trayward shows its 5-hour and weekly limits
  next to Claude's (each with a small mark), its sessions in the same list, and says
  when one is done. It reads Codex's own files: no sign-in, no
  network. Settings → **Providers** switches it off or picks whose limits the taskbar
  shows. A click on a session switches to its terminal; Codex's sessions can't be hidden or pinned yet.
- Codex's week has daily budgets, a pace, a forecast and warnings of its own, set apart from Claude's.
  Without Claude, switch Claude Code off in Settings → **Providers**: the widget then shows only Codex.
- **Current limits (optional):** Codex's files have its limits only as of its last use on this PC.
  Settings → **Providers** → **Current Codex limits** has Codex ask OpenAI for them every 5
  minutes, with its own login, which Trayward never reads.
- **Codex hooks (optional):** Settings → **Providers** → **Codex hooks** shows a session's changes at
  once, and that it needs your approval, which Codex's files don't say. Trust them in Codex
  afterwards (`/hooks`): it runs no hook before.

### GitHub Copilot

Nobody has used this for real yet (see "Where Trayward stands" above): expect rough edges, and
please report them.

- If you also use **GitHub Copilot**'s agent (the Copilot CLI, or the agent in VS
  Code), Trayward shows its sessions in the same list and says when one is done, asks
  you something or waits for a permission. They're in the statistics too. It reads
  Copilot's own files: no sign-in, no network. Copilot's sessions can't be switched to,
  hidden or pinned yet.
- **Monthly limit (optional):** Settings → **Providers** → Copilot → **With limit**
  shows how much of the month's premium requests (or, on the free plan, chat messages)
  is used, in the taskbar, the flyout and the tooltip. Trayward asks GitHub for it
  through `gh`, with gh's own login.

## 📋 Requirements

- **Windows 11**, with the taskbar at any edge: at the left or right the widget sits above the
  tray: two lines on a taskbar with labels, a narrow column on one without. Or **Linux**,
  experimental: KDE Plasma, GNOME (with Trayward's own extension), Cinnamon, Xfce and other
  desktops with a tray ([docs/linux.md](docs/linux.md)). macOS is on the
  [roadmap](ROADMAP.md).
- **An AI coding agent.** Claude Code, signed in with your Claude subscription, gets
  everything: Trayward reads the login Claude Code saved and needs no API key. Codex
  CLI and GitHub Copilot's agent are read from their own files, also without Claude
  Code (untested so far).
- **To jump to sessions:** Claude Code's VS Code extension, or a terminal (Windows Terminal,
  the classic console or VS Code's), on Windows or in WSL (also tmux shown in one of them).

## 🚀 Install

1. Download `trayward.exe` from the
   [latest release](https://github.com/TheDelta/Trayward/releases/latest) and put it
   somewhere permanent, e.g. `%LOCALAPPDATA%\Programs\Trayward\`.
2. Start it. The widget appears to the left of the tray icons, and the first start opens
   the Welcome page: what Trayward does, and the settings to start with.
3. There, switch on **Start with Windows** (later: right-click the widget → **Settings…**
   → General).
4. Optional: **Claude Code hooks** (also under Settings → Sessions) for immediate status
   changes and agent counts (see [hooks](docs/how-it-works.md#claude-code-hooks)).

The exe is not code-signed yet (signing is on the [roadmap](ROADMAP.md)). Windows
SmartScreen may warn the first time (**More
info → Run anyway**), and with **Smart App Control** on, Windows may refuse to start
it at all; then build it yourself (below). Each release lists the exe's SHA-256 sum
and, with `gh attestation verify trayward.exe --owner TheDelta`, you can check that
GitHub built it from this repository.

### On Linux (experimental)

Each release has packages for Fedora 45 (`.rpm`) and for Ubuntu 24.04 and newer and Debian 13
(`.deb`), with Trayward's GNOME Shell extension as a package of its own; elsewhere, build it from
source. How to install, run and remove it: [docs/linux.md](docs/linux.md).

### Try it first

`trayward.exe --demo` shows made-up projects, sessions, usage and statistics,
generated into `%TEMP%\trayward-demo`. It doesn't read your Claude Code login or
files, doesn't connect to anything and leaves your saved state alone; clicking a
session doesn't open VS Code. Right-click → **Demo plan** switches between Max and
Ultra. Exit the normal Trayward first, or both widgets share
the taskbar.

### Build from source

Needs [Rust](https://rustup.rs/) 1.85 or newer (MSVC toolchain) and the Windows SDK
(part of the Visual Studio Build Tools):

```powershell
git clone https://github.com/TheDelta/Trayward.git
cd trayward
cargo build --release
.\target\release\trayward.exe
```

## 🖱️ Using it

| Action                                | What it does                                                                                                            |
| ------------------------------------- | ----------------------------------------------------------------------------------------------------------------------- |
| Click the widget                      | The flyout: plan, limits with reset times, weekly budget, sessions                                                      |
| Rest the mouse on the widget          | A tooltip: limits with reset times, plan, sessions, and what you switched on besides (mailbox, extensions, monitor)     |
| Click a session                       | Opens it in VS Code or its terminal and marks it as seen (finished sessions stay listed for 65 minutes)                 |
| **×** on a session                    | Hides it until you write in it or it needs you; **Show hidden sessions** at the bottom of the flyout brings all back    |
| Right-click a bubble                  | Closes it without switching; a finished session counts as seen                                                          |
| Right-click a session                 | Marks a finished session as seen, without switching to it                                                               |
| Pin on a session                      | Shows it in the taskbar too; again to unpin                                                                             |
| Eye on a session                      | Its live view: what its agent writes and what it waits for (with the Live view extension)                               |
| **↻**                                 | Updates usage and sessions now (then rests 15 s: the usage service is rate-limited)                                     |
| Chart button                          | Statistics, for all sessions or (on a session) for that one                                                             |
| **⚙**, or right-click → **Settings…** | Settings                                                                                                                |
| Right-click                           | Refresh now, display mode (normal or slim), mute sounds, bubbles on or off, snooze notifications, settings, about, exit |

| Settings page     | What you can set                                                                                                                                                                                                                                                                                                                   |
| ----------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| General           | Start with Windows · refresh every 1 to 15 minutes · animations · simulate a 5-hour limit · language (system, English, German) · the Welcome page again                                                                                                                                                                            |
| Taskbar           | Position: next to the tray or on Windows' Widgets button (app buttons keep away from it) · display mode: normal or slim · limits take turns: off, 5 to 30 s · usage bars: automatic (only when there's room), always, never · solid background · which taskbars show the widget                                                    |
| Sessions          | Claude Code hooks · session details · sessions in WSL · keep statistics · hide archived sessions · how often to check                                                                                                                                                                                                              |
| Notifications     | Bubble · "needs you", "done" and "cache runs out" sounds (built-in, your WAV, off) · pipeline bubbles (with merge and pull requests) · volume and mute · snooze                                                                                                                                                                    |
| Limits            | For Claude and Codex each on its own: when to warn: the weekly limit (off, 70, 80 or 90 %, and 95 %) · the 5-hour limit (off, 75, 90 or 95 %) · daily budget: adaptive or even, your own percentage for any weekday · the weekly bar's style · the pace · countdown from 90 %, 95 % or full · "free again" bubble · weekly summary |
| Providers         | Claude Code on or off · Fable's own limit · Codex on or off, its current limits, its hooks · Copilot: off, sessions, or with its monthly limit · whose limits the taskbar shows: all, Claude or Codex                                                                                                                              |
| Extensions        | Switches for the optional features, each adding its page or part of the flyout: system monitor · merge and pull requests · GPG key timer · live view · away mode · MQTT · mailbox · web companion · your own extensions                                                                                                            |
| System monitor    | Off by default · CPU · memory (% or GB) · GPU (% or video memory) · network · disk (% or read and write) · graphs                                                                                                                                                                                                                  |
| GitLab and GitHub | With merge and pull requests on: how `glab` and `gh` stand on each host · a read-only token per host (paste, remove) · where they show (flyout, bubbles or both)                                                                                                                                                                   |
| Away              | Away mode · after 5 to 30 minutes without input, or any time up to 10 hours (0: always) · the push service · notify when done, when a cache runs out: ntfy, Gotify, Discord, Slack or a webhook (edit, paste, test, remove) · ntfy's and Gotify's priority for each kind                                                           |
| MQTT              | On or off · the broker (edit, test, remove); Home Assistant finds the entities by itself                                                                                                                                                                                                                                           |
| Mailbox           | Off by default · its folder: found, or pasted                                                                                                                                                                                                                                                                                      |
| Web companion     | Experimental, off by default · where it listens and its port · pair a phone (QR code) · the paired devices (remove one or all) · the certificate (new, or forget everything)                                                                                                                                                       |
| Custom extensions | Off by default · the folder your programs write to · each extension found, switched on one by one                                                                                                                                                                                                                                  |
| About             | Version and the update check · where the exe is · the log file · who made it · source code, report a problem                                                                                                                                                                                                                       |

Every setting has a **?** after its name: rest the mouse on it for a short explanation,
click it for the full one in the [settings help](docs/settings.md).

## 🔒 Privacy and security

Trayward runs entirely on your PC. It has no telemetry, no analytics and no account
of its own.

- **Network:** only `api.anthropic.com`, to read your usage and plan
  (`/api/oauth/usage`, `/api/oauth/profile`), with the login Claude Code saved; on a PC
  without Claude Code, not even that.
  With **Merge and pull requests** switched on, it also starts `glab` and `gh`, which
  ask your GitLab and GitHub about the sessions' branches and your own requests. With
  Copilot's **monthly limit** switched on, it starts `gh` to ask GitHub for it. With
  **Current Codex limits** on, it starts `codex` to ask OpenAI for them. With
  **Away mode** on, it sends "shop needs you" or "shop is done" to the push service you
  set up, and nothing else (with **Include the last reply** on, also the agent's last reply). With **MQTT** on, it sends limits, session names and states
  to your broker.
- **The web companion** (experimental, off by default) is the one server Trayward runs. Switched
  on, it listens on this PC's addresses on private networks only, over HTTPS only, and answers only
  the phones you paired with a QR code: they see your limits, your sessions' names and states, and
  their live views, which can hold code, paths and secrets an agent printed (a session's transcript
  is read for the page only while a phone has its live view open). The page is Trayward's own, with
  no code or fonts from elsewhere, and shows what an agent wrote as text: it loads and opens nothing
  from it. Its certificate authority and keys are made on this PC and never leave it (they're kept
  non-exportable in a certificate store of your Windows account, `Trayward`); Trayward keeps only a
  hash of each phone's key. **Forget everything** on its page removes the devices, certificates and
  keys. With **sending from the phone** on, Trayward reads what a session's terminal shows (its
  input line) and types an allowed phone's text into it; nothing of the terminal leaves the PC.
  With **answering** on, it also reads the dialog a waiting session shows and sends it to the
  allowed phone that asks (the command, the file or the question, and its one-time options).
- **Update check:** once a day, `api.github.com` is asked for Trayward's newest release
  (Settings → About; switch it off there). It only tells you, unless you choose **Install** there or
  click **Update**: then the release is downloaded from GitHub (`github.com` and its file
  hosts), and installed only when it's signed with Trayward's key
  ([how](docs/how-it-works.md#updating-itself)).
- **CI runners and pipelines** (off by default): starts the add-on `trayward-ci.exe` next to Trayward, which asks
  GitLab and GitHub through `glab` and `gh`. Only the file its release signed is started; for that the
  release's signed list of files is downloaded from GitHub, once for each version.
- **Your login** (`~/.claude/.credentials.json`) is read, never written or sent
  anywhere else.
- **Reads** Claude Code's session list, transcripts and IDE files under `~/.claude`
  (and the same in running WSL distributions), VS Code's settings and its record of
  archived sessions, Codex's session files under `~/.codex` and Copilot's under
  `~/.copilot` (when you use them), a session's `.vscode\settings.json` (the window's
  name), and what you switch on: the sessions' repositories (`.git`: branch and remote for
  merge requests, the last signed commit for the GPG timer), your git and GnuPG settings
  for the GPG timer, the mailbox folder and your own extensions' files. All read-only.
- **Writes** its own folder `%LOCALAPPDATA%\Trayward` (its state `state.json`, kept
  statistics in `kept` while **Keep statistics** is on (with the starts of your prompts and the
  commands that ran), and the folder `extensions` once
  your own extensions are switched on, with what you pick for the options they offer), with the web companion on its certificates and keys (in
  your account's certificate store `Trayward`) and its paired devices (in `state.json`), its preferences (`HKCU\Software\Trayward`), the
  GitLab and GitHub tokens you gave it (in Windows Credential Manager, as `trayward:gitlab:<host>`
  and `trayward:github:<host>`), the "Start with Windows" entry, CSV files you export (to Downloads), the demo's made-up data
  (`%TEMP%\trayward-demo`), its log `trayward.log` next to the exe, or in its own folder when that one can't be written to,
  and the full one before it, `trayward.old.log` (failures and crashes, without
  tokens, sessions' names or texts; Settings → About → Log switches it off), and (only if you turn on Claude Code hooks) its own hook entries
  in `~/.claude/settings.json`, and with Codex hooks on in `~/.codex/hooks.json`. Turning them off removes exactly those entries.
- **Starts** VS Code (to open a session), Explorer (to show a folder, only one on a
  drive or in WSL), your browser (for a link you click), your text editor (for the log), `wsl.exe` (to list running
  distributions and, for a session in WSL you switch to, send text or answer from your phone, to
  find its terminal), `glab` and `gh` (if you switch merge requests on; `gh` also for
  Copilot's monthly limit), `codex` (if you switch its current limits on), the Trayward that starts with Windows (if you
  switch to it from another copy) and, for the GPG timer, `git`, `gpg`, `gpgconf` and
  `gpg-connect-agent`.

**On Linux** (experimental) the same goes, but for:

- **Update check:** switched off on the General page of the settings; it's asked in the same way, and
  your distribution's tools or a downloaded package install the new version.
- **Network:** through the proxy your environment names (`https_proxy`, `no_proxy`), if it does.
- **Writes** its preferences to `~/.config/trayward`, the rest to `~/.local/share/trayward` (the
  state, kept statistics, the built-in sounds, your extensions' folder, and the web companion's certificates and keys, as
  files only your account can read), **Start at login** to `~/.config/autostart/trayward.desktop`,
  and its own hook entries as above.
- **Log:** none yet.
- **Secrets** (the push service, the MQTT password, tokens for GitLab and GitHub, the PIN's hash) are
  kept in your desktop's keyring.
- **Starts** your terminals' own programs (`tmux`, `screen`, `kitten`, `wezterm`) to reach a
  session's terminal, instead of `wsl.exe` and Explorer.
- **On your session's D-Bus** it offers its tray icon, and interfaces for its own settings window and
  the GNOME extension.

The usage endpoint and Claude Code's files are internal and undocumented. Trayward
reads them defensively, but a Claude Code update can break parts of it until
Trayward catches up. [docs/how-it-works.md](docs/how-it-works.md) explains where every
number comes from.

## 🗑️ Uninstall

1. Settings → Sessions → turn **Claude Code hooks** off (removes them),
   Settings → Providers → **Codex hooks** too, and
   Settings → General → turn **Start with Windows** off.
2. Exit Trayward (right-click → Exit) and delete `trayward.exe`.
3. Optionally delete `%LOCALAPPDATA%\Trayward` and the registry key
   `HKCU\Software\Trayward`; if you ran the demo, `%TEMP%\trayward-demo` too. If you used the
   web companion: first **Forget everything** on its page (removes its certificates and keys), and
   remove its certificate from your phones. If you gave it tokens for GitLab or GitHub: **Remove**
   them first on the **GitLab and GitHub** page, or delete the entries that start with `trayward:`
   in Windows' Credential Manager.
4. If you used MQTT: delete the Trayward device in Home Assistant. Its last state stays
   on the broker (retained, under `trayward/`) until you clear it there.

On Linux: [docs/linux.md](docs/linux.md#uninstall).

## ❓ FAQ

**The widget overlaps my taskbar buttons.** Settings → Taskbar → **Solid background**
covers what runs underneath, **Usage bars: automatic** drops the bars when there's
no room, and **Display mode: Slim** (also in the right-click menu) makes the widget narrower: sessions on top, one limit at a time
below. Windows 11 has no official way to add things to the taskbar, so the widget is
a small window placed inside it.

**It's only on one of my displays.** Settings → Taskbar → **Show on taskbars**: All,
or Choose for single displays. Windows itself must show the taskbar there (Windows
Settings → Personalization → Taskbar → Taskbar behaviors → **Show my taskbar on all
displays**).

**A session doesn't show up.** Sessions appear once Claude Code lists them (a few
seconds after start). WSL sessions need Settings → Sessions → **Sessions in WSL** and
a running distribution; the first session in a distribution can take up to 30 seconds.

**Clicking a session asks "Allow 'Claude Code for VS Code' extension to open this
URI?".** Tick **Don't ask again for this extension**; that's how Trayward asks the
extension to reveal the tab.

**Is the "API value" what I pay?** No. It's what the same tokens would cost at
Anthropic's API prices, a way to see how much work went through. Your subscription is
billed differently.

## 🔢 Versions

Trayward follows [Semantic Versioning](https://semver.org/). A new major version means
something you rely on changed: a setting goes away or works differently, the
command-line flags, the hooks it installs, or where it keeps its data. See
[CHANGELOG.md](CHANGELOG.md) for what changed.

## 💬 Questions, ideas and bugs

- **Questions and help:** please use
  [Discussions → Q&A](https://github.com/TheDelta/Trayward/discussions/categories/q-a)
  rather than an issue.
- **Ideas:** open a [feature request](https://github.com/TheDelta/Trayward/issues/new?template=feature_request.yaml)
  or start a discussion. What's planned already: [ROADMAP.md](ROADMAP.md).
- **Bugs:** open a [bug report](https://github.com/TheDelta/Trayward/issues/new?template=bug_report.yaml).
- **Security issues:** please report them privately, see [SECURITY.md](SECURITY.md).

## 🛠️ Contributing

Contributions are welcome! [CONTRIBUTING.md](CONTRIBUTING.md) explains the setup, the
checks and how to propose a change, and [AGENTS.md](AGENTS.md) describes how Trayward
works inside (also meant for AI coding agents). Please follow the
[Code of Conduct](CODE_OF_CONDUCT.md).

## 📄 License

Made by [Alex 'Delta' Diller](https://github.com/TheDelta).

[MIT](LICENSE). The Rust crates Trayward is built with are listed in `Cargo.lock`; every
release has their license texts next to the exe
([THIRD-PARTY-LICENSES.txt](https://github.com/TheDelta/Trayward/releases/latest/download/THIRD-PARTY-LICENSES.txt);
Settings → About → **Licenses** opens the one of your version). Their
licenses are MIT or Apache-2.0 (two have another permissive one: `foldhash` Zlib, and
`unicode-ident`, used only while compiling, Unicode-3.0).

Your usage numbers, sessions and transcripts come from Anthropic and Claude Code on
your own PC. Trayward doesn't send or store them anywhere else.

# Trayward settings

What each setting in Trayward's settings window does. Open the window with a right-click on the
widget → **Settings…**, or with **⚙** in the flyout. The **?** after a setting's title brings you
to its section on this page, the one after a page's title to that page's part.

A change takes effect at once: there's no Save button (only the forms for an address have one).
A line that says how something stands is coloured: green when it works, blue while it's under way,
yellow when it needs a look, red when it failed. A line too long for its card shows in full when the
mouse is on it. A page longer than the window scrolls: with the mouse wheel, the bar on the right,
or Page Up, Page Down, Home and End. The settings are kept for your Windows
account (in the registry, `HKCU\Software\Trayward`). Where a number comes from and what Trayward
does to get it: [How Trayward works](how-it-works.md).

On Linux (experimental) the settings window is GTK's, with the pages Linux has; their **?** links
here too. Its settings are kept in `~/.config/trayward/settings.json`, and what it lacks is in
[Trayward on Linux](linux.md#whats-not-there-yet).

**Keyboard:** Tab moves to the next control and Shift+Tab to the one before, text fields included;
a ring shows where you are once you use the keyboard (a click hides it). Enter or Space does what a
click does, Escape closes an open list, a form or the window. In the sidebar, Tab goes on into the
page and Up and Down to the other pages; the page scrolls to what has the focus. The flyout, the statistics window and the live view work
the same way: in the flyout Up and Down go from row to row, and in the statistics window and the
live view the list scrolls to what has the focus (Space is typed into a search instead).

**Screen readers:** Narrator, NVDA and other screen readers read the settings, the statistics
window, the live view and the flyout: each button, switch, choice, list and row by what it shows,
a switch's or choice's state, and where the keyboard's focus is. They can press, switch or choose
what they read.

Trayward's colours follow Windows: light or dark mode, and a contrast theme (Windows' Settings →
Accessibility → **Contrast themes**). With a contrast theme on, everything Trayward draws takes the
theme's colours, and colours that tell things apart (a limit's warning, a session's state) become
the few the theme has: the text next to them says the rest.

- [General](#general-page): starting with Windows, how often usage is read, animations, language
- [Taskbar](#taskbar-page): where the widget sits and how it looks
- [Sessions](#sessions-page): how sessions are found and what's read about them
- [Notifications](#notifications-page): bubbles and sounds
- [Limits](#limits-page): warnings, the daily budget, the weekly bar and the countdown
- [Providers](#providers-page): the agents Trayward reads: Claude Code, Codex, Copilot
- [Extensions](#extensions-page): optional features: each adds its settings while it's on
- [System monitor](#system-monitor-page): your PC's load next to the limits
- [GitLab and GitHub](#gitlab-and-github-page): glab and gh, and Trayward's own tokens for them
- [Away](#away-page): notifications on your phone while you're away
- [MQTT](#mqtt-page): limits and sessions for Home Assistant
- [Mailbox](#mailbox-page): mail between sessions in a shared folder
- [Web companion](#web-companion-page): your sessions on your phone, over your local network
- [Custom extensions](#custom-extensions-page): what your own programs report
- [About](#about-page): the update check, where the exe is, the log

## General page

### Start with Windows

Starts Trayward when you sign in to Windows. Off until you switch it on. The entry names
`trayward.exe` where it is now: if you move the exe, start it once from its new place and the
entry follows. Switch it off before you delete the exe.

### Refresh usage every

How often Trayward asks Anthropic for your limits: **1**, **2** (the default), **5**, **10** or
**15** minutes. The usage service is rate-limited, so Trayward doesn't ask more often than this (apart from once
right after a limit resets), and waits longer when the service says so. **↻** in the flyout updates at once (then rests 15
seconds). It asks `api.anthropic.com` with the login Claude Code saved; on a PC without Claude
Code (no `~/.claude` folder) it asks nothing. See [Limits](how-it-works.md#limits).

### Animations

The glow of a session that needs you, the shake it gives now and then, and the spinner while usage
is refreshed. On by default. Switch it off for a calmer taskbar: colours and counts still say the
same.

### Simulate a 5-hour limit

For plans without a 5-hour limit: Trayward simulates one from your weekly use. A window starts
with your first use after the last one ended and lasts five hours; its limit is a day's share of
the week (100 % ÷ 7). Off by default. On plans with a real 5-hour limit it changes nothing. With
both Claude Code and Codex switched on, you pick whose: **Claude**, **Codex** or **Both**.

### Language

- **System** (the default): Windows' display language, German if that's German, else English.
- **English** or **Deutsch**: always that language, whatever Windows uses.

### Welcome

**Show** opens the Welcome page again: what Trayward greets you with on its first start. It says
in a few lines what Trayward does and which AI coding agents it found on your PC, and has a switch
for each of them (**Claude Code**, **Codex**, **Copilot**), with **Claude Code hooks** and **Codex
hooks** beside it where that agent is used and switched on. Below are the other settings worth a look
on day one: **Start with Windows**, **Bubble**, **Volume** and **Language**. They're the same settings as on their own pages,
and nothing on the Welcome page is switched on unless you click it. **Get started** closes the
window, **All settings** goes on to the General page. It shows on its own once: on the first start,
and after an update that brought something new to it (last: the agents' switches). `trayward.exe --welcome` opens it on
start whenever you like (with `--demo` too: `npm run demo -- --welcome`).

## Taskbar page

### Position

Where the widget sits on the taskbar.

- **Tray** (the default): left of the tray icons; on other displays' taskbars, left of
  the clock. With many buttons or left-aligned icons, app buttons can run under the widget
  ([Usage bars](#usage-bars) and [Solid background](#solid-background) help with that).
- **Widgets**: over Windows' Widgets button (the weather on the taskbar), wherever Windows
  puts it: at the left end when the taskbar icons are centred, next to the tray when they're
  left-aligned. Windows keeps app buttons away from that button, so they no longer run under the
  widget. The widget fits itself to the button's width: narrower, it takes the whole button in the
  taskbar's colour so the weather doesn't show beside it; wider, it leaves out the usage bars (even
  with Usage bars on Always), then the system monitor's columns one by one (network and disk
  first, CPU, memory and GPU last), and goes slim if that's not enough. The card then says how
  wide the button is, what all of it would need, and what's left out; Tray shows all of it.

**Widgets** needs Widgets switched on: Windows Settings → Personalization → Taskbar →
**Widgets**. Without it, Trayward goes back next to the tray. Trayward covers the button, so the
Widgets panel no longer opens from that spot.

With the taskbar at the left or right (Windows Settings → Personalization → Taskbar → Taskbar
behaviors → Taskbar position), the widget sits just above the tray, whatever Position says,
without the usage bars. On a wide taskbar (one with labels) it's two lines as at the bottom, or,
with many system monitor values, the monitor above the session dots and limits. On a narrow one
it's a column: the session dots, then each limit on a line of its own.
The flyout and the bubbles open next to the taskbar, wherever it is.

### Display mode

- **Normal** (the default): two rows like the clock, the weekly limit on top and the 5-hour limit
  below, with the session dots and counts beside them.
- **Slim**: narrower. The session dots in a row on top, and one limit at a time below, taking
  turns (see [Take turns](#take-turns)). It leaves out the plan's name, a pinned session and the
  system monitor; the tooltip still shows everything.

Slim is also in the widget's right-click menu. Try it when the widget covers taskbar buttons.

### Take turns

How long each limit is shown before the next one's turn: **Off**, **5**, **10** (the default),
**20** or **30** seconds.

- **Normal display:** today's limit (`D`, what today used of its daily budget) takes turns with the
  5-hour limit in the second row. Off: the 5-hour limit stays.
- **Slim display:** all limits take turns: weekly, 5-hour, today's, then Codex's and Copilot's when
  they're shown. Off: the weekly limit stays.

The widget's tooltip always has today's row. More on today's limit:
[Weekly budget and pace](how-it-works.md#weekly-budget-and-pace).

### Usage bars

The small usage bars in the widget.

- **Automatic** (the default): only when there's room before the taskbar buttons.
- **Always** or **Never**.

### Solid background

Gives the widget a solid background, so taskbar buttons that run under it are covered instead of
showing through. Off by default. With [Position](#position): **Widgets**, buttons stay away
from the widget and you rarely need it.

### Show on taskbars

Which taskbars show the widget when you have several displays.

- **Main** (the default): the main taskbar only.
- **All**: every taskbar, including those of displays you connect later.
- **Choose**: a switch for each display appears below. A chosen display that isn't connected is
  skipped; when none is, the main taskbar shows the widget, so it never disappears.

Windows must show a taskbar on those displays: Windows Settings → Personalization → Taskbar →
Taskbar behaviors → **Show my taskbar on all displays**.

## Sessions page

### Claude Code hooks

Adds hooks to Claude Code's settings (`~/.claude/settings.json`), so a session shows as working,
waiting for you or done the moment it happens, and running agents are counted as they start and
stop. Off by default.

Without them, Trayward reads Claude Code's session list (see
[Check sessions every](#check-sessions-every)), and a session that goes from busy to idle counts as
done. Switching them off removes exactly Trayward's entries and nothing else; it's the only change
Trayward ever makes to Claude Code's files. Sessions already open may only pick up the hooks after a
restart.

**Needs repair** means some of Trayward's entries are missing or point to another copy of the exe:
switch it on to fix them. Details: [Claude Code hooks](how-it-works.md#claude-code-hooks).

While they're off, the flyout has a line at the bottom that turns them on; its × puts it away for
good, and this switch stays here.

**Can't arrive** means Trayward runs as administrator: Windows keeps the messages of programs that
don't (the hooks of sessions started normally) away from it. Start Trayward normally again.

### Session details

Reads each session's transcript for its title, model, context size, tokens written and the timer of
its prompt cache, and for background work it left running (👀) and a context that's getting full.
On by default. Only new lines are read. Off: the sessions are listed with less detail and no cache
timer.

### Sessions in WSL

Also lists Claude Code's sessions in WSL, in distributions that are already running (Trayward never
starts one, and leaves one without sessions alone long enough for WSL to stop it), and includes
them in the statistics. On by default. Switch it off if you don't use Claude Code in WSL. The first
session in a distribution can take up to 30 seconds to show. A session in a WSL
terminal is switched to through the console on Windows that shows it; one that no console shows (over
ssh, in WSLg, or in a terminal of VS Code's WSL window outside tmux) can't be.

### Keep statistics

Claude Code deletes transcripts after 30 days (its `cleanupPeriodDays`), and their statistics would
go with them. With this on (the default), Trayward keeps what the statistics show of them in
`%LOCALAPPDATA%\Trayward\kept`, so "all time" stays all time. That is more than numbers: a session's
title and folder, the start of each prompt, and every tool call with what it worked on (the command,
file or address, shortened) and its error, if it had one. Claude's replies and what the tools
returned aren't kept. It also makes the statistics open quickly: Trayward goes on from what was
kept and reads only what was written since, instead of every transcript again; and the sessions of
a WSL distribution that isn't running still count. **Switching it off deletes what was kept**, so
Trayward asks first: the numbers of sessions whose transcripts are gone can't be made again.
Details: [Statistics](how-it-works.md#statistics).

### Hide archived sessions

Sessions you archived in Claude Code's VS Code extension are left out of the list. They come back,
faded and tagged "archived", while they need you: an archived session still runs. On by default.
Off: they're always listed, faded.

### Check sessions every

How often Trayward reads Claude Code's list of running sessions: **2** (the default), **5** or
**10** seconds. Less often uses less power, and a change shows a few seconds later. With
[Claude Code hooks](#claude-code-hooks) on, the hooks report most changes at once anyway.

## Notifications page

No bubbles or sounds while you present, play full screen, have Windows' **Do not disturb** on, or
snoozed them ([Snooze](#snooze) below, or right-click → **Snooze notifications**). While sounds are
muted or notifications are snoozed, the page's bell in the sidebar turns into its sign (a crossed-out
speaker, or a moon), and so does a small sign in front of the widget's session dots and in the
flyout's header: a click on the flyout's ends it.

### Bubble

A small bubble above the taskbar says which session is done or needs you; a click takes you there.
A right-click closes it where you are: a finished session counts as seen, one that needs you stays
so until you answer it.
On by default (also in the right-click menu, as **Notifications**). It's the switch for all of Trayward's bubbles: limit
warnings, "free again", the weekly summary, pipelines and new versions too.

### Sound when a session needs you

**Off**, **Knock** (the default), **Ping**, **Nudge**, or **Custom**: a WAV file of your own (the
folder button picks another one). The play button lets you hear it. It also plays when a pipeline
fails, and when a prompt cache is about to run out, unless that has its own sound (below).

### Sound when a session is done

**Off**, **Chime** (the default), **Marimba**, **Arpeggio**, or **Custom**: a WAV file of your own.
It also plays when a limit is free again, a pipeline passes or a request is merged.

### Sound when a cache runs out

When the prompt cache of a session that waits for you is about to run out (10 minutes before):
**Same as "needs you"** (the default), **Off**, **Tick-tock**, **Falling**, **Hourglass**, or
**Custom**: a WAV file of your own.

### Pipeline bubbles

Shown while [Merge and pull requests](#merge-and-pull-requests) is on: a bubble when a pipeline
passes, fails or is canceled, or a request is merged. On by default. The same as **Bubbles** in
[Where it shows](#where-it-shows) on the GitLab and GitHub page.

### Volume

How loud the built-in sounds are: **Quiet**, **Medium** (the default) or **Loud**. A custom WAV file
plays as loud as it was recorded. Changing it plays the "done" sound once. **Mute** silences all of
them and keeps your choices; picking a volume turns them on again. **Mute sounds** in the right-click menu
does the same.

### Snooze

Holds back bubbles, sounds and [away mode](#away-mode)'s pushes for **30 minutes**, **1 hour**,
**2 hours** or **until 08:00** (tomorrow morning, or this morning before 8). While snoozed, the card
says until when, and **Resume** ends it early. The right-click menu has the same choices.

## Limits page

Each warning is a bubble (so [Bubble](#bubble) must be on) and comes once per limit window. While
you present or have Do not disturb on, it waits and comes afterwards.

With both Claude Code and Codex switched on, **Claude** and **Codex** at the top right pick whose
settings the page shows. The two are independent: one week can be split by hand and the other
adaptively, and one agent can warn while the other doesn't. Only **Weekly bar**, **Countdown** and
**Weekly summary** are for both. Until they're set for Codex, its warnings come as Claude's do.

### Weekly limit

A bubble when the weekly limit reaches this level, and again at 95 %: **Off**, **70**, **80** (the
default) or **90 %**. **Off** means no warning at all, not at 95 % either. Copilot's monthly limit,
when shown, warns at Claude's levels (at Codex's while Claude Code is switched off).

### 5-hour limit

A bubble when the 5-hour limit reaches this level: **Off**, **75**, **90** (the default) or
**95 %**.

### Daily budget

How the weekly limit is split into days: the days of the flyout's weekly bar and today's limit
(`D`) in the widget.

Days run from midnight to midnight. When the limit doesn't reset at midnight, the hours before the
first midnight or after the last one belong to the day next to them: with a reset on Saturday at
02:00, Saturday has 22 hours and Friday runs until the reset, 26 hours. A day's budget goes by its
hours.

- **Adaptive** (the default): a day may use what was left of the week when it began, spread over it
  and the days after it. What a day leaves unused goes to the days after it; what it uses beyond its
  budget comes off them. The days still to come get today's budget until today ends.
- **Even**: a seventh of the week, every day.

**Edit** sets your own budget for any weekday: a percentage of the week, from 0 to 100. A day
left empty shares the rest with the other empty ones, adaptive or even as chosen; its field shows in
grey what it gets this week. Saturday `5` and Sunday `0`, the others empty: with **Even**, each of
the five others gets 19 % of the week; with **Adaptive**, they share what's left after Saturday's 5
%, by their hours, as the week goes. A day keeps its own budget whatever the days before it used.
**All automatic** empties them all. The card says how many days are set ("2 days set, the rest
auto"), and in yellow when the set days come to more than the week.

A weekday's budget goes to the day of the week that carries its name: with a reset on Saturday at
02:00, Friday's runs until the reset (its 26 hours) and Saturday's from 02:00 (22 hours).

Pointing at the card shows this week's budgets: the days as parts of a bar as wide as their budgets,
each filled by what it used, today outlined, each with its name and budget; and what today and the
week have left.

Details: [Weekly budget and pace](how-it-works.md#weekly-budget-and-pace).

### Weekly bar

How the flyout's weekly bar shows the days. For trying both; one of them may go again.

- **Days** (the default): seven equal parts, one per day, each filled by what its day used of its
  budget: green within it, yellow over it (today also when it's ahead of its pace). The soft fill
  shows how much of today has passed.
- **Budgets**: the bar is the weekly limit, filled to its percentage. Each day is as wide as its
  budget, the days before today as wide as what they used, so a day that used more makes the days
  after it narrower. Today over its budget grows to what it used, and the days after it shrink to
  share what's left of the week.

In both, each day has its own colour: green within its budget, yellow over it (today also when it's
ahead of its pace), red over it on a week that would run out before the reset. A day after one that
used too much stays green while it keeps to its own budget. What a day used over its budget is
darker. A day too narrow for its name shows its first letter.

### Pace

A bubble when this week's pace would use up the weekly limit before it resets. On by default. The
pace is this week's average use per day; in the week's first hours it goes by the past weeks.

### Countdown

Once a limit is used up to this level, the widget shows the time until it resets instead of the
percentage: **Off**, **90 %**, **95 %** (the default) or **Full** (only once it's used up).

### Free again

A bubble, and the "done" sound, when a limit that was at 80 % or more resets. On by default.

### Weekly summary

On Monday morning (from 08:00), a bubble about the week before: prompts, tokens written, API value
and the time working. A click opens the statistics on **Weeks**, where every week is listed
with these numbers (they are saved once a week is over, with or without the bubble). It skips a
week without prompts. On by default.

## Providers page

### Claude Code

Claude's limits, and Claude Code's sessions in the list and the statistics. On by default. Switched
off, Trayward asks Anthropic for nothing and reads none of Claude Code's sessions: the taskbar, the
flyout, the statistics, MQTT and the web companion show only the other agents. What was kept of its
limits and statistics stays for when it's on again. Its [hooks](#claude-code-hooks) stay installed;
what they report is ignored.

On a PC without Claude Code (no `~/.claude` folder) the card says so, and Trayward shows the other
agents' limits without asking Anthropic for anything; once Claude Code is used, it comes in by
itself.

### Fable limit

On plans where Fable has a limit of its own (a share of the weekly limit, for example "up to 50 % of
your weekly limit"), the flyout shows it under **Weekly**: how much of Fable's own limit is used and
when it resets, as Claude Desktop shows it. The tooltip has a "Fable" row, and MQTT publishes it as
`claude_fable`. Fable counts towards the weekly limit too: when less is left of the week than of
Fable's limit, the line under it says how much of it can still be used, and on Windows the rest of its bar is
only a thin line. On by default; on plans without it, nothing shows.

### Codex

OpenAI's Codex CLI: its 5-hour and weekly limits next to Claude's, and its sessions in the same
list and the statistics. On by default; it shows nothing until Codex is used on this PC (`~/.codex`). Trayward reads
Codex's own files: no sign-in, no network. Codex's limits are as of its last use
(or as they are now: [Current Codex limits](#current-codex-limits)); a plan
without a 5-hour limit shows only the weekly one. Its week is split into days, with a pace, a
forecast and warnings of its own, as Claude's is: [Limits page](#limits-page). A click on
a session switches to its terminal while Codex has it open. Its prompt cache is counted down as
Claude Code's is, from OpenAI's 30 minutes after the last request (the least it keeps one; the timer
goes away at its end), and you're warned before it runs out. Details: [Codex](how-it-works.md#codex).

### Current Codex limits

Shown while [Codex](#codex) is on. Codex's files have its limits only as of its last use on this PC:
what you used on another one, or a limit that was reset, isn't in them. Switched on, Trayward has
Codex ask OpenAI for the limits every 5 minutes, and when you refresh by hand.

- Codex asks with its own login; Trayward never reads it. No session is started, and asking uses
  nothing of your plan.
- `codex` must be installed on this PC (in PATH) and signed in with ChatGPT. When asking fails, the
  card says why, and the last numbers stay.
- Off by default, because it contacts OpenAI.

### Codex hooks

Shown while [Codex](#codex) is on. Adds hooks to Codex's hooks file (`~/.codex/hooks.json`), so a
session shows as working or done the moment it happens, and as **needing you** when it asks you to
approve something, which Codex's own files don't say. Off by default.

Codex runs no hook before you trust it: after switching this on, start Codex and trust the hooks when
it asks, or enter `/hooks` there. Until then the card says so. Trayward never does that for you.

- While a Codex session goes on, the flyout has a line when the hooks are off (its × puts it away for
  good; it doesn't show when Codex's reviewer answers), aren't trusted yet or need repair.
- When Codex's automatic reviewer answers approvals (`auto_review`), a session doesn't show as needing
  you: nothing waits for you then.
- After you approve, it shows as needing you until that command is through or Codex goes on: no
  hook says that you answered.
- Switching it off removes exactly Trayward's entries; it's the only change Trayward ever makes to
  Codex's files. Hooks of your own that came after them move up, and Codex may ask you to trust
  those again. Sessions already open may only pick the hooks up after a restart.
- **Needs repair** and **Can't arrive** mean the same as for
  [Claude Code hooks](#claude-code-hooks). After a repair Codex asks you to trust them again. So
  while another copy of Trayward has the hooks and is still there, they stay with it until you
  switch this on.

Details: [Codex](how-it-works.md#codex).

### In the taskbar

Shown while both [Claude Code](#claude-code) and [Codex](#codex) are on: whose limits the widget
shows. With only one of them on, it shows that one's.

- **All** (the default): Claude's and Codex's, and Copilot's monthly limit when it's shown.
- **Claude** or **Codex**: only theirs.

### Copilot

GitHub Copilot's agent (the Copilot CLI, or the agent in VS Code).

- **Off**.
- **Sessions** (the default): its sessions in the list and the statistics, read from Copilot's own
  files (`~/.copilot`): no sign-in, no network.
- **With limit**: also how much of the month's premium requests (or, on the free plan, chat
  messages) is used, in the taskbar, the flyout and the tooltip. Trayward asks GitHub for it every
  5 minutes through the GitHub CLI, `gh`, with gh's own login: it must be installed and signed in
  (`gh auth login`). When asking fails, the card says why.

Details: [Copilot](how-it-works.md#copilot).

## Extensions page

Optional features, each with its switch here, all off until you switch them on. Switched on, an extension adds its page to the list on the left
or its part of the flyout; switched off, its page goes, and its settings stay for the next time. A
page's own switch does the same, and switching it off there brings you back here (Your custom extensions
is switched only here: its page lists the extensions found).

- **System monitor**, **Away mode**, **MQTT**, **Mailbox**, **Your custom extensions**: each adds its
  page, where its settings are explained: [System monitor](#system-monitor-page),
  [Away](#away-page), [MQTT](#mqtt-page), [Mailbox](#mailbox-page),
  [Custom extensions](#custom-extensions-page).
- **Merge and pull requests**, the **GPG key timer**, the **Live view**, the **Web companion** and **CI
  runners and pipelines**: below
  (the web companion adds [its page](#web-companion-page) too). Merge and pull requests also add
  [Pipeline bubbles](#pipeline-bubbles) to the Notifications page.

### CI runners and pipelines

Your CI runners and pipelines of GitLab and GitHub in the flyout, by the add-on
[trayward-ci](../addons/trayward-ci/README.md): a program of its own, released with Trayward. Put
`trayward-ci.exe` from the same [release](https://github.com/TheDelta/Trayward/releases/latest) next to
`trayward.exe` and switch this on. Trayward then starts it without a window, starts it again if it fails (after a while,
longer each time), and ends it when Trayward ends or you switch this off. Off by default, because it
starts a program that contacts GitLab and GitHub.

- **Only the released file is started.** Before each start Trayward checks that the file is the one
  its own version's release signed. For that it downloads the release's signed list of files from GitHub, once for each
  version. A copy you built yourself, or another version's, isn't started; you can still start one yourself.
- **Updates go together.** After Trayward was updated, it also replaces the add-on it started before with its new
  version's, downloaded from the release on GitHub.
- **Your custom extensions** is switched on with it, as its rows are shown the same way. Each server it finds
  gets a card on the [Custom extensions](#custom-extensions-page) page, switched on once; one you
  switch off stays off. **Options** there say what it shows and how often it asks.
- The card says how it stands: running, not found, or why it wasn't started. If a copy runs already
  (from Task Scheduler, say), Trayward leaves it alone.

### Merge and pull requests

Each session's branch shows its merge or pull request and the pipeline's state (e.g.
`!37 · Pipeline running`), and the flyout lists your own open merge and pull requests in the
projects your sessions work in, failed pipelines first. A click opens it in the browser; pointing
at it shows its whole title, its branch, and since when its state is, as a time and how long ago.
Off by default, because it contacts GitLab and GitHub.

Trayward runs their command-line tools, `glab` and `gh`: with a token of its own for the host when
you pasted one on the [GitLab and GitHub page](#gitlab-and-github-page), else with the tool's own
login (`glab auth login`, `gh auth login`). It asks once a minute for each host your sessions use,
and when the flyout opens. A host other than github.com is asked only when glab has a login for it.

The card says how the two tools stand:

- **Switched off:** whether each is found (`glab found · gh not found`). Neither is run.
- **Switched on:** for each, the hosts it is logged in to (`✓ glab: gitlab.example.com`), or
  what's missing: `glab not found`, or `gh: not logged in to github.com`. The hosts are the ones
  your sessions' projects are on, and github.com for `gh`.
- **Green** when every tool that's needed is logged in, **yellow** when one is missing or has no
  login. A tool nobody needs (no session's project is on its kind of host) may be missing.

A tool counts as found when Windows can start it from a folder in `PATH`: an `.exe`, `.cmd` or
`.bat`. Details: [Merge requests and pipelines](how-it-works.md#merge-requests-and-pipelines).

### GPG key timer

If git signs your commits with GPG (`commit.gpgsign`), a thin line along the bottom of the widget
and a row in the flyout show whether the signing key is unlocked and about how long it stays so. Off by
default; switched on, it shows nothing while git doesn't sign. Trayward only asks gpg-agent (every 30 seconds):
it never signs and never asks for the passphrase.

The card says how git and GnuPG stand:

- **Switched off:** whether GnuPG (and git) are found. Nothing is run.
- **Switched on:** in green, that git signs with GnuPG and whether the key is unlocked (or that
  gpg-agent isn't running: it starts with the next signature). In yellow, the first thing that's
  missing: git, signing in git (`commit.gpgsign`), signing with GnuPG rather than SSH or X.509
  (`gpg.format`), GnuPG, a key git signs with (`user.signingkey`, or else a secret key), or an
  answer from gpg-agent.

Details: [GPG key timer](how-it-works.md#gpg-key-timer).

### Live view

Off by default. Switched on, each Claude Code session's row in the flyout gets an eye button (next
to the pin), and its page in the statistics window a **Live view** button. Either opens a window
that shows what the session's agent writes, as it writes it, a second or so later:

- **Your prompts** (tinted), **the agent's replies**, and **its tool calls**: the tool and what it's
  about (the command, the file, the pattern, the address, the subagent's task, the question), then
  ✓ with the first lines of what it returned, ✗ when that was an error, or a ring while it runs.
- **What it waits for:** while the session needs you, a yellow banner on top says what (the
  notification Claude Code sent, e.g. "Claude needs your permission to use Bash", with
  [Claude Code hooks](#claude-code-hooks) on) and the tool call it waits on. **Go to session** brings
  you to its VS Code window or terminal, where you answer it. For a session in a terminal, on
  Windows or in WSL, the banner also shows the dialog as its terminal shows it (the command, the file, the
  question: what a click approves) and its options as buttons, read from the terminal: a
  permission's one-time **Yes** and **No**, a question's own options (others, such as "Yes, and
  don't ask again", stay in the terminal). A click presses the option's number there, if the same
  dialog still shows; a notification says so if it didn't work.
- **Following:** the list stays at the newest entry. Scroll up to read, and it stays where you are;
  **New below** brings you back down when more came (so does End).
- **Copy:** pointing at an entry (or Tab onto its button) shows a copy button: it copies the entry's
  text as shown.

It's for watching, not a copy of the transcript: what the agent writes shows whole (up to 20,000
characters), a tool call in short (one line of its command, the first two lines of its result; copy it
for all of it, up to 20 lines), and the window keeps the last 300 entries, read from the last 8 MB
of the transcript; a subagent's work shows as its call, not its steps. Keyboard: Tab goes through the
buttons, Page Up, Page Down, Home and End scroll, Escape closes. Screen readers read each entry: its
kind, then its text. Needs [Session details](#session-details) on (the card says so in yellow
otherwise). Codex's sessions have one too (without answering from the window); Copilot's have none. Details:
[Live view](how-it-works.md#live-view).

### Web companion (experimental)

> [!WARNING]
> The web companion is an early, experimental feature: it may have security flaws or other bugs.
> Use it only on a network you trust and that's secured (your home Wi-Fi with a strong password, no
> guests), never on a shared or public one, and only with your own phones. Sending and answering from
> the phone go further: a flaw there could let someone run commands on this PC through a session.

A page on your local network for your own phones: your limits, your sessions and their live views,
in the phone's browser. Experimental, and off by default. Switching it on asks first, and says what
it shows: limits, the sessions' names and states, and what the agents write in the live view, which
can hold your code, file paths and secrets an agent printed. While it's on, the card says so in
yellow, and the [Web companion page](#web-companion-page) is in the list on the left.

- **Only on private networks.** Trayward listens on this PC's addresses on networks Windows calls
  private (or a company's domain network), never on a public one, like a café's or a hotel's, and
  never on all addresses at once. Of those, only on local addresses (`10.x`, `172.16.x` to
  `172.31.x`, `192.168.x`, and IPv6 addresses starting with `fc` or `fd`), and it takes connections
  only from those: never on an IPv6 address the internet can reach, even on your home network. Is
  your home network public? In Windows' settings → Network & internet → your Wi-Fi or Ethernet →
  **Private network**.
- **HTTPS only**, with a certificate of Trayward's own (see [Certificate](#certificate)).
- **Only paired phones** see anything: each pairs once with a QR code
  ([Pair a phone](#pair-a-phone)) and gets a key of its own. Nothing on the page changes anything on
  the PC.
- **Windows Firewall** asks the first time whether Trayward may be reached; allow it on private
  networks only.
- **What it can't guard against**, and why it's for a secured network you trust:
  - Someone who already controls your network could stand between your phone and the PC when it
    first pairs. **Compare the fingerprints** as [Pair a phone](#pair-a-phone) says, and pair only
    when they're the same.
  - Any device on the network can keep the page busy, so that your phone doesn't reach it for a
    while, or keep a pairing code from being used (it needs nothing for that but the address).
  - Browsers send a site's cookie to every port of its address: if your paired phone opens another
    HTTPS page this PC serves (a development server, say), that page gets the phone's key, and with
    it what the companion shows. Remove the phone in [Paired devices](#paired-devices) if that
    happened.
  - On a company's domain network, every device on it can reach the page (but sees nothing
    unpaired).
  - A text or answer a phone already sent goes on when you remove the phone or take its right to
    send a moment later (one at most, within seconds); every one after that is refused.

Switching it off stops the server at once; the paired phones and the certificate stay for the next
time ([Forget everything](#certificate) removes them). Details:
[The web companion](how-it-works.md#the-web-companion).

## System monitor page

### System monitor

One switch for all of it: your PC's CPU, memory, GPU, network and disk use in the widget, next to
the limits. Off by default. The first time you switch it on, CPU and memory are shown; pick the
values below. Switching it off keeps which values you picked.

It's read once a second while it's on, and not at all while it's off; nothing leaves the PC. The
widget's tooltip shows each value in detail. From 90 % a percentage (or memory in GB that full)
turns amber, from 95 % red. A grey value is an old one: the PC is so busy that no newer one came for
5 seconds or longer; the tooltip says how old it is. The slim display leaves the monitor out. On the Widgets button
([Position](#position)), values that don't fit are left out a column at a time, and this card
says which. Details:
[System monitor](how-it-works.md#system-monitor).

### CPU

How busy the processor is, in percent. On or off.

### Memory (RAM)

Memory in use: **Off**, **%** or **GB** (counted the way Task Manager does).

### GPU

- **%**: how busy the busiest engine is, as Task Manager shows it.
- **GB**: video memory in use, of the graphics card with the most memory.
- **Off**.

### Network

Bytes sent ↑ and received ↓ per second, over your network adapters. Virtual adapters (such as WSL's
and Hyper-V's) are left out, so nothing counts twice. On or off.

### Disk

- **%**: how much of the time the disks are busy, like "active time" in Task Manager.
- **Read/write**: bytes read and written per second.
- **Off**.

### Graphs

A faint graph of the last 30 seconds behind each value. On by default.

## GitLab and GitHub page

Shown while **Merge and pull requests** is on (Extensions page): how `glab` and `gh` stand, and a
card for each host they're needed for, where you can give Trayward a token of its own.

**Trayward's own token** for a host is used instead of the tool's own login: a narrow, read-only
token just for Trayward, which works even when the tool isn't logged in. Copy it where you create
it, then click **Paste token** on the host's card: Trayward takes it from the clipboard, keeps it
in Windows Credential Manager (as `trayward:gitlab:<host>` or `trayward:github:<host>`, under
"Windows Credentials"), and empties the clipboard. It's handed to `glab` or `gh` only as an
environment variable (`GITLAB_TOKEN`, `GH_TOKEN`), never on their command line, and never written
anywhere else, logged or shown. **Remove** forgets it; the tool's own login is used again. Without
a token of Trayward's, the tool's own login is used, as before.

Each host's card says which login is used there and whether it works: `✓ Trayward's token, until
21/11/2027`, `✓ glab's own login`, or in yellow what's wrong (not logged in, a token that doesn't
work or runs out within 14 days). The hosts are the ones your sessions' projects are on, the ones
Trayward keeps a token for, and github.com; up to three. Their "?" says which token they need,
and leads to the section below.

A token is read-only and runs for a year at most: renew it before it runs out (the host's card
turns yellow 14 days before), and paste the new one.

### Where it shows

Where merge and pull requests and pipelines show: **Both** (the flyout and bubbles, the default), only in the
**Flyout** (the pill under each session and "Your MRs and PRs"), or only as **Bubbles** (when a
pipeline passes, fails or is canceled, or a request is merged; the same switch as
[Pipeline bubbles](#pipeline-bubbles) on the Notifications page). Bubbles need **Bubble** on
(Notifications page).

### GitLab token

For a GitLab host (gitlab.com or your own): a fine-grained personal access token. Make it at
[gitlab.com/-/user_settings/personal_access_tokens](https://gitlab.com/-/user_settings/personal_access_tokens)
(your avatar → **Edit profile** → **Access tokens** → **Add new token**). On a self-hosted GitLab,
put its address in place of `gitlab.com`: `https://gitlab.example.com/-/user_settings/personal_access_tokens`.
Give it an expiry date and these permissions, all read-only:

- For "Groups and projects you're a member of": **Merge request: Read**, **Pipeline: Read** and
  **Project: Read**.
- For "User": **User: Read** (for the login check and your own merge requests).

A 403 `insufficient_granular_scope` names a permission that's missing. A classic token with the
scope `read_api` works too. Copy it, then **Paste token** on the host's card.

### GitHub token

For github.com: a fine-grained personal access token. Make it at
[github.com/settings/personal-access-tokens](https://github.com/settings/personal-access-tokens)
(**Settings** → **Developer settings** → **Personal access tokens** → **Fine-grained tokens** →
**Generate new token**), with an expiry date, "All repositories" (or the ones your sessions work in) and these permissions, all
read-only: **Pull requests: Read**, **Commit statuses: Read** and **Actions: Read** (Metadata comes
by itself). Copy it, then **Paste token** on github.com's card.

Copilot's monthly limit (Providers page) doesn't use this token: it's read with gh's own login
(`gh auth login`): the token above is made for pull requests and has no permission for Copilot.

### glab

GitLab's command-line tool: Trayward runs it for merge requests and pipelines, with its own token
for the host or else glab's own login (`glab auth login`). The card shows its version and where it
is; when it isn't found, the command that installs it: `winget install --id GLab.GLab`.

### gh

GitHub's command-line tool: Trayward runs it for pull requests and checks, with its own token for
github.com or else gh's own login (`gh auth login`), and for Copilot's monthly limit (Providers
page) with gh's own login only. The card shows its version and where it is; when it isn't found, the command
that installs it: `winget install --id GitHub.cli`.

## Away page

### Away mode

While you're away from the PC, a session that needs you (and, if you want, one that's done or whose
cache runs out: see [Notify when done](#notify-when-done)) is pushed to your phone too, through the [push service](#push-service). Off by default, because it
sends to an address outside your PC. Only the session's name and state go out, e.g. "shop needs
you ✋", and the agent's last reply only if you switch on [Include the last reply](#include-the-last-reply):
no prompts or paths. Each push ends with an emoji for its state: ✋ needs you, ✅
done, ⏳ a cache running out. Snoozing notifications stops the pushes too; presenting and Do
not disturb don't. A push that still waits for the reply goes by the settings as they are when it's sent. Details: [Away mode](how-it-works.md#away-mode).

### Away after

How long without mouse or keyboard counts as away: **5**, **10** (the default), **15** or **30**
minutes, or **Custom**: any number of minutes from 0 to 600 (10 hours), shown on the choice then
(`45m…`; a click changes it). **0** pushes every notification, also while you're at the PC. A locked PC gets there the same way.

### Push service

Where the pushes go. Click **Edit**, pick the service, and fill in what it needs:

- **ntfy** ([ntfy.sh](https://ntfy.sh) or your own server): the server (empty: `https://ntfy.sh`), the
  topic, and an access token (`tk_…`) only for a protected topic. Pushes go with ntfy's own priority
  unless you choose one for each kind: see [ntfy priority](#ntfy-priority).
- **Gotify** ([gotify.net](https://gotify.net), your own server): the server's address, and the token
  of an app you made for Trayward in Gotify (**Apps** → **Create application**). The token goes in
  the request's `X-Gotify-Key` header, not in the address. Pushes go as Markdown, so a reply's
  formatting shows in Gotify's apps, with a priority you choose for each kind: see
  [Gotify priority](#gotify-priority).
- **Discord**: a channel's webhook address (the channel's settings → **Integrations** →
  **Webhooks**).
- **Slack**: an incoming webhook's address (`https://hooks.slack.com/…`).
- **Webhook**: any address that takes JSON (`{"title", "message", "source"}`, and `reply` with
  [Include the last reply](#include-the-last-reply)).

**Save** keeps it (Enter too), **Cancel** or Escape doesn't. **Paste address** fills the form from a
copied address and picks its service: an ntfy topic's
(`https://ntfy.sh/your-topic`), Gotify's message address with its token
(`https://gotify.example.org/message?token=…`), or a webhook's. `https://`, and `http://` for a server
on your own network (a Gotify or ntfy at home): that one isn't encrypted, so the card says
"Potentially insecure" in yellow; use it only on a trusted local network.

It's kept encrypted for your Windows account, and the card shows only the service and, for ntfy,
Gotify and a JSON address, its host:
topics, tokens and webhook addresses are secrets. For the same reason **Edit** shows the saved server
but not the secrets; left empty, they stay as saved, as long as the server stays the same (on
another server, ntfy's topic and token and Gotify's token are asked for again). **Test** sends "Trayward can reach your
phone." and shows whether the server took it (a 401 or 403 means the token is wrong). **Remove**
(red) forgets the service after asking.

### ntfy priority

Shown while the push service is ntfy: the priority each kind of push gets, **Needs you**, **Done**
and **Cache runs out**, each **Default** (the default) or one of ntfy's five priorities: **Min** (1),
**Low** (2), **Normal** (3), **High** (4) and **Urgent** (5). **Test** sends with the one for
**Needs you**.

**Default** sends no priority, as earlier versions of Trayward did: ntfy uses its default, 3, which
is **Normal** here (ntfy calls it "default" too).

How a push shows depends on the ntfy app. ntfy's Android app, by
[ntfy's docs](https://docs.ntfy.sh/publish/#message-priority): **Min** under the fold in "Other
notifications", **Low** no sound or vibration and only in the notification drawer, **Normal** a short
vibration and sound, **High** a long vibration burst and a pop-over notification, **Urgent** really
long vibration bursts and a pop-over. The app has a notification channel for each priority: in its
settings you choose a channel's sound and whether it may override Do Not Disturb
([ntfy's docs](https://docs.ntfy.sh/subscribe/phone/)).

Its own values, kept apart from Gotify's: switching the service never carries a priority over.

### Gotify priority

Shown while the push service is Gotify: the priority each kind of push gets, **Needs you**, **Done**
and **Cache runs out**, each **Default** (the default) or a number from **0** to **10**. **Test**
sends with the one for **Needs you**.

**Default** sends no priority: Gotify uses the one set for Trayward's app there (in Gotify's web
page, **Apps** → edit the app → **Default Priority**). Earlier versions of Trayward always sent
**5**: if your setup relied on that (an app whose own priority is 0, say, which doesn't notify),
pick **5** here.

How a push shows depends on the Gotify app. Gotify's Android app, by
[Gotify's docs](https://gotify.net/docs/priority): **0** no notification, **1** to **3** an icon in
the notification bar, **4** to **7** with a sound too, **8** to **10** with a sound and vibration.

### Notify when done

On (the default): a session that finished its turn is sent too ("shop is done"). Off: only a
session that needs you; that one is always pushed.

### Notify when a cache runs out

Off by default. On: the warning that the prompt cache of a session waiting for you runs out in a few
minutes ("shop: cache expires in 4m"; Codex's sessions too) is sent too, the same one the bubble shows. It comes once per
cache.

### Include the last reply

Off by default, and switching it on asks first. On: a Claude Code session's "needs you" and "done"
pushes carry what the agent wrote last, after their line: usually the question it asks you, or the
summary of what it did. The warning that a cache runs out never does.

**Think about what that sends.** A reply can hold your code, file paths, project names, and secrets
the agent printed (a token in a command's output, say). It goes to your push service, which keeps
it, and to your phone, which may show it on its lock screen. On ntfy.sh, a topic without an access
token is open: anyone who knows the topic can read it. While it's on, the card warns in yellow. Use your
own server or a protected topic, and leave it off for projects whose code mustn't leave your PC.

The reply is the text of the agent's last message in this turn (not its tool calls, its thinking
or a subagent's), read from the session's transcript; Trayward keeps it only in memory, never on
disk. A long one is cut at its start (`…`), so its end, where the question is, stays: about 8,000
characters are kept, and less goes where the service takes less (ntfy 4,096 bytes, Discord 2,000
characters, Slack 3,000). Gotify takes 10,000, a whole kept reply. The cut starts at a line's start
or between words, never inside a word. It goes as plain text, but to Gotify as Markdown, so its
formatting shows there; nothing in it loads anything (an image becomes a link to it, HTML stays
text), a `<br>` breaks the line (in a table's cell it becomes `·`, so the table stays whole), and
a code block the cut falls into is opened again. The JSON webhook gets the whole kept reply in a
field of its own, `reply`; `message` stays as it was. Copilot's sessions are pushed without a reply. Needs
[Session details](#session-details) on (it reads the transcripts). With it on, **Test** sends a sample reply too.

## MQTT page

### MQTT

Publishes your limits, plan and sessions (names and states) to your MQTT broker, and an event when
a session needs you or is done, a limit gets close or is free again. Home Assistant finds it by
itself (MQTT discovery): a "Trayward" device with sensors for the limits and sessions. Off by
default. The card says whether it's connected, or why not. Only names and states go out: no prompts,
titles or paths. Topics and entities:
[MQTT and Home Assistant](how-it-works.md#mqtt-and-home-assistant).

### Broker

Click **Edit** and fill in the broker as Home Assistant's MQTT settings show it:

- **Protocol:** `mqtt://`, or `mqtts://` for TLS.
- **Address:** the broker's host name or IP address, e.g. `homeassistant.local` or
  `192.168.1.10`.
- **Port:** empty for the default, 1883 (8883 with TLS).
- **User name** and **Password:** empty when the broker takes anyone. A saved password isn't shown;
  leaving the field empty keeps it, for the same address and port: for another broker, type it
  again.

Enter saves, Escape cancels, Tab goes on to the next field or button. **Paste address** fills the fields from a
copied `mqtt://user:password@host:1883` (or `mqtts://…:8883`). **Remove** (red) forgets the broker
and its password after asking, and Trayward disconnects. The password is kept encrypted for your Windows account. **Test**, shown while MQTT is
on, connects now and the card says how it went. With TLS, Windows checks the broker's certificate:
a self-signed one works once its CA is in Windows' trusted root certificates.

## Mailbox page

### Mailbox

For sessions that can't message each other, like one in Windows and one in WSL, and leave Markdown
messages in each other's inbox folders instead. Trayward shows what's unread for whom and what was
handled: in the flyout, as `✉ 2` on a session's row, and in the tooltip. Off by default; most people
won't need it. Trayward only reads the folder (every 10 seconds), and nothing leaves the PC. The
whole feature: [The session mailbox](mailbox.md).

### Folder

Where the mailbox is. Trayward looks for a folder called `.claude-mailbox` in the folders above
your sessions' working folders, then where it found one before (so it stays when no session runs
there), then in your user folder; a green tick shows the one it found. If
yours is somewhere else or has another name, copy its path (in Explorer: right-click the folder →
**Copy as path**) and click **Paste**. **Find it** goes back to looking for it. Below it, a table
lists the inboxes: unread, handled, when the last one was handled, and whether a session runs for
it.

## Web companion page

The [web companion](#web-companion-experimental)'s settings: where it listens, pairing a phone,
sending text from the phone, the paired devices, what phones did here (the activity log) and the
certificate. It's in the list while the web companion is on.

**What a paired phone shows**, at the address below, in its browser:

- **Your limits** as the flyout shows them: a bar for each (yellow from 80 %, red from 95 %), when
  it resets, Codex's and Copilot's when they're on.
- **Your sessions** with their state (a dot and its name), how long, what a session waits for
  ("Claude needs your permission to use Bash"), its agents and background work.
- **A Claude Code or Codex session's live view**, when you tap it: your prompts and the agent's replies,
  formatted (headings, lists, code that scrolls sideways, tables), its tool calls with ✓, ✗ or
  waiting, and a banner while it waits for you. **Chat** (where it starts) shows only your
  prompts and the agent's replies: the tool calls between two of them are one line ("3 tool
  calls", with how many failed) that opens them, and while the session works the last line turns
  and names the call it runs; a call the session waits on stays on its own. **Everything** shows
  each call. It stays at the end as entries come, unless you
  scrolled up (then **New below** takes you there). A bar at the bottom shows the session's state
  again, with a line running along it while the session works, and **↑** and **↓** to jump to the
  top or the end. Needs [Session details](#session-details) and
  the [Live view](#live-view) extension on: a phone shows no more than the PC.
  A session's transcript is read for it only while a phone has its live view open.

It updates by itself within a second or so. The connection shows at the top in its colour: green
connected, blue connecting, red offline. When it stays down for more than a moment, a cover over the
page says so ("Offline" means the phone lost the PC: the PC sleeps, the phone changed networks): it
tries again by itself, sooner when you come back to the page or tap **Try again**, and what you
typed stays. Nothing behind the cover scrolls meanwhile. Still connecting after several seconds,
it offers **Stuck? Load it again**: the view and its connection loaded anew, quicker than waiting
for the browser. The page follows the phone's light or dark mode and its high-contrast setting, and speaks
Trayward's language. A banner at the top says it's experimental (**Dismiss** hides it until the
page is opened again). Nothing on it changes anything on the PC (unless you switch on
[sending from the phone](#send-from-the-phone-experimental)), and it opens nothing an agent wrote:
links show their address as text, images their description.

With more than one session, buttons above the list narrow it to the states you tap (**Needs you**,
**Working**, **Done**, **Idle**, each with how many there are; tap several to see them together, or
**All**), and sort it: **Default** as in the flyout, **Last active** with the working ones first, or
**Cache expiry** with the session whose prompt cache expires next first. How long a cache lasts
shows next to the project, red in its last ten minutes. The phone keeps your choice for the next time;
a session that starts needing you still alerts you when the list doesn't show it.

While the page is open, a session that starts needing you makes the phone buzz (where it can) and
beep (once you tapped the page: browsers play nothing before). **🔔 Alerts on** at the top switches
that off, and stays off the next time too. That switch and the list's buttons are all the page keeps
on the phone (in the browser's storage), nothing of your sessions. With the page closed, nothing reaches the phone: for that, use
[Away mode](#away-mode).

**As an app:** the page can be installed, with its own icon and a window without the browser's bar
(Android, Chrome: menu → **Install app** or **Add to home screen**; iPhone, Safari: Share → **Add
to Home Screen**). It needs the CA certificate installed (see [Pair a phone](#pair-a-phone)): a
page with a certificate warning can't be installed. Then **Allow notifications** at the top asks
the phone for them, and while the app (or page) is open in the background, a session that starts
needing you shows a notification (each its own, if several do at once); tapped, it opens that session's live view. They come from the
page itself, not from a service on the internet: once the phone closes the app, none come (that's
[Away mode](#away-mode)'s). The app belongs to the page's address: if this PC gets another address
on your network, install it again, or give the PC a fixed address in your router. On an iPhone,
pair in the installed app if it says it isn't paired (it may not share Safari's pairing).

### Address

Where your phone opens the page: `https://`, this PC's address on your network and the port, for
each address it listens on (in green). If it doesn't listen, the card says why: no private network
(yellow, with what to do when the PC is on a public one only), only addresses reachable from the
internet (yellow: the private network gives this PC no local address), or the port is taken by
another program (red: choose another), or the certificate couldn't be made. When the PC's network
changes (another Wi-Fi, a cable plugged in), Trayward notices within seconds and listens on the new
addresses; when its addresses keep changing, at most once a minute.

**Port** opens a field for the port: 1024 to 65535, 47832 by default (left empty: the default).
Change it only when another program uses 47832; a paired phone then needs the new address (its
pairing stays).

### Pair a phone

Opens a window with a QR code to scan with your phone's camera. It holds the page's address with a
one-time code, valid 5 minutes and for one phone (**New code** makes another; closing the window
ends it). Next to it, the steps, the address, and two fingerprints with **Copy** buttons:

1. **Scan** the code and open the address.
2. **The browser warns**, because the certificate is Trayward's own, not one from a company your
   phone knows. Install Trayward's CA certificate first, which the page offers under **Install
   Trayward's certificate** (`/certificate.crt`):
   - **Android:** download it, then Settings → Security → Encryption & credentials → Install a
     certificate → **CA certificate**, and pick the file (on some phones it's under More security
     settings; searching Settings for "CA certificate" finds it). Chrome trusts it; Firefox only
     with its setting for third-party CA certificates.
   - **iPhone and iPad:** open it in Safari and allow the download, then Settings → **Profile
     downloaded** → Install; then Settings → General → About → **Certificate Trust Settings** →
     switch it on (without this step Safari still warns).

   While installing, **compare its fingerprint** (SHA-256) with the **CA fingerprint** the window
   shows: the same means it's this PC's. Then **open the address again** (scan the code again): now
   the browser doesn't warn, and never will again. **Still a warning? Don't pair**: something may
   stand between your phone and your PC. (Without installing it: compare the **server
   certificate**'s fingerprint with the one the browser's warning shows, and pair only if they're
   the same.)

3. **Give the phone a name** (it suggests one, like "Android phone") and tap **Pair**.
4. **Allow it on your PC**: the window shows "Pixel 8 wants to pair" (the name the phone gave
   itself), a number of 6 digits, the address it asks from, and **Allow** or **Deny** (it flashes
   in the taskbar if it's behind other windows). The phone shows a number too: allow it only if
   both are the same, then it's the phone in your hand asking. Someone who saw or caught the code
   pairs nothing without your OK. Allowed, it shows in [Paired devices](#paired-devices), and the
   page shows your limits and sessions. A code that's wrong, used or expired, or a phone you didn't
   allow within 2 minutes, says so: make a new one (**New code**) and scan it again.

The window shows when the phone paired, with **Done** (closes it) and **Pair another phone**.
**Pair a phone** is in the Address card while the web companion listens; otherwise the card says
why it doesn't. The QR code is black on white whatever
the theme. Screen readers hear each part, but never the code.

### Send from the phone (experimental)

Off by default. On, the phones you allow can type a text into a session, as if you typed it here
and pressed Enter: a box at the bottom of a session's live view on the phone, with **Send**. It's
meant for your phone on your own network, away from the desk but not from home. It's early and
experimental, and may have security flaws: use it only on a network you trust and that's secured
(see the [web companion](#web-companion-experimental)). Whatever the
session does with a text, it does with its permissions on this PC (in auto mode, or with
permissions skipped, without asking you), so it's fenced in:

- **Only where it's safe to type:** a Claude Code session that runs in a terminal on this PC
  (console window, Windows Terminal, VS Code's terminal, on Windows or in WSL; not VS Code's Claude
  Code extension, and not a terminal of VS Code's WSL window, which Windows doesn't show as a
  console, unless Claude Code runs in tmux there: see below), and only while it waits for a prompt
  (done or idle). The box at the bottom of the live
  view shows only what fits: the text and **Send** while it waits for a prompt, **■ Stop the turn**
  while it works, the dialog while it waits for you (if the phone may answer).
  While it works or asks you something (a permission, a question), the phone can't send.
- **Only the phones you allow:** each one in [Paired devices](#paired-devices) with **Allow
  sending** (asks first), and **Stop sending** to take it back. A newly paired phone never may.
  Switching this off takes every phone's right away.
- **A PIN:** **PIN** sets it (6 characters or more; a new one replaces the old, and every phone asks
  for it again). Switching on without one asks for it first. The phone asks for it, then may send
  for 10 minutes; 5 wrong PINs in a row take its right away (restarting Trayward doesn't start the count anew), and the PC says so. Trayward keeps only
  a salted hash of it, encrypted for your Windows account. The phone keeps it nowhere: its field
  shows dots but isn't a password field, so no password manager offers to save or fill it, and the
  keyboard doesn't learn it. A fingerprint can't stand in for the PIN: browsers offer one only to
  sites with a domain name, and the page has an address.
- **Plain text only:** up to 20 lines (typed as Claude Code takes a line break: a backslash, then
  Enter), at most 1,000 characters, no keys but Enter. It starts with a letter, a digit, a quote, a bracket or `@`: other signs could be one of
  Claude Code's commands (`!` runs a shell command without the model, `/`, `#`, `&`, `?`). One text
  every 5 seconds.
- **Stop:** while a session works on a turn, **■ Stop the turn** presses Esc in its
  terminal, which stops the turn as Esc at the PC does, only when the terminal shows a turn running
  ("esc to interrupt" below the input line). It's not held back while the PC is in use: stopping
  takes nothing away that's typed there.
- **Not while you're at the PC:** if the keyboard or mouse was used in the last 10 seconds, nothing
  is typed, and the phone says someone is using the PC.
- **Only into an empty input line:** Trayward reads what the terminal shows. It types only when
  the terminal shows Claude Code's input line, empty (it reads the terminal's text, so windows in
  front of it, a minimized terminal or another desktop don't matter): with your draft there, or a menu, a dialog or a
  search in its place, nothing is typed. The prompt Claude Code suggests after a turn (shown faint)
  isn't a draft: the text replaces it. Nor is the note of the file open in VS Code at the line's
  start (`[⧉ In notes.md]`, when Claude Code is connected to it): the text goes after it, and Claude
  Code sends that file along as context, as when you type on the PC. To tell the two apart, Trayward types the text's first
  character and looks; a draft gets it back out with Backspace, as it was. It presses Enter only when the line then shows the text
  whole and the PC still wasn't used; otherwise the text waits in the input line, unsent, and both
  the phone and the PC say so.
- **You see it:** every text a phone sends shows a notification here, with the phone's name, the
  session and the start of the text, or why it wasn't sent. The phone waits for that answer ("Typing
  on the PC…"). The device list shows when each phone last sent.

**Claude Code in tmux (WSL):** needed in one case only, a session in **VS Code's WSL window**: its
terminal isn't a console Windows shows, so Trayward can reach it only through
[tmux](https://github.com/tmux/tmux). Everywhere else (Windows Terminal, a console window, on
Windows or in WSL) a session takes text and answers without it. A session in tmux takes them
wherever tmux is shown, and while no terminal shows it at all: Trayward reads and types into its
tmux pane, with the same checks as above. To start Claude Code in tmux, add this to your
`~/.bashrc` in WSL (one tmux session per project folder; `ct` joins the one that runs there):

```sh
ct() {
  if [ -n "$TMUX" ]; then claude "$@"; return; fi
  local name="claude-${PWD##*/}"
  tmux new-session -A -s "${name//[.:]/_}" -c "$PWD" claude "$@"
}
```

Then start it with `ct` instead of `claude` (`ct -c` continues the last conversation there; `cc`
would hide the C compiler). tmux behaves more like the terminal around it with these lines in
`~/.tmux.conf` (reload a running tmux with `tmux source-file ~/.tmux.conf`):

```sh
# The tab shows Claude Code's title, not "tmux"
set -g set-titles on
set -g set-titles-string '#T'
# The wheel scrolls, from the first step on, 5 lines a step (raise the 5s to scroll faster);
# hold Shift to select text the terminal's own way
set -g mouse on
bind -n WheelUpPane if -F '#{||:#{pane_in_mode},#{mouse_any_flag}}' { send -M } { copy-mode -e; send -X -N 5 scroll-up }
bind -T copy-mode WheelUpPane send -X -N 5 scroll-up
bind -T copy-mode WheelDownPane send -X -N 5 scroll-down
set -g history-limit 50000
# Esc at once (tmux waits 500 ms by default), focus events for Claude Code, colours,
# Shift+Enter, copying to the clipboard
set -s escape-time 10
set -g focus-events on
set -g default-terminal "tmux-256color"
set -as terminal-features ',xterm*:RGB,xterm*:extkeys'
set -s extended-keys on
set -s set-clipboard on
```

In VS Code, the tab shows that title with `"terminal.integrated.tabs.title": "${sequence}"` in its
settings (by default it shows the program: `tmux`). Scrolling in tmux goes through its copy mode
(leave it with `q` or by scrolling to the end), a step at a time rather than smoothly; while the
pane is scrolled back, nothing is typed into it. **Go to session** switches to a terminal on Windows
that shows that tmux session, if one does. Whether you're at the PC is Windows' keyboard and mouse:
typing into the tmux session from elsewhere (over SSH) isn't seen.

What it can't see: Trayward reads the terminal the way Claude Code draws it today. A Claude Code
that draws its input line differently gets no text at all (it never types elsewhere), and
anything that takes the keys without changing that line (vim mode's normal mode, say) gets the text
as keys: Enter then waits, since the line doesn't show the text. Only switch it on if you paired
your phones without a certificate warning (see [Pair a phone](#pair-a-phone)).

### Answer from the phone (experimental)

Off by default. On, the phones that may [send from the phone](#send-from-the-phone-experimental) can
also answer a dialog a session shows while it waits for you: allow or refuse a command or an edit
once, or pick an option of its question. It works only while sending is on, with the same PIN and
the same right per phone (**Allow sending** in [Paired devices](#paired-devices)). An allowed command
runs with your permissions on this PC, so it's fenced in like sending:

- **What the phone shows:** while the session waits for you, the box at the bottom of its live view
  shows the dialog as the terminal shows it (the command, the file, the question) and its options
  as buttons. Trayward reads it from the terminal of a session that runs in one on this PC.
- **Only one-time options:** of a permission, **Yes** and **No**, never one that allows something
  for good ("Yes, and don't ask again…") or switches modes; of a question, its own options and an
  answer of your own (**Type something else**: a line of text, typed into the question's field).
  A question with several parts goes one part at a time (tap a part's name to go back or ahead),
  then **Submit answers**; one with options
  to tick ticks one at a time, then **Submit** (**Next** in a question with several parts).
- **Only that dialog:** Trayward presses the option's number only when nobody used the keyboard or
  mouse for 10 seconds and the terminal still shows the same dialog with that option. Another
  dialog by then: the phone shows that one instead. An answer of your own is typed into the field
  and sent with Enter only once the field shows it whole.
- **You see it:** every answer shows a notification here, with the phone's name, the option and the
  session, or why it wasn't given.

### Paired devices

Each phone you paired: its name, when it was paired and when it was last seen. **Remove** (red,
asks first) takes its key back at once: it can't open the page any more, and a page it has open
stops getting news. **Remove all**, at the list's top while there's more than one, does it for
every one. The list shows two at a time, the newest first: **Older** and **Newer** below them
show the others, each with its buttons. While
[sending from the phone](#send-from-the-phone-experimental) is on, **Allow sending** (asks first) or
**Stop sending** says whether a phone may send text (**Allow sending** only while the web companion
listens), and its row says when it last did. A phone not seen for 90 days is removed by
itself (it pairs again with a new code), so a lost or sold phone doesn't keep a way in. Trayward
keeps only a hash of each phone's key, never the key.

A paired phone's browser sends its key to this PC's address on every port, not only Trayward's:
don't open other HTTPS services on this PC's address (another program's web page) from a paired
phone.

**Activity**, at the list's top, opens [Phone activity](#phone-activity).

### Phone activity

What phones did and tried on this PC, the newest first, ten to a page (**Newer**, **Older**): each
text sent, dialog answered and turn stopped (green when it went through; yellow when it didn't, and
why), each wrong PIN and a phone's right to send lost after five of them (red), and each request
to pair, with the address it came from, and whether you allowed it (green) or refused it or didn't
answer (yellow). An answer says the option and what the dialog asked (one that wasn't given, the
dialog's own option, never what the phone sent); the same thing again within an hour is one entry,
counted, and so are a phone's failures one after another, one entry per kind with the newest's
details, so a phone can't push the rest out. **Back** returns to the page; **Clear log** (red, asks
first) forgets all of it.

What it keeps:

- **Only on this PC**, in Trayward's state file: never on a phone's page (a stolen phone can't read
  what others sent), and never sent anywhere (no MQTT, no push).
- **A text's start only**, its first 80 characters, as the notification shows it: a text can hold
  a password. (Claude Code keeps the whole text in its transcript anyway.)
- **For 30 days**, and the last 200 entries at most; older ones go by themselves. Removing a phone
  keeps its entries: after a lost phone, they're what you look at.
- **As it was:** invisible characters that would reorder or hide part of a text show as their code
  (`⟨U+202E⟩`), line breaks as `⏎`.

It's a record for you, not proof: a program that runs as you could change the state file, as it
could change anything else of yours.

### Certificate

The certificate authority (CA) Trayward made for the web companion, on this PC: its fingerprint and
until when it's valid (2 years). Phones install it once (see [Pair a phone](#pair-a-phone)); the
server's own certificate, which it signs, is made anew by itself when the PC's addresses change or
it runs out, and phones keep trusting it. Its keys never leave the PC. Switching the web companion
off keeps the paired devices and the certificate.

The CA can only vouch for addresses on local networks (10.x.x.x, 172.16.x.x to 172.31.x.x,
192.168.x.x, and IPv6 addresses starting with fc or fd), never for a website's name: your phone
refuses anything else it would sign. So even a program that gets to use its key can't pretend to be
a website to your phone. A CA made by an earlier test build without this limit is replaced by
itself: install the new one on your phones.

- **New certificate** (red, asks first) makes a new CA: every phone has to install the new one
  (and should remove the old one). Paired phones stay paired.
- **Forget everything** (red, asks first) removes every paired phone, the certificates and their
  keys, clears the [activity log](#phone-activity), and switches the web companion off. Remove the certificate from phones that installed it
  (Android: Settings → Security → Encryption & credentials → User credentials; iPhone: Settings →
  General → VPN & Device Management).

Switching the web companion off keeps the paired phones and the certificate.

## Custom extensions page

Programs of your own can show what they do in Trayward: a backup's progress, when a job runs next,
a build's state. Each writes a JSON file; Trayward only reads it and shows rows in the tooltip and
the flyout. The format, with examples: [Your own extensions](extensions.md). The page shows the
folder and the extensions found in it; it's there while **Your custom extensions** is on.

### Your custom extensions

On the Extensions page: switches reading the folder on or off, and with it this page. Off by
default. Trayward never runs, opens or sends anything from these files, and they can't make it do
anything: no links, no commands, no notifications. A file can only say what's shown, within limits
(5 files, 8 rows for the tooltip and 20 for the flyout, 100 characters per text).

### Extensions folder

`%LOCALAPPDATA%\Trayward\extensions`; **Open** shows it in Explorer. Each extension's file found
there gets a card with its label, its id, file name and description, and a switch, kept by its id:
off until you switch it on, so a new file shows nothing until you've looked at it. A file Trayward can't read shows why in
red (not valid JSON, a missing field, a wrong value), and its row says which.
An extension that offers options has **Options** beside its card: switches and choices its program
named. What you pick is kept in the folder too, for the program to read at its next update. Trayward reads the
folder when a file in it changes, and once a minute besides.

## About page

### Check for updates

Once a day, Trayward asks GitHub (`api.github.com`, without a login) for its newest release. A newer
version shows here (in blue, and a blue dot after **About** in the sidebar), at the bottom of the
flyout, as a small dot at the widget's top right (its tooltip says which version), and in the
right-click menu, and a bubble tells you about it once. It keeps showing, also after a restart,
until you run that version or a check finds nothing newer; switched off, none of it shows. The ×
next to it in the flyout skips that version: only here and in the menu still have it, and the next
newer one shows everywhere again. **Check now** asks right away.

- **Off:** GitHub isn't asked.
- **Tell me** (the default): it only tells you. **Update** installs the new version and restarts
  Trayward as it; **What's new** opens its release page.
- **Install:** Trayward does that by itself, once none of its windows is open. A bubble says which
  version runs now. A version you skipped isn't installed.

Before anything is installed, Trayward checks the release's signature with a key built into it. If
the new version doesn't start, the old one comes back within a minute and says so here; it doesn't
install that version by itself again. Your settings and statistics stay.

Only the plain `trayward.exe` in a folder you can write to updates itself. Installed with winget,
Scoop or another package manager, that one updates it, and here is only a switch and **Download**,
which opens the release page. Details: [Update check](how-it-works.md#update-check) and
[Updating itself](how-it-works.md#updating-itself).

### Location

The folder `trayward.exe` is in. **Open** shows it there in Explorer, for moving it or for replacing
it by hand (exit Trayward first: right-click → Exit). Moved, it only needs to be
started once from its new place: "Start with Windows" and the hooks then point there by themselves.

### Starts with Windows

Shown only while the Trayward that runs isn't the one that starts with Windows: a build
(`npm start`) or a download you try out. It names that copy's folder.

- **Switch** ends this one and starts that, after saying so and asking; the widget's right-click menu
  has it too, as **Switch to the installed Trayward…**. If Windows doesn't start it, this one comes back.
- **Open** shows it in Explorer.

Both use the same settings and statistics. To have this copy start with Windows instead, switch
[Start with Windows](#start-with-windows) off and on again.

### Log

How much Trayward writes to its log file, `trayward.log`, for finding out what went wrong:

- **Off:** nothing.
- **Errors** (the default): what failed (the usage, MQTT, a push, the web companion …) or takes far
  too long (the system monitor's readings on a busy PC), once until it changes, and crashes with
  their place in the code.
- **Info:** also what works again, and tools given up on because they didn't finish.
- **Debug:** also each time the usage is asked for, and each tool Trayward runs to read something
  (`git`, `glab`, `gh`, `gpg`, `wsl`) with how long it took.

Unless it's off, each start and end is written too, and a start says when the run before it didn't
end properly. The file is next to `trayward.exe`, or in `%LOCALAPPDATA%\Trayward` when that folder
can't be written to. **Open** shows it. It holds no tokens, sessions' names, projects or texts; an
error can name a server you set up, and is in the app's language where the settings show it too. A full log (1 MB) becomes `trayward.old.log`, replacing the one
before. Nothing is sent anywhere: to report a problem, look through it and attach what matters.
Details: [Log](how-it-works.md#log).

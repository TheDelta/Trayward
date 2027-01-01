# How Trayward works

Where every number comes from, and what Trayward does to get it. Everything described here happens
on your PC; the network requests go to `api.anthropic.com` (only when Claude Code is used on the PC),
once a day to `api.github.com` for the update check, and only if you switch them on to GitLab and
GitHub (merge requests and Copilot's monthly limit, through `glab` and `gh`), OpenAI (Codex's
current limits, through `codex`), your push service (away
mode) and your MQTT broker.

- [Limits](#limits)
- [Sessions](#sessions)
- [Claude Code hooks](#claude-code-hooks)
- [Switching to a session in VS Code](#switching-to-a-session-in-vs-code)
- [Switching to a session in a terminal](#switching-to-a-session-in-a-terminal)
- [Statistics](#statistics)
- [Weekly budget and pace](#weekly-budget-and-pace)
- [System monitor](#system-monitor)
- [GPG key timer](#gpg-key-timer)
- [Live view](#live-view)
- [Sounds](#sounds)
- [Codex](#codex)
- [Copilot](#copilot)
- [Session mailbox](#session-mailbox)
- [Your own extensions](#your-own-extensions)
- [CI runners and pipelines](#ci-runners-and-pipelines)
- [Merge requests and pipelines](#merge-requests-and-pipelines)
- [Away mode](#away-mode)
- [MQTT and Home Assistant](#mqtt-and-home-assistant)
- [The web companion](#the-web-companion)
- [Update check](#update-check)
- [Updating itself](#updating-itself)
- [Log](#log)
- [Taskbar placement](#taskbar-placement)
- [Source code map](#source-code-map)

## Limits

The numbers come from `GET https://api.anthropic.com/api/oauth/usage`, the endpoint behind Claude
Code's `/usage`, and the plan name from `/api/oauth/profile`. They are not public APIs and may
change.

**Fable's own limit** (Settings → Providers → **Fable limit**, on by default) comes from the same
answer: its `limits` list has an entry of the kind `weekly_scoped` whose scope is the model "Fable",
with the percentage used of Fable's own limit, and `weekly_scoped_shares` says how much of the weekly
limit that is ("up to 50 %", `allowance_percent_of_weekly`). Plans without it have no such entry,
and nothing shows. The flyout shows it under Weekly, the tooltip as a "Fable" row.

**Without Claude Code** (no `~/.claude` folder, or none at `CLAUDE_CONFIG_DIR`) nothing is
asked: no request goes to Anthropic, no error shows, and the flyout, the widget and MQTT leave
Claude's limits out (the widget shows Codex's or Copilot's instead). The folder is looked for again
with each refresh.

**With Claude Code switched off** (Settings → Providers) nothing is asked either, an answer still on
its way is dropped, and its session lists, transcripts, WSL distributions and hook messages aren't
read. Its readings and kept statistics stay in place for when it's switched on again.

Trayward only **reads** Claude Code's login (`~/.claude/.credentials.json`) and never writes it.
Claude Code renews the login while you use it. When the saved login has expired, Trayward keeps the
last numbers (a limit that has reset since counts as 0 %) and catches up once Claude Code has
renewed it. Usage is fetched every 2 minutes by default (1 to 15 in the settings); the refresh
button rests 15 seconds after each use because the endpoint is rate-limited.

## Sessions

Every 2 seconds (5 or 10 in the settings) a background thread reads the list of running sessions
Claude Code keeps in `~/.claude/sessions/<pid>.json`: session id, folder, and whether it is busy,
waiting for you or idle (`shell` is idle too: a command started in the background still runs, the
session's own or a subagent's; the flyout says "shell" with the background work, when the
transcript shows no command of its own running). One that waits with the dialog of your own slash
command open (`"waitingFor": "dialog open"`, e.g. `/config`) doesn't count as needing you; a few of
Claude Code's own dialogs are listed the same way, and only show with Claude Code hooks on.
Sessions in WSL are read the same way from
`\\wsl.localhost\<distro>\home\<user>\.claude`, but only for distributions that are already running
(`wsl --list --running`), since opening a stopped one would start it; whether their process still
runs is checked in `/proc`. New distributions are looked for every 15 seconds, and `wsl` is asked
before every reading of one, so a distribution you stop isn't started again by the next one. When
`wsl` can't be asked, nothing in WSL is read that time. A distribution with sessions is read every
time; one without is only looked into every 30 seconds: WSL stops a distribution about 15 seconds
after its last process ended, and looking into its files counts as use, so read every 2 seconds an
unused one would never stop. The first session in a distribution that had none can therefore take
up to 30 seconds to show.

The transcripts (`~/.claude/projects/<folder>/<session>.jsonl`) give the title (the `ai-title` /
`custom-title` entries, as in the VS Code tab), the model, the context size, the tokens written and
when the prompt cache expires (the last request plus the cache lifetime it asked for,
`promptCacheRequested`: 5 minutes or 1 hour). They are read incrementally: only new lines. The VS
Code window name is the fixed start of `window.title` in the workspace's `.vscode/settings.json` (or
your user settings), else the folder name.

**Background work (👀).** A session can finish its turn but leave something running that will wake
it up again: a command started with `run_in_background` or moved to the background while it ran (it
took longer than its time limit, or a message arrived), a `Monitor`, a background agent, or a
`ScheduleWakeup`. The transcript shows when each starts ("Command running in background with ID
…", "Monitor started (task …, expires in 30m …)") and when it ends (a `<task-notification>` with a
status, or `TaskStop`), so the flyout lists what is still running under the session. Monitors and
wake-ups end at their time at the latest; work started before the session's Claude Code process
(from an earlier run) doesn't count.

**Running agents.** A badge before a session's state counts its subagents, whatever the state: a
turn can end ("Done") while background agents keep working. The count is the larger of what the
hooks say (`SubagentStart` / `SubagentStop`; a `SessionStart` drops agents of an earlier process)
and what the transcript says (`Agent` calls without a result yet, plus background agents still
running). Every `Agent` call can run in the background: forks (`subagent_type: "fork"`) do without
`run_in_background` in their input, so the call's result decides ("Async agent launched … agentId:
…"); a background agent ends with a `<task-notification>` for that id. A hook event sent while
Trayward isn't running is lost, so an agent whose `SubagentStop` never arrived would count forever:
the transcript corrects that. An agent it shows ended (a notification with a status for its id, or
a result naming its `agentId`) is dropped from the hooks' count.

**How many work.** Next to "Sessions" the flyout says how many stand how, with the running subagents
of all of them: "1 needs you · 2 working + 3 subagents · 1 done" (`flyout_text::counts`); the tooltip
says the same without the idle ones, and so does the flyout when it doesn't fit. A subagent counts there also when its session is done or needs
you ("1 subagent working · 1 done"). It counts the sessions the flyout lists, those behind "+3 more"
too. Codex's and Copilot's subagents aren't known.

**Archived sessions.** Sessions you archived in the Claude Code extension are left out, and come
back (faded, with an "archived" tag) only when they need you: an archived session still runs, and
messages from other sessions or its background tasks make it work on its own. With **Hide archived
sessions** off they're always listed, faded. The extension keeps the archived ids in VS Code's
global state (`hiddenSessionIds` in `%APPDATA%\Code\User\globalStorage\state.vscdb`), which
Trayward reads read-only with the system's own SQLite library (`winsqlite3.dll`, which ships with
Windows; `libsqlite3.so.0` on Linux, under `~/.config/Code`); a session that starts later takes the last ids read, so it doesn't show for a moment first.

**Hidden sessions.** The **×** on a session hides it until you write in it (a prompt of your own, from
the `UserPromptSubmit` hook or the transcript) or it needs you. Turns that don't come from you don't
count: messages from other sessions (`origin.kind: "peer"`, `promptSource: "system"` in the
transcript, "Another Claude session sent a message" as the prompt), task notifications and system
notes. Hidden ids are kept for 30 days after their session's process ends, so a resumed session
stays hidden. "Show N hidden sessions" at the bottom of the flyout brings all of them back.

**Seen.** A finished session stays "Done" until you look at it: by clicking it in the flyout or on
its bubble, by right-clicking it in the flyout or its bubble, by hiding it, or
by having its VS Code window in front for 2 seconds after it finished. Trayward checks the window in
front once a second (`GetForegroundWindow` and its title, which Windows keeps without asking VS
Code). A VS Code title starts with the window's name (or names the folder, in VS Code's default
title), and names the active editor: when that is the session's tab, the title has its
conversation title. So a window marks the session whose conversation its title names, or else the
only finished one in that window; with several and none named, it marks none, since which tab you
looked at isn't known. Sessions in a terminal are only marked by a click (or a right-click on
them or their bubble). So "Done" means: finished,
and you haven't looked yet. A finished session stays in the list above "Recent" for 65 minutes
after it finished or, when you looked at it later, after you looked at it.

**Context getting full.** The context's share of the model's window: 1M tokens from the 4.6
models on (and `[1m]` variants), 200k before. Claude Code compacts the conversation automatically
about 33k tokens before the window is full (seen in `compact_boundary` entries: at about 967k of
1M). From three quarters of the way there, a session's row says "Context 80% full"; from 90% it
turns red: "compacts soon".

**Long lists.** The flyout shows the first 12 sessions (8 of them active); **+N more** shows all of
them and **Show fewer** goes back. When the flyout wouldn't fit on the screen, the list scrolls with
the mouse wheel; when the rest alone is too high for it, everything under the header scrolls.

**Two columns.** The pane button in the flyout's header makes it wide: the sessions get a column of
their own beside everything else, with room for longer titles and twice as many rows (24, 16 of them
active) before **+N more**. Each column scrolls by itself, the one under the mouse. The same button
goes back to one column; on a screen too narrow for two it isn't there, and one column shows.

**Collapsed sections.** A click on a heading in the flyout (each of Claude's limits, Codex, Copilot,
your MRs and PRs, the mailbox, each of your own extensions) collapses that section to one line, and
another one expands it. The line keeps what matters most: a limit's percentage and when it resets,
how many requests are open and how many failed, how many messages are unread, an
extension's own numbers when its first row has them (`2 pending · 6 running` of a CI server), else how
many of its rows failed or need a look (nothing when all is well). Trayward remembers which are
collapsed, and whether the flyout is wide (`FlyoutCollapsed` and `FlyoutWide` in its settings).

All of these files are internal to Claude Code and undocumented, so Trayward reads them defensively
and skips anything unexpected. Sessions whose process has exited disappear. Without hooks, a
session that goes from busy to idle counts as done.

## Claude Code hooks

Optional. Turning on Settings → Sessions → **Claude Code hooks** adds
[hooks](https://code.claude.com/docs/en/hooks) to `~/.claude/settings.json` that run
`trayward.exe trayward-hook`:

| Hook                                         | Effect                             |
| -------------------------------------------- | ---------------------------------- |
| `SessionStart`                               | Session appears (idle)             |
| `UserPromptSubmit`                           | Working                            |
| `Notification` (permission prompt, question) | Needs you                          |
| `PostToolUse`, `PostToolUseFailure` (async)  | Back to working after you answered |
| `Stop`                                       | Done                               |
| `SubagentStart`, `SubagentStop`              | Running agents are counted         |
| `SessionEnd`                                 | Session disappears                 |

A tool event doesn't say whose it was. When one arrives while a session needs you, it may come
from other work running in parallel (a subagent, another tool call) with the prompt still open. So
if Claude Code's session list still says "waiting" a few seconds later, the session needs you
again, since when it first did.

The same for "working": a subagent running in the background (after its question was answered, or
resumed) sends hook events while the session itself waits for a prompt, and its end sends no
`Stop`. Claude Code lists a turn of the session's own as busy at once, so if a few seconds after a
hook said "working" the list still says idle (or `shell`), as it has since before (each process
that runs the session), the session is idle again, since the list's time; a turn it had finished
before shows as done again, and seen (you answered its subagent), and its running agents still show.

Events of runs without a user at them (`claude -p`, the Agent SDK; `CLAUDE_CODE_ENTRYPOINT` starts
with `sdk-`) are left out, as the list of sessions leaves them out.

The hook prints nothing and always exits 0, so it never changes what Claude does. It sends a small
message to the running app and is gone in a few milliseconds: on Windows a `WM_COPYDATA` to its
window, on Linux over a Unix socket in the login's runtime folder
(`$XDG_RUNTIME_DIR/trayward/hook.sock`, which only you can reach). Both ends check the other: the
app takes messages only from your own processes, and the hook sends only to a Trayward that runs
from its own program. With hooks, a turn
you interrupt with Esc (no `Stop` hook fires) shows as idle instead of done.

Turning the hooks off removes exactly these entries and nothing else. If the hooks name another
exe than the one that runs (it moved, or another copy runs), Trayward updates its own entries on
the next start. Sessions that were already open when the hooks were
added may only pick them up after a restart; until then the session list covers them.

## Switching to a session in VS Code

1. Claude Code's VS Code extension lists each window's workspace folders in `~/.claude/ide/*.lock`.
   The folder containing the session's working directory identifies the window. The extension
   sometimes loses these files while its windows stay open (seen when one window updates the
   extension and the others keep the old one). Without a lock, Trayward looks for the working
   directory, or the nearest folder above it, among the folders VS Code records for its windows
   (`windowsState` in its `storage.json`), and needs an open window whose title names it too. The
   window name is the folder name or the fixed start of `window.title`, as for the session list.
   Neither alone is enough: a title can name another folder of the same name, and the record can
   still hold a window just closed. Nothing found: the switch says so, rather than opening a new
   window.
2. Starting VS Code with that folder focuses the window that has it open. For WSL sessions it
   passes the window's `vscode-remote://wsl+<distro>/<folder>` URI instead.
3. `vscode://anthropic.claude-code/open?session=<id>` then makes the extension reveal the session's
   tab. The first time, VS Code asks whether the extension may open the URI; tick **Don't ask again
   for this extension**.

Step 3 opens a second copy of a session in whichever VS Code window is active, so it only runs once
the right window is in front. Multi-root workspaces can't be targeted this way and show a message
instead.

## Switching to a session in a terminal

A session started from a terminal on Windows has the Claude process's id in its session list.
That process's console is attached to for a moment (`AttachConsole`, by a helper: see below) to
find its window:

- **The classic console:** the console window itself comes to the front.
- **Windows Terminal:** the console is a pseudo console whose hidden window is owned by the
  terminal's window, which comes to the front. To pick the tab, Trayward gives the console a unique
  title for a moment, finds the tab showing it with UI Automation, selects it, and puts the old
  title back (within a fraction of a second; the tab's name may flicker).
- **A terminal inside VS Code** (or Cursor, Windsurf, VSCodium): its pseudo console belongs to no
  window. Trayward tells it by VS Code among the Claude process's parents (the shell, VS Code's
  terminal host, VS Code). It gives the console a unique title the same way. VS Code shows that
  title in two places UI Automation can see: the terminal's text area ("Terminal 3, `<title>`"),
  only while that terminal is shown, and its entry in the terminal list beside the panel ("Terminal 3
  `<title>`"), when the panel has more than one terminal. Trayward looks for either, first in the
  window named after the session's folder, then in all of VS Code's windows; that window comes to
  the front, a list entry is selected, and the terminal gets the focus.
  - **What it found is remembered** (the window and the terminal's number, while Trayward runs): when
    the title can't be seen next time (the terminal is hidden behind another one in a panel with a
    single list entry, or the panel is closed), the window it was in comes to the front.
  - **Otherwise** the window named after the session's folder comes to the front, without picking
    the terminal.

A session in a terminal in WSL is switched to through the Windows console that shows its Linux
terminal (how that one is found: [The web companion](#the-web-companion)).

What happens to a console happens to every process attached to it: when it closes (its tab or
window is closed), Windows ends them all, and gives a process no clean way to stay. So Trayward
doesn't attach itself. For the second or two of a switch it starts itself once more as a helper
(`trayward.exe trayward-terminal <pid> …`, see `terminal.rs`), which attaches, finds the window,
selects the tab or shows the terminal, writes one line saying what it found and ends. If the
terminal closes right then, only the helper ends with it, and the switch says the session has
ended. A process that ended meanwhile is told by its start time, so the helper never attaches to
another one that got its id. A Ctrl+C or Ctrl+Break in that console meanwhile is ignored by the helper. The argument is
Trayward's own and can change with any version.

## Statistics

The statistics window reads the session transcripts (Windows, and WSL when enabled). Every chart
shows its values on hover, tiles with a › open a list, and pages scroll. Claude Code sometimes
writes earlier lines of a transcript again later in the file: each reply (by its message id), tool
call (by its id) and prompt (by its line's `uuid`) counts once.

Days, weeks and the hours of the "when you work" map are local time, by the offset that applied at
each moment: over a range with a clock change, a day still starts at its own midnight (and is 23 or
25 hours long once).

- **Overview** for today, the last 7 or 30 days, or all time: sessions, projects and active hours;
  prompts, replies, tool calls, agents started, tokens written (subagents included), the share of
  input served from the prompt cache, failed tool calls, files changed, lines written and replaced,
  commits and web lookups; API value; turns, time working, median and longest turn; tokens
  written per hour, day or week; the weekly limits over their windows with earlier weeks in grey (Claude's
  and Codex's under each other, each with its sign and in its colour);
  when you work (prompts and replies by weekday and hour); projects (each opens its page), tools,
  shell commands and models (share and tokens written, subagents included) ranked; the sessions that wrote the most; the longest turns; common failures.
  With sessions of more than one agent (Claude Code, Codex, Copilot), **By agent** shows what each did.
  Sessions, projects, limits and weeks carry the signs of their agents, the flyout's: ✻ Claude Code,
  ⬡ Codex, ◈ Copilot.
- **Projects:** every project (a session's folder, whichever agent worked in it) with its path, its sessions,
  prompts, tokens written, API value, failed calls and when it was first and last used, the latest
  first, or sorted by any of these or by name. A project's page is the overview of its sessions for the chosen period, with its sessions
  where the projects are and, where the weekly limit is (the limit isn't a project's), its models:
  each one's share of the tokens written, tokens written and read (input and cache), replies and
  API value, subagents included. Its numbers don't open the lists of all sessions' calls and files.
  Folders are told apart by their whole path, those in WSL's own files by their distribution too. **Combine…** on a project's page counts other projects as part of
  it: one that was renamed or moved, or its own subfolders (those come first in the list). The project keeps
  its name and path; **Unlink** on the same page makes a folder a project of its own again. Only the statistics
  change, none of the agents' files: which folders belong together is in `projects.json` in
  Trayward's data folder (`%LOCALAPPDATA%\Trayward`, on Linux `~/.local/share/trayward`).
- **Weekly summary:** from Monday 08:00 local time, once per week, a bubble with last week's
  prompts, tokens written, API value and time working (Monday 00:00 to Monday 00:00, the
  same numbers as the overview for that range). It waits while it's quiet and isn't shown for a
  week without prompts; the week it was made for is kept in `state.json` (`summary_week`). A click
  opens the weeks. When it's due and what it counts are the core's (`alerts::summary_due`,
  `count_week`); the Linux app shows it as a notification.
- **Weeks:** every week with its sessions, prompts, tokens written, API value and the time the
  agents worked, and under its dates what each agent wrote (all its numbers on hover; weeks saved
  before the agents were told apart get them as long as their sessions can still be counted), the latest first (or sorted by any of those numbers, whose column is marked; the CSV
  follows). This
  week is counted as far as it is. A week that is over is saved in `state.json` (`weeks`, up to
  520 of them) when the summary is made or the page first shows it, so it stays as it was even
  when its transcripts and kept statistics are gone. A later count replaces what was saved only
  when it found more (a WSL distribution that wasn't running the first time). A week starts at
  its own Monday midnight, also when the clocks changed during it. **Reset periods** lists the
  weekly limits' windows instead, Claude's and Codex's in one list, each with its agent's sign: what each used, its busiest day, how many of its days went over
  their budgets, and its seven days as segments, filled as the flyout's weekly bar does (pointing
  at one shows what it used of its budget). The current window comes from the readings as far as
  it is; one that is over is saved in `state.json` (`limit_weeks`, up to 520) with its days as the
  daily budget split them then (`forecast::save_limit_weeks`), so it outlives the readings, which
  are kept for eight weeks. Sorted by use, busiest day or days over too; the CSV has each day's
  start, budget and use, and with both agents' weeks in it whose each is.
- **Starting context** (overview and per session): how big the context was at the first reply,
  before any work, and what makes it up. See below.
- **Agent map** (per session): the session and the subagents it started, as a tree; hover an agent
  for its type, model, tokens, tool calls, API value and how long it ran. Claude Code keeps each
  subagent's transcript in `<session>/subagents/agent-<id>.jsonl`, with `agent-<id>.meta.json`
  next to it (`description`, `agentType`, `finished` once it is done). An agent counts as running
  while it isn't finished and its transcript was written in the last 10 minutes. A session's
  tokens written and API value include its subagents; its prompts, replies, tool calls, files and
  turns are the main conversation's only, so each agent's own numbers are in the map. The map
  shows the first 12 agents; **Show all** shows the rest, and the page scrolls.
- **Per session:** the same numbers for one session plus how long it ran and its main model; the
  context size over time (compactions show as drops) and its peak against the model's window;
  its models (each one's share of the tokens written, tokens written and read, replies and API
  value, subagents included) and its agents summed up (how many it started and how many still
  run, their types and models, how long they ran in total and the longest, what they wrote and
  its API value; an agent runs from its first reply to its last, and agents side by side each
  count);
  tokens written per hour; the token mix;
  tools; the files changed most; and the disk space the session takes (transcript, subagent
  transcripts, saved tool output, file history), with buttons that open the project and the
  transcript folder (Explorer is only shown a folder that exists on a drive or in WSL, never
  another PC's share).
- **Tool calls:** every call with its time, tool and what it worked on (command, file, pattern,
  URL); failed ones with their error, calls you declined or a permission check blocked in amber.
  Filter by failed, by tool or by kind of failure; hover a row for the full text. A long list
  shows its first 2,000 rows (search or filter to narrow it down); the CSV has all of them.
- **Files:** every file read or changed, with edits, lines written and replaced, reads and when.
  A call that failed, was declined or was blocked counts as no change and no read.
- **All sessions:** every transcript, including past sessions and ones archived in the extension.
  The sessions tile of a period opens the list of that period's.
- **Storage:** the size of each of Claude Code's folders and of each project's transcripts, and of Codex's folders.

Main numbers of the overview are compared with as long a time right before (today with yesterday
until the same time, 7 days with the 7 days before, 30 with 30): ▲ or ▼ and the change, more on
hover.

Lists can be searched (just type; Backspace deletes, Esc clears, Ctrl+V pastes), sorted (click the
selected sort again to reverse it) and exported: **CSV** saves what the page lists, search applied,
to your Downloads folder, with commas between the columns whatever the PC's region (a spreadsheet
that expects `;` imports it as comma-separated).

**Resume command** on a session's page copies `cd <folder>; claude --resume <id>`
(`codex resume <id>` for a Codex session, `copilot --resume <id>` for a Copilot one), which continues the session in a terminal:
PowerShell for a Windows session, the shell in the distribution for a WSL one, the shell on Linux
(`resume.rs`). A folder with spaces or other special characters is put in single quotes, so
nothing in its name is expanded or run when the command is pasted.

**API value** prices every reply with its provider's API prices for its model: input, output, cache
reads, and cache writes at 1.25× input for 5 minutes or 2× for an hour (the transcript says which).
OpenAI's requests of more than 272k tokens cost 2× to read and 1.5× to write. A model without a
public price (Codex's `codex-auto-review`, Copilot's) counts as $0.
It shows what the usage is worth, not what a subscription costs. Prices of older models are
approximate.

**Turns** run from a prompt to the last reply or tool call before the next prompt, or to the first
pause of 30 minutes (later activity was set off by something else, such as a background task
reporting back). They include time Claude waited for your answers. Summaries that continue a
conversation after compaction are not prompts.

**Starting context and setup.** Before the first prompt, Claude Code writes what it loads into the
transcript as `attachment` entries: `skill_listing` (skills, with a count and names),
`deferred_tools_delta` (tool names; MCP tools are `mcp__<server>__<tool>`),
`mcp_instructions_delta` (MCP servers' instructions), `agent_listing_delta` (agent types),
`instructions` (CLAUDE.md, AGENTS.md and rules files; `AutoMem` is auto memory's index, MEMORY.md)
and `prompt_snapshot` (the system prompt). The starting context is the first reply's context
(exact). Its parts are estimates: each listed part's characters divided by four. The rest, the
first reply's context minus those, is mostly the built-in tools' definitions, which the transcript
doesn't list; in practice it is the largest part (about 35k of 47k). The **Setup** card counts
skills, MCP servers and their tools, agent types and instruction files, and whether the memory
index was loaded; the counts follow later changes in the session (an MCP server that connects
late). Memory files are counted on disk: the `.md` files in `projects/<folder>/memory` other than
the index, for the session's project, or for all projects on the overview, whose card shows the
latest session's setup. Older transcripts have none of this and say so.

**Common failures** group failed tool calls by the program or tool and the first telling line of the
error, with numbers and paths left out.

When a project moved, Claude Code keeps a copy of its transcripts in the old project folder; only
the latest copy of each session counts.

**Performance.** Tool results make transcripts large, so only failed ones are parsed; the rest are
skipped by a quick text check. Transcripts are read in 4 MB chunks on a low-priority background
thread; each file is read once and later only what was appended. Ten minutes after the window is
closed everything read is released again, and a restart has nothing in memory either. So that the
next time doesn't start over, a session's kept statistics (below) say how far its transcript was
read: reading goes on from there, and only what was written since is read. On about 3 GB of
transcripts the first "all time" view ever takes 5 to 10 seconds, with kept statistics later ones
under a second, and reopening it while it's in memory about 100 ms. Without kept statistics every
first view after a pause reads everything again. While it reads, the page says how many sessions
are done. Folder sizes are cached for 5 minutes.

**Kept statistics.** Claude Code deletes transcripts after `cleanupPeriodDays` (30 days by default),
and their statistics would go with them. With Settings → Sessions → **Keep statistics** on (the
default), a minute after start and then every 6 hours Trayward saves the numbers of every session
that changed (and hasn't changed for 5 minutes) to `%LOCALAPPDATA%\Trayward\kept\<windows or
wsl-distro>\<session id>.json`: the session's title and folder, the prompts' starts, replies with
their tokens and models (no text), tool calls with what they worked on (the command, file, pattern or
address, up to 200 characters) and their error (up to 300), and the subagents' replies (tokens and
models). So a kept file holds parts of what you asked and ran, not the conversation itself: no
reply text and no tool output. Once a
transcript is gone, the session counts from its kept file everywhere in the statistics; its page
says "transcript deleted, statistics kept" and has no resume command. Switching the option off
deletes the folder.

A kept file also says where reading stopped, so that it can go on there (see Performance):

- **How far the transcript was read** (`offset`, in bytes), a check of the 256 bytes before that
  (`mark`), what was already counted (ids as numbers, since Claude Code writes lines again), and
  each subagent transcript's name, time and size. Reading goes on from a kept file only when the
  bytes before `offset` are still the same; a subagent's transcript that changed is read again.
- **Its time** is when the session was last written (its transcript or a subagent's), so an
  unchanged session isn't saved again. The statistics window writes a kept file too: the first time
  it reads a session, and again once 4 MB of its transcripts are new.
- **Which version counted it** (`parser`, the number `stats::PARSER`). When a version counts
  transcripts differently (a fix, or something new it reads), that number goes up, and every kept
  file with another number is made again from its transcript. A session whose transcript is
  already gone keeps the numbers it was last counted with.

A WSL distribution that isn't running can't be read without starting it. Its sessions count from
what was kept of them, and show like ones whose transcript is gone, until it runs again.

## Weekly budget and pace

The weekly bar in the flyout is split into the seven days of the limit's window, with today
outlined. Days run from local midnight (`forecast::day_spans`); when the limit resets at another
time, the shorter of the window's first and last pieces joins the day next to it, so there are
always seven days of 12 to 36 hours, named by the calendar. Settings → Limits → **Weekly bar**
chooses how they look:

- **Days** (the default): seven equal parts, each filled by what its day used of its budget, green
  within it and yellow over it (red on a week that runs out); today is yellow too once it's ahead of
  its pace, or while this week's pace uses the limit up before the reset (pointing at it says when). A soft fill and a small marker show how much of today has passed.
- **Budgets**: the bar is the weekly limit, filled to its percentage. Each day is as wide as its
  budget (the days before today as wide as what they used); the soft fill and the marker show where
  today's budget, spread over the day, would be now. Each day is coloured by itself, as in Days
  (`flyout_text::day_tone`), not by the week's pace: a day after one that overspent is green while it
  keeps to its own budget (today only while the limit lasts until the reset). The week's pace has its colour in the forecast line under the bar.

The flyout's title, "Usage", opens claude.ai's usage page in the browser. That page also shows
what the usage endpoint doesn't report, such as the limit resets that are available: the endpoint
Trayward reads has no field for them (checked 2026-11-15), so the flyout doesn't show them.

**Each agent's week is its own** (`limits.rs`): Claude's and Codex's limits each have their own
settings (daily budget, warnings, free again, the simulated 5-hour limit), readings and saved weeks,
and the same sums are made of each. Codex's readings are what its files say of its limits, at
the time they say it, or what it answers when asked (Current Codex limits); a report that's only
repeated is no reading. They start when Trayward first sees them, so in the first week the days before
that have no use of their own. In `state.json` Claude's are `history` and `limit_weeks`, Codex's
`codex_limits`; a warning given about Codex has `codex-` in front of its key in `warned`.

**Its colour says how the week goes** (`forecast::Plan::standing`), for the bar and the percentage:

- **Green:** at or under an even pace (up to 1 % over it counts as on pace).
- **Yellow:** over an even pace: slow down. Also when today is over its own pace
  (`forecast::Plan::today_over_pace`: more than today's budget spread over its hours so far, again
  with 1 % to spare), so a week that's on pace still warns on a day that goes too fast; and from
  80 % used, whatever the pace.
- **Red:** this week's own pace would reach more than 110 % by the reset, so the limit runs out
  well before it. Also from 95 % used.

In the taskbar, the weekly limit (`W`) turns yellow and red the same way; on pace it keeps its usual
colour. Above the bar, with one decimal:

- **Today**, next to "Weekly": what today used ("(Today: 5.2%)"), in yellow from 90 % of today's
  budget or over its pace, and in red over its budget.
- **Even pace**, on the right: the percentage next to where an even spread would be now
  ("14.5% of 15% even pace").

Below the bar, after the reset time, the **prediction**: this week's average use per day (what it
used since it began, or since a change of plan, over the time since), where it leads (about how
much will be used at the reset, or when 100 % is reached, in amber, if that comes first) and the
past weeks' pace to compare with: "Prediction: 7.3%/day · ~55% at the reset (past weeks: ~6%/day)".
In the week's first hours it goes by the past weeks instead, and says so. The pace warning
("Claude's weekly limit could run out early", once per window) waits for the week's own pace: the past
weeks' alone never set it off.

**Each day's budget** (Settings → Limits → **Daily budget**), by the day's hours. _Adaptive_, the
default: a day may use what was left of the week when it began, spread over it and the days after
it (on the first day, its hours' share of the week), so what a day leaves unused goes to the days
after it and what it uses beyond its budget comes off them. Days still to come get today's budget
(by their hours) until today ends: they change once a day, not with every reading. _Even_: a
seventh of the week, every day. **Own budgets** (the card's **Edit**): a weekday with a percentage
gets that much of the week, whatever came before it; the days without one share what's left after
the set days still to come (`forecast::plan_with`), adaptive or even, by their hours. The weekday
is the one of the day's middle, as its name is. What a day began with comes from the readings Trayward keeps (the last one before the
day began); when there's none, from the day's first reading, so a day Trayward started in counts
from then.
Pointing at a day shows its name, with when it runs if that isn't midnight to midnight ("Sat
(02:00 – Sun 00:00)"); its budget; what it used (from the readings before and after it) and how that
compares, in one line: "Used 12.0% (1.1% under its budget)", green within its budget, red over it;
today's with what's left for today, in yellow when it's over its pace, with how far ("Over pace:
1.3% more than even by now"). Then what the days so far saved or overspent together: how far the
week was under or over an even spread when that day ended ("Week after this day: 3.0% under pace";
today: "Week so far", by now), from the week's percentage then (`forecast::Plan::week_after`). A day
over its budget that the days before had saved enough for adds ", evened out". With adaptive
budgets the days' own differences don't quite add up to it: what a day saves already raises the
budgets after it. A day that used more than its budget has its name in
yellow; today also gets a yellow outline, and on a week that's on pace its part of the bar turns
yellow. Today over its pace looks the same. The tooltip on the taskbar says "over pace" in its
Today row and shows the Weekly row in yellow.

**Today's limit** (`D` in the widget) is what today used as a share of today's budget: over 100 %
it's yellow, and over today's pace too. It takes turns with the 5-hour limit (or the plan's name on Ultra) in the widget's
second row, every 10 seconds by default (Settings → Taskbar → **Take turns**: off, 5, 10, 20 or
30 seconds). The widget is as wide as the wider of the two, so the turns don't move it. The tooltip
always has a "Today" row: "2.1 % of 14 % daily budget", in yellow with how much is over once
today used more than its budget.

**A change of plan.** The limit is a percentage of the plan's limit, so after an upgrade the same use
is a smaller percentage, after a downgrade a bigger one. Each reading keeps the plan it was taken
on, and readings of another plan, or from before the percentage fell within its window (by more than a point: Codex's goes back and forth by one), aren't
compared with today's: today's use and budget count from the first reading on the new plan, the
days before it show no use, and the pace leaves the jump out. The plan's name is asked for every
few hours; a fall of the percentage, or a rise of more than 10 points between two readings, asks
for it with the next refresh.

The usage endpoint only reports the current percentage, so Trayward keeps its own history: every
reading that changed, and an unchanged one at most every 15 minutes, kept for eight weeks in
`state.json`. This week's pace
appears once six hours of it have passed, the past weeks' once a few hours of them were recorded.

**Limit warnings.** With bubbles on, a bubble warns once per limit window when the weekly limit
reaches 80 % and 95 %, when the 5-hour limit reaches 90 %, and when your pace would use up the
weekly limit before it resets. Clicking it opens the flyout. Which warnings were shown is kept in
`state.json`, so a restart doesn't repeat them.

**Simulated 5-hour limit** (Settings → General, off by default): on plans without a 5-hour limit,
Trayward simulates one from the same history. Like the real limit, a window starts with the first
use after the previous one ended and lasts five hours; its "limit" is a day's share of the weekly
limit (100 % ÷ 7).

## System monitor

Optional, off by default (Settings → Extensions → System monitor, one switch for all of it, which adds
its page; switched on the first time, it starts with CPU and memory): CPU, memory, GPU, network and disk use in the widget, each
switched on its own (switching the monitor off keeps which ones), network and disk in a left column, CPU, memory and GPU in a
right one, with a faint graph of the last 30 seconds behind each value. Read once a
second while anything is on, and nothing at all while everything is off. The performance counters
of the GPU and of the disk are each read on a thread of their own and join the other values once
they're there: on a busy PC with many processes, collecting the GPU's can take many seconds, and no
other value waits for it. A value that can't be read stays as it was, on Windows and on Linux: from 5
seconds on it's shown as an old one (grey in the widget, with a `~` on Linux, and the tooltip says how
long ago it was read), after 10 minutes, or if it was never read, as "–". The threads run at normal priority,
or they'd hardly get to run while every core is busy, just when the numbers matter:

- **CPU:** `GetSystemTimes`, busy time against all time since the last second.
- **Memory:** `GlobalMemoryStatusEx`, physical memory in use: as a percentage or in GB (1024³
  bytes, as Task Manager counts them).
- **Network:** `GetIfTable2`, the byte counters of hardware adapters that are up; their filter
  copies and virtual adapters (Hyper-V, WSL) are left out, or traffic would count twice. Bytes per
  second, up ↑ and down ↓; the graph is scaled to the busiest second shown.
- **Disk:** the performance counter `\PhysicalDisk(_Total)\% Idle Time`; busy is the rest, like
  "active time" in Task Manager. Or the read (R) and write (W) rates per second
  (`Disk Read Bytes/sec`, `Disk Write Bytes/sec`), in a column of their own.
- **GPU:** the performance counters `\GPU Engine(*)\Utilization Percentage`, one per process and
  engine: summed per engine, the busiest engine, as Task Manager shows it. Or the video memory in
  use, in GB: `\GPU Adapter Memory(*)\Dedicated Usage` of the graphics card with the most memory.
  The cards and their sizes come from DXGI, which only lists them: no device is created, so no
  graphics driver is loaded into Trayward.

The widget's tooltip shows every value switched on in detail, whichever way the widget shows it:
memory and video memory as used, size and percentage, the disk as busy time, read and write rates,
network sent and received. It updates every second while it's open, and keeps its size: it grows at
once, but shrinks only when its content has been clearly smaller (more than a few pixels) for 3
seconds, so rates that change every second don't make it jump.

Values keep a fixed width so the widget doesn't move every second; from 90 % a percentage (or
memory in GB that full) turns amber, from 95 % red.
The demo shows made-up values.

## GPG key timer

If git signs commits with GPG (`commit.gpgsign`), a thin line along the bottom of the widget and a
row in the flyout show whether the signing key is unlocked and about how long it stays so (on Linux, a
line in the menu). gpg-agent only says
whether the passphrase is cached (`KEYINFO`), not for how long, so Trayward estimates it from the
agent's settings (`default-cache-ttl`, restarted by every signature, and `max-cache-ttl`, counted
from unlocking), when it saw the key get unlocked, and the last signed commit in the repositories of
your sessions: the newest commit, amend, merge, cherry-pick or rebased commit in `.git/logs/HEAD`
(checkouts, resets and fast-forwards sign nothing). When it saw the key get unlocked is kept in
`state.json` with the agent's process id, so a restart of Trayward doesn't lose it; a new agent has
forgotten the passphrase anyway. A key that was already unlocked when Trayward first looked, with nothing
saved, can't have been unlocked before the agent started: it says "stays so for at least …" counted
from then. Signatures it can't see (another repository, a tag) can make the key
stay unlocked past the estimate; then it says "for now".

Trayward only asks: it uses the GnuPG git is set up with, asks the agent every 30 seconds
(with `--no-autostart`, as every GnuPG tool it runs, so it never starts an agent), and stops any of GnuPG's tools that
take longer than 5 seconds, so a stuck agent can't hold up the rest of the app. It never signs and
never asks for the passphrase.

The setup is looked up in this order, and the card in Settings → Extensions names the first step
that fails: git in `PATH`; `commit.gpgsign` true and `gpg.format` unset or `openpgp`; GnuPG's tools
next to git's `gpg.program` or in `Program Files\GnuPG\bin` (on Linux `/usr/bin` or `/usr/local/bin`);
the signing key's keygrip
(`gpg --list-keys` for `user.signingkey`, else the first secret key that can sign, or, while no
agent runs, the key of git's `user.email`); the agent's
answer to `KEYINFO`. The setup is looked up again every 10 minutes, the agent asked every 30
seconds. While the timer is off, nothing is run: git and GnuPG are only looked for, in `PATH` and
`Program Files`, every 10 minutes.

## Live view

The live view (an extension, off by default) shows what one session's agent writes, as
it writes it. Its entries come from the session's transcript, the same file the session details
read, by `core/src/live.rs`:

| Entry     | From the transcript                                                                                                                                                                                                                                                                                                    |
| --------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Prompt    | A `user` line that is a prompt of the user's own (as for the last prompt: no task notifications, other sessions' messages or summaries)                                                                                                                                                                                |
| Reply     | The `text` blocks of an `assistant` line; blocks of the same message, written as lines of their own, join one entry                                                                                                                                                                                                    |
| Tool call | A `tool_use` block: the tool and a one-line summary from its input (the command for Bash and PowerShell, `file_path` for Read, Edit and Write, the pattern for Grep and Glob, the address for WebFetch, the query for WebSearch, the description for Agent, the question for AskUserQuestion; nothing for other tools) |
| Result    | The `tool_result` with the call's id: an error or not (`is_error`), and its first 20 non-empty lines                                                                                                                                                                                                                   |

Thinking, Claude Code's own notes (model `<synthetic>`), subagents' lines (`isSidechain`) and every
other kind of line are left out. A line written again (Claude Code does that) counts once, by the id
of its call, its message and text, or its prompt line; a line more than 10 minutes older than the
newest one read is such a repeat from before where reading started. A line still being written waits
for its end. Every text is cut at a character, never inside one, and only where it's long: a prompt
or a reply to 20,000 characters (nearly every one stays whole, so what the agent wrote can be read in
full), a call's summary (its whole command, with its lines) to 4,000, its result to its first 20
lines of 500 characters each. The feed keeps the last 300 entries, and fewer when their texts
together pass 1 MB (the oldest go first): it's sent whole to a phone each time it changes. The PC's
window shows a call in short (one line of its summary, two of its result; Copy takes it whole), the
phone folds a long one to three lines with **Show it all**.

**A Codex session's** entries come from its file (`core/src/live/codex.rs`), with the same limits. In
newer files each step is an `item_completed`: `UserMessage` and `AgentMessage` are prompts and replies,
`CommandExecution`, `FileChange` (an entry per file), `McpToolCall`, `WebSearch` and the like tool calls
with their results. Items come only once a step is done, so what runs right now is the model's own call
(`function_call`, `custom_tool_call`), whose place its first item takes. In older files prompts and
replies are events, and the calls' own outputs are the results. Codex's dialogs aren't read: they're
answered in its terminal.

**Answering from the window:** while the session waits for you and runs in a terminal (an
interactive Claude Code, on Windows or in WSL), the app reads the dialog its terminal shows as the web
companion does (`terminal::look_into`, `web/screen.rs`'s `dialog`; again every 3 seconds, since
another dialog may have come) and the banner shows what it asks, as the terminal shows it, and the
options a phone may pick too, as buttons. A click
has the helper press the option's number (`answer-here`: the same checks as a phone's answer, the
same dialog by its key and the option with its label, but not held back while the PC is in use,
since the click came from there); the dialog is read again after, and a bubble says so only if it
wasn't answered. It needs neither the web companion nor sending from the phone.

**Reading:** while the window is open, a thread of its own reads that one transcript (found as for
the session details; a WSL session's in its distribution): first its last 8 MB (the first line there,
cut, is skipped), then only what's added, through the same reader as the other transcripts
(`jsonl::Tail`). It waits for Windows to say something in the transcript's folder changed (a
second at most, half a second where the folder can't be watched), then reads; each time the feed
changed, it's handed to the window. A delay of a second or so. Closing the window, or opening
another session's, ends the thread; a feed it sent before it ended is dropped. A transcript written
anew is read anew. Nothing is kept: the feed is in memory while the window is open.

**Markdown:** prompts and replies are shown formatted, as Markdown (CommonMark with GitHub's
tables, strikethrough and task lists), read by the `pulldown-cmark` crate into a small document
(`core/src/rich.rs`: paragraphs, headings, list items with their bullet, number or box, code blocks
with their language, block quotes, tables, rules; text bold, italic, struck through, code, links)
that the window draws (`src/rich_view.rs`): code in Cascadia Mono (Consolas where it isn't
installed) on a background of its own, long lines wrapped rather than cut off; a table's columns as
wide as their widest cell, narrower in proportion when they don't fit, a cell's text wrapping in
its column. Each entry is read once, when it comes or its text changes (a reply's next text block
joins it), at most 20,000 characters of it. What it shows loads and opens nothing:

- **Images** are their alt text (or "[image]"), in italics, never fetched: an image's address could
  carry what a prompt injection wanted out of the PC.
- **HTML**, a block or inline, is text, shown as written.
- **Links** are underlined text in the accent colour; pointing at one shows its address, and a
  screen reader hears the entry's links as its help. Nothing opens them: a click does nothing.

Screen readers get each entry's text without the markup (an ordered list's numbers kept, a table's
cells by commas). Copy copies the text as the agent wrote it, Markdown and all. Tool calls and their
results stay plain text.

**Waiting for you:** while the session needs you (as its state in the flyout says), the window
shows a banner with what Claude Code's Notification hook said (with
[Claude Code hooks](#claude-code-hooks): e.g. "Claude needs your permission to use Bash"; kept in
memory only, and only while the session still waits since that notification) and the call it waits
on: the newest tool call without a result, when nothing but calls came after it.

**The demo** (`--demo`): the first session ("Checkout flow redesign") goes on while its live view is
open: a line is added to its transcript every few seconds, so the view moves.

## Sounds

The built-in sounds are synthesised (no audio files): soft bell, marimba and wood tones, a few sine
partials each with a short fade-in and a natural decay, about a second long and quiet. "Done" sounds
resolve (a rising fifth, a marimba landing on the home note, a major arpeggio); "needs you" sounds
stay open (two knocks, a single ping, a small unresolved step up). Custom sounds must be WAV files.
Sounds and bubbles skip the first seconds after start-up, so sessions catching up don't announce
themselves.

When one plays is the core's (`core/src/sounds.rs`): not while sounds are muted or notifications
snoozed, and a kind not again within 2 seconds, so several sessions done at once make one sound.
The Linux app follows the same rules and lets the desktop play the sound: from its sound theme (the
notification's `sound-name`), or a file (`sound-file`), one of the user's or one of the built-in
sounds, written once to `~/.local/share/trayward/sounds`; `suppress-sound` when there's to be none.

**Quiet times.** No sounds or bubbles while Windows says the user is busy (presenting, a full-screen
app or game: `SHQueryUserNotificationState`) or has **Do not disturb** on. Windows has no documented
API for Do not disturb; Trayward reads the quiet hours profile the shell publishes
(`NtQueryWnfStateData`, `WNF_SHEL_QUIETHOURS_ACTIVE_PROFILE_CHANGED`: 0 off, otherwise on), as other
apps do. Limit warnings aren't dropped meanwhile: they come with the next reading after the quiet
time. The levels they come at are set in Settings → Limits.

## Codex

When `~/.codex/sessions` exists (or `CODEX_HOME` points elsewhere), Trayward also reads OpenAI's
Codex CLI, every 3 seconds on its own thread, and only its files: no sign-in, no network (but for its current limits, if you switch them on).

- **Files:** Codex writes one JSON-lines file per session, `sessions/YYYY/MM/DD/rollout-*.jsonl`.
  Only days whose folder changed in the last 9 days are looked at (every 10 minutes all of them,
  and from then on the ones with a session still in use: a session that goes on for longer stays
  in its first day's folder), and of each file only the first
  64 KB (the session's id and folder, the first prompt) and the last 256 KB (the latest state):
  these files can grow to hundreds of megabytes. A file is read again only when it changed.
- **Limits:** the newest `token_count` record with `rate_limits` across those files: `primary` and
  `secondary`, each with `used_percent`, `window_minutes` (a window of up to 10 hours is the
  5-hour one) and `resets_at` (older versions: `resets_in_seconds` after the record). The plan comes
  from `plan_type`. They're as of the last time Codex was used; once a window's reset time has
  passed, it counts as unused.
- **Current limits** (off by default, `codex_ask.rs`): Trayward starts `codex app-server`, sends it
  `initialize`, `initialized` and `account/rateLimits/read` (JSON-RPC, a line each), and closes its
  input once the answer is there, at which it ends. Codex asks OpenAI with its own login; Trayward
  doesn't read that. Every 5 minutes and with a refresh by hand; after failures later each time, up to
  30 minutes. The answer counts while it's newer than what the files say.
- **Sessions:** files changed within a day. Codex records when a turn starts and ends
  (`task_started`, `task_complete`, `turn_aborted`): working in between, however long a command
  takes, then done, and idle after an hour. While Codex keeps a file open, Windows may leave the
  file's time as it was, so the time in its latest line counts too. A turn that's quiet while no process has the file open
  any more ended with its Codex. Older versions don't record turns: written to in the last 15
  seconds or a tool at work counts as working, a reply after the last prompt as done.
- **"Needs you" only with hooks:** Codex doesn't record that it waits for an approval, and Trayward
  doesn't guess it: a command that takes long looks the same.
- **Codex hooks** (off by default, `tracking/codex.rs`, `codex_heard.rs`): entries in
  `~/.codex/hooks.json` that run `trayward.exe trayward-hook codex` for `UserPromptSubmit`,
  `PermissionRequest`, `PostToolUse`, `Stop` and `Interrupt`. Codex hands the command to the session's
  shell; a path with spaces goes through `cmd /d /c call "…"`, which cmd and PowerShell read the
  same. The hook sends the session's id (and its subagent's), the event, the time and a number made
  of the tool call, which tells it from others; never a prompt or a command. It prints nothing and
  exits 0. An event has the files read at once, which stay what counts:
  - `PermissionRequest` shows "needs you" until that same call is through, the turn ends, or the file
    has a later prompt or request to the model (5 seconds later: the request that asked says its
    tokens around then). For a subagent's, its own file says so. Codex runs this hook also when its
    own reviewer answers, so it counts only while `approvals_reviewer` isn't one.
  - The others say a moment sooner what the file says too; after 30 seconds only the file counts. A
    subagent's say nothing of its session.
  - Codex runs a hook only once its user trusted it, kept in its `config.toml` (`[hooks.state]`) by
    the hook's place and a hash of it. Trayward only reads whether those of its hooks are right as
    they are now (or a hook told something, which says it runs), to say what's missing. It changes
    its entries where they are, so the user's own keep their places, and at the start only when the
    exe they name is gone.
- **Codex's helpers** (its automatic reviewer, subagents) have files of their own that name the
  session they work for (`parent_thread_id`). They aren't listed as sessions; their limits count.
- **Statistics** (`codex_stats.rs`): every session file, in `archived_sessions` too, read whole but
  for the lines that can't count (outputs and pictures, most of a file). Newer files have an
  `item_completed` per step: prompts, commands with how they ended, changed files with their diff,
  MCP tools, web searches; older ones the model's own `function_call`s. Tokens and the model come
  from `token_usage_record`, in older files from `token_count` (a count repeated with new limits
  counts once). Steps that name another thread were copied from the session a fork came from and
  count there. Helpers count as their session's agents, a session's name comes from
  `session_index.jsonl`. Nothing of it is kept: Codex doesn't delete its files.
- **Prompt cache:** Codex's files don't say when it runs out. Codex asks OpenAI for no lifetime of its
  own, so OpenAI's default holds: at least 30 minutes after the last request that used it
  ("typically" with models before GPT-5.6). The timer counts that down from the session's last request
  (the last `token_count` with tokens) and warns as for Claude Code. At its end it disappears instead
  of saying "expired", since OpenAI may keep a cache longer. A session with another provider's model
  (`model_provider`) has no timer.
- **In the taskbar:** a second block with Codex's limits (on a plan without a 5-hour limit, such as
  Pro, the plan's name is in its place), each block with a small mark (✻ Claude,
  ⬡ Codex; plain symbols, not logos). Its colours and today's limit go by Codex's own week, as Claude's do by
  Claude's. With both agents on, Settings → Providers picks All, Claude or Codex; with one of them switched off,
  the widget shows the other's.

**Switching to a session:** its files don't say which terminal runs it, but Codex keeps the session's
file and its lock (`thread-writer-locks/<id>.lock`) open while it does. Windows names the process that
has them open (the Restart Manager, only asked), and from there it's the same as for a Claude Code
session in a terminal. Codex keeps
writing its terminal's title (a spinner), over the one Trayward marks a terminal with for a moment: such a
terminal is found by its own title without the spinner, when it's the only one with it. A session no Codex has open can't be switched to.

## Copilot

When `~/.copilot/session-state` exists (or `COPILOT_HOME` points elsewhere), Trayward also reads
the sessions of GitHub Copilot's agent, every 3 seconds on its own thread, and only its files: no
sign-in, no network. The Copilot CLI and the agent in VS Code write the same files.

- **Files:** a folder per session, `session-state/<id>/`, with `events.jsonl` (one event per line,
  appended as it happens; only what was added is read, and event types Trayward doesn't use are
  skipped without parsing), `workspace.yaml` (the folder and the session's name, which is the
  title) and `inuse.<pid>.lock` for the process that runs it.
- **Which sessions:** those whose lock names a running process and whose events changed within a
  day. Locks of ended processes stay behind, and a pid can be reused, so the process must have
  started before the lock was written. A session that was shut down (`session.shutdown`) isn't
  listed until it's resumed.
- **State:** a turn runs from `assistant.turn_start` to `assistant.turn_end` or `abort`: working.
  While the tool `ask_user` has no result, or a `permission.requested` has no
  `permission.completed`: needs you. A turn that ended: done (after 2 quiet seconds, since an
  answer can take several turns), idle after an hour. Unlike Codex, nothing is guessed from a tool
  that takes long.
- **Model and context:** from `session.usage_record` (the request's input tokens, cached parts
  included), before the first one from `session.auto_mode_resolved` or `session.model_change`.
- **The monthly limit** isn't in the files: Copilot keeps its quota readings in memory. With
  Settings → Providers → Copilot → **With limit**, Trayward runs
  `gh api copilot_internal/user` every 5 minutes (and on **Refresh now**), with gh's own login
  (never Trayward's token for github.com, which is made for pull requests). After a failure it asks again a minute later, then
  waiting twice as long each time, up to half an hour. The flyout's "As of" is when GitHub last
  answered. From the answer's
  `quota_snapshots` it takes the premium requests when the plan has them, else the free plan's
  chat messages; a plan with neither limited shows none. The endpoint is undocumented. When
  asking fails, the last numbers stay and the settings card says why.
- **Where it shows:** a section in the flyout (what's counted, how many are left, the reset), a
  row in the tooltip, `copilot_monthly` in the MQTT state, and a block in the taskbar with the
  mark ◈: `M` with the used percentage, below it how many are left. With Codex on, the block
  shows when the taskbar shows everyone's limits (Settings → Providers → In the taskbar: All).
  In slim mode the limit joins the turns.

With the limit shown, a bubble warns when it reaches the weekly limit's warning level
(Settings → Limits) and again at 95 %, once a month each; one that had to wait (right after
start, Do not disturb, snoozed) comes once it may. In the taskbar's dots, Codex's and Copilot's
sessions count while they need you or work (not when done: nothing says you've seen them), and
the needs-you dot glows for them too; the MQTT state counts them the same way.

**Statistics.** Copilot's sessions are in the statistics like Claude Code's: the overview, the
list of all sessions (marked "Copilot"), a session's page, tool calls, files and the CSV. Their
`events.jsonl` is read into the same numbers: a prompt per `user.message`, a reply per
`session.usage_record` with its tokens (Copilot's input count includes the cached part, which is
taken out) and model, a tool call per `tool.execution_start`, failed when its
`tool.execution_complete` says so. Their API value is $0: Copilot's models aren't priced per
token here. They aren't kept after their files are deleted (Keep statistics is for Claude Code's
transcripts), and with Copilot switched off they aren't read. In the flyout, a Copilot session
has the statistics button.

Copilot sessions can't be switched to yet.

## Session mailbox

Opt-in and off by default, for one particular setup: sessions that can't message each other (one in
Windows, one in WSL) leave Markdown messages in each other's inbox folders in a shared
`.claude-mailbox` folder. Trayward reads that folder every 10 seconds (only reads: it never moves or
writes a message) and shows what's unread for whom, how long it has waited and what was handled:
in the flyout, as `✉ 2` on the session whose inbox it is, and in the tooltip. The whole feature,
the folder's layout and how it's found: [mailbox.md](mailbox.md).

## Your own extensions

Off by default (Settings → Extensions → Your custom extensions). Programs of the user's write one JSON
file each into `%LOCALAPPDATA%\Trayward\extensions\`; Trayward reads them and shows their rows in
the tooltip and the flyout, each extension only once the user switched it on. The format and its
limits: [extensions.md](extensions.md).

**Only read.** A file can say which rows are shown and nothing else: no links, commands or
notifications, and nothing from it goes to MQTT or away mode. Text is cleaned of control
characters and invisible direction marks and cut to its length; a file over 64 KB, a link to
somewhere else and more than five files aren't read. A file that can't be read (not JSON, a field
wrong) is listed in the settings with the reason, never stops Trayward, and shows nothing.

**Options.** A file can name switches and choices; the settings show them, and Trayward writes what's
picked, and whether the extension is switched on, into `<id>.options` beside it: the one thing it writes
there. Only a value the file itself offers gets in. The program reads it when it likes; nothing is started
or told (`core/src/extensions/options.rs`).

**When it's read.** Windows tells Trayward when a file in the folder changes (a change
notification on the folder: its thread waits without using the CPU); a moment later, when the
writer is done, the folder is read, and only the files whose time or size changed are read again.
Besides, it looks once a minute, as a change can go untold. A time row is counted on by Trayward
every second, so a program only writes when something changed. Switched off, nothing is read and
the folder isn't watched. The reading is in `core/src/extensions.rs`; the folder watch in
`core/src/os/` (inotify on Linux; other systems look every few seconds instead).

## CI runners and pipelines

Off by default (Settings → Extensions → CI runners and pipelines). The one program beside its own that
Trayward starts and keeps running: the add-on [trayward-ci](../addons/trayward-ci/README.md), whose rows come as
[extensions](#your-own-extensions). When it's started and what the settings say is in
`core/src/addon.rs`; how, in `src/ci_addon.rs`.

- **Which file.** Only `trayward-ci.exe` in the folder of Trayward's exe. No name, path or command comes from
  a setting or an extension's file.
- **Only the released one.** Each release has a signed text with the SHA-256 sums of its files
  ([Updating itself](#updating-itself)). Trayward downloads the one of its own version once, keeps it in its folder
  (`trayward-update.txt` and `.sig`) and checks the signature and the file before every start. Meanwhile the file is held
  open so that nobody can change or replace it between the check and the start.
- **After an update of Trayward** the add-on's file is still the release's before. Trayward knows it by the signed
  text it kept, downloads its own version's from GitHub, checks it and replaces the file. A file that wasn't
  started before, or that you built, is never replaced, nor one in a folder Trayward doesn't update itself in (a
  package manager's): the settings then say it isn't the released one.
- **Ends with Trayward.** It runs without a window in a job object that Windows ends, with the `glab` or
  `gh` it started, as soon as Trayward is gone, also after a crash.
- **When it fails**, it's started again after 10 seconds, then after 1, 5, 15 and 60 minutes; after ten good minutes that
  starts over. A replaced file is tried at once. If another copy runs already (exit code 3), Trayward leaves that one alone and looks
  again every minute.
- **Its servers' cards** are switched on once, when they first show up. Trayward remembers which it has seen, so one
  that's switched off stays off.

## Merge requests and pipelines

Off until switched on (Settings → Extensions), because it contacts GitLab and GitHub. Trayward
doesn't talk to them itself: it runs their command-line tools, `glab` and `gh`.

- **Which login:** Trayward's own token for the host, when the user pasted one (Settings → GitLab
  and GitHub), else the tool's own login. The token is kept in Windows Credential Manager, a
  generic credential named `trayward:gitlab:<host>` or `trayward:github:<host>`, which Windows
  encrypts with the user's login (DPAPI); on Linux in the desktop's keyring, under the same name. Trayward reads it each time it runs the tool and hands it
  over only as an environment variable of that one process: `GITLAB_TOKEN` and `GITLAB_HOST` for
  `glab`, `GH_TOKEN` for `gh` on github.com (`GH_ENTERPRISE_TOKEN` and `GH_HOST` on another host).
  Never on the command line, which any program of the user can read; never in `state.json`, the
  registry, a log or a message (anything shaped like a GitLab or GitHub token is replaced by
  `[token]` in errors). Pasting takes it from the clipboard and empties the clipboard; the demo
  keeps none. In the core: `forge.rs` (`run_tool`, `save_token`), `os/windows/secret.rs`.
- **When a token runs out:** asked after a login check that worked: GitLab's
  `personal_access_tokens/self` (`expires_at`), GitHub's `github-authentication-token-expiration`
  header (`gh api --include user`). The host's card turns yellow 14 days before.

- **Which branch:** a session's folder (or a folder above it) has a `.git`: its `origin` remote
  names the host and project (`git@host:group/project.git`, `https://host/group/project`), `HEAD`
  the branch. In a `git worktree`, `.git` is a file pointing to the worktree's own folder; the
  remote comes from the main repository's config. github.com is GitHub. Hosts known to be something else (Bitbucket, Codeberg, Azure DevOps, Gitea.com,
  SourceHut and a few more: `forge::not_gitlab`) are never asked. Another host is asked
  as GitLab only when `glab` has a login for it: `glab auth status --hostname <host>`, once per
  host and login, remembered (a host without a login is checked again after half an hour, since
  glab can take half a minute to give up on it; one with a login after 12 hours). Repositories on any other host are left alone.
- **How the tools stand** (the card in Settings → Extensions): whether `glab` and `gh` are found
  (looked up in `PATH`, as an `.exe`, `.cmd` or `.bat`: the `PATH` Trayward started with, then the
  one the registry has now, so a tool installed since is found without restarting Trayward), and for each host the sessions' projects
  are on whether the tool has a working login there (`glab auth status --hostname <host>`,
  `gh auth status --hostname <host>`, by their exit code; github.com is always asked of `gh`,
  because Copilot's monthly limit is read there). A login is asked for once and remembered, a
  missing one again after half an hour. While merge and pull requests are switched off, neither
  tool is run: only whether they are found is shown.
- **One request per host (per 20 branches), every minute** (and when the flyout opens): a GraphQL query through
  `glab api graphql --hostname <host>` or `gh api graphql` asks for the newest merge or pull
  request of each session's branch with its pipeline (or checks), the branch's own latest
  pipeline (GitLab), and the user's own open requests, each with its source branch and when its
  pipeline started and ended (GitLab's `startedAt` and `finishedAt`; on GitHub the latest 30 checks'
  `startedAt` and `completedAt`, or a status's `createdAt`). Of those, only the ones in a project a
  session works in are kept: a host without a session isn't asked. More than 20 branches on a host
  are asked in parts of 20 (the query goes on the command line, which has room for about 32,000
  characters).
- **Shown:** a pill under the session (`!37 · Pipeline running`, `main · Pipeline passed`), with the request's title cut to about 24 characters when it says something the session's own title doesn't (`!37 Fix login · Pipeline running`), and
  "Your MRs and PRs" in the flyout, the first six: failed pipelines first, then running ones, then the most
  recently updated. A click opens the page in the browser (https links only). Pointing at one shows
  its whole title, its branch, and since when its state is: how long a running pipeline has run
  and since when, when a finished one ended (or a merged request last changed), relative and as a
  time.
- **Bubbles:** when a pipeline that was running passes, fails or is canceled, or an open request is
  merged. They show the GitLab or GitHub logo (drawn from their vector marks, `logo.rs`) instead of
  the session dot, the number and title, and the state as a pill: green for passed or merged, amber
  for canceled, red for failed, the same colour along the left edge.

## Away mode

Off until switched on (Settings → Extensions → Away mode, which adds the Away page), because it sends
to an address outside the PC. Whether a push goes and how one waits for its reply are the core's
(`core/src/away.rs`); the Linux app follows the same rules, with the idle time from GNOME's idle
monitor or the desktop's screensaver interface and the push service in the Secret Service.

- **Away** means no mouse or keyboard input for the chosen time (5 to 30 minutes, or any
  time up to 10 hours; 0: always; `GetLastInputInfo`). A locked PC gets there the same way.
- **What goes out:** when a session (Claude Code, Codex or Copilot) starts needing the user, or
  finishes if "Notify when done" is on, or a waiting session's cache runs out soon if
  "Notify when a cache runs out" is on, the bubble's headline and an emoji for the state: "shop needs you ✋", "shop is
  done ✅", "shop: cache expires in 4m ⏳". No prompts or paths, and no replies unless "Include the last reply" is on.
  Snoozing stops pushes; presenting and Do not disturb don't (they're about this PC).
- **The last reply** (off by default; switching it on asks first, and while it's on its card warns: a
  reply can hold code, paths and secrets): only on "needs you" and "done" pushes, never on the
  cache warning (`away::Kind::with_reply`). For a Claude Code session, the text blocks of the agent's
  latest message in the transcript, joined (`transcripts::Parser::reply_text`): not tool calls,
  thinking, a subagent's lines (`isSidechain`), Claude Code's own `<synthetic>` notes, or an earlier
  message written again. A message with tool calls only keeps the text before it (it says what the
  call is for); the user's next prompt clears it (a new turn). It's kept in memory only
  (`Stats::last_reply`, never in the state file; for a Codex session its last `AgentMessage` of the turn, `codex::Session::reply`), its end, about 8,000 characters
  (`push::REPLY_MAX`, `…` in front: the question or summary is at the end; agents often write more
  than 2,000). It's cut as Markdown (`markdown::cut`): a code block the cut falls into opens again
  after the `…`, so it stays code wherever it goes. A hook's event can come before the
  transcript's last lines are read, so such a push waits until a pass of the collector that
  started after the event has read them (at most 10 s, `App::send_away`). It goes after the line,
  cut to what the service takes (`push::text`): ntfy 4,096 bytes, Discord 2,000 characters
  (counted in UTF-16), Slack 3,000 (with `&`, `<`, `>` escaped, so `<!channel>` notifies nobody):
  their APIs hold them to that. Gotify 10,000: it has no limit of its own that matters (its API
  takes any length and stores the message as text; MySQL's `TEXT`, the smallest column of its
  databases, holds 65,535 bytes), so the line and a whole kept reply go, with room for the
  Markdown's escapes. **Every cut** starts between words (`push::boundary`): at the next line's
  start if one comes within a fifth of what's kept (at most 300 characters), the `…` then on a
  line of its own, so a heading or a list's item stays one; else after the next space within half
  of it (at most 50). A longer run without a space (a link, a hash, text in a script written
  without spaces) is cut between characters, never inside one. Plain text everywhere but Gotify,
  which gets Markdown (`markdown::tail`): an image (`![alt](url)`, reference-style too) becomes a
  link to it (an empty alt shows 🖼), and a `<` that starts an HTML tag is escaped, so showing the
  push loads nothing (an image's address could carry what a prompt injection wanted out); links
  stay links. Entities (`&nbsp;`, `&lt;`) stay as they are: Markdown shows them as their
  character, as text. `<br>` (`<br/>`, `<br />`, any case), which agents put into table cells,
  breaks the line as it would in HTML: a hard break (two spaces before a line break; a backslash
  would show where a paragraph ends), or `·` in a line with a `|`, a table's row, which a line
  break would end (a space would run the cell's lines together); none at a line's start. What
  follows a break gets a backslash where it would start a block: a fence (which would make text
  code or code text), a heading, a quote, a list's item, a rule. Code (fenced blocks, code spans)
  stays as it is, its `<br>` too; where a backtick has no closing one on its line, a renderer
  could pair it with one further on, so the rest of that paragraph isn't trusted as code. A cut
  inside a fenced code block opens it again after the `…` (with its opening line), a cut inside a
  fence's own line starts after it, and a block left open at the end is closed. The 10,000 count
  after these changes. The push's own line is escaped (`markdown::escape_line`: `*`, `_`, `` ` ``,
  `[`, `<`, `#`, a list's marker at its start), so a session's name shows as written. The JSON
  webhook gets it as `reply` (the whole kept reply: the receiving end can cut it as it needs), its
  `message` unchanged. Codex's and Copilot's readers don't keep their agent's words:
  their pushes go without a reply. Never logged; only the request carries it.
- **Where:** a service picked in the settings (**Edit**) with what it needs, or taken from a
  pasted address (`push::Config::from_address`), kept in the registry as JSON, encrypted for this
  Windows account (`PushAddress`; an address an earlier version saved there, or as plain text in
  `PushUrl`, is turned into a setup the first time it's read). `https://`, or `http://` for a server on
  the user's own network: not encrypted, so the settings show it in yellow with a warning. The
  settings show the service and its host, never a topic, token or webhook address: those are
  secrets. Per service:
  - **ntfy:** JSON publishing, `{"topic", "title", "message"}` to the server's root (or its path),
    with `Authorization: Bearer <token>` when there's an access token. `priority` (1 min to 5 urgent)
    only when the Away page sets one for the push's kind (`NtfyPriorityNeedsYou`, `NtfyPriorityDone`,
    `NtfyPriorityCache` in the registry; none, or any other value such as 0xFFFFFFFF, is Default):
    without it ntfy uses its default, 3. Kept apart from Gotify's, so that a value one takes never
    reaches the other (`Prefs::priority`, `push::Service::priorities`).
  - **Gotify:** `{"title", "message", "extras": {"client::display": {"contentType":
"text/markdown"}}}` to `<server>/message`, the app's token in the `X-Gotify-Key` header (not the
    query: addresses end up in servers' logs). `priority` (0 to 10) only when the Away page sets
    one for the push's kind (`GotifyPriorityNeedsYou`, `GotifyPriorityDone`, `GotifyPriorityCache`
    in the registry; none, or 0xFFFFFFFF, is Default): without it Gotify uses the app's default
    priority. Versions before sent `"priority": 5` always.
  - **Discord** `{"username", "content", "allowed_mentions": {"parse": []}}` (no pings from an
    `@everyone` in the text), **Slack** `{"text"}`, **Webhook** `{"title", "message", "source"}` (and
    `reply`), each to its address.
- **Remove** forgets the setup.
- **Test** sends "Trayward can reach your phone." and shows whether the server took it. The
  demo never sends.

## MQTT and Home Assistant

Off until switched on (Settings → Extensions → MQTT, which adds the MQTT page), because it connects
to a broker. The client, what the state says (`mqtt::Report`, `mqtt::state`) and sending only what
changed (`mqtt::Publisher`) are the core's; the Linux app publishes the same keys (every agent's
limits and sessions, as on Windows; the broker's password in the Secret Service, TLS over OpenSSL).
Trayward has its own small MQTT 3.1.1 client (no extra library): TCP (`mqtt://`, port 1883 by default) or TLS (`mqtts://`, port
8883 by default) through Windows' own SChannel (`os::tls`, TLS 1.2 or 1.3, with the `schannel` crate that `native-tls` uses
too: well tested, where a hand-made TLS stream is easy to get wrong). Windows checks the broker's
certificate: its chain against the certificate store, its name against the host, and whether it was
revoked (as browsers do: one whose revocation can't be checked, offline or without revocation lists,
isn't refused; Trayward asks the certificate authority itself, the crate only looks at what Windows already
knows), so a self-signed certificate works once its CA is in Windows' trusted root certificates. QoS 0, a clean session, a ping every 30 seconds, and after a failure a new try after
5, 10, 30, 60 and then every 300 seconds. The broker is typed into the settings in parts (protocol, host, port, user name, password) or
pasted as one address; the address with the user name is kept in the registry (`MqttBroker`), the password encrypted with DPAPI for the Windows account
(`MqttPassword`). The demo never connects.

With `<node>` the PC's name in lowercase (the client's name comes from it too, so two PCs of the same
name, or two accounts on one PC, take each other's place on one broker: that's expected, name them
differently):

| Topic                                                    | Retained | What                                                                                              |
| -------------------------------------------------------- | -------- | ------------------------------------------------------------------------------------------------- |
| `trayward/<node>/availability`                           | yes      | `online`; `offline` when Trayward exits or as its last will                                       |
| `trayward/<node>/state`                                  | yes      | JSON, sent when it changes                                                                        |
| `trayward/<node>/event`                                  | no       | JSON `{"event_type", "session", "text"}`                                                          |
| `homeassistant/<component>/trayward_<node>/<key>/config` | yes      | Home Assistant discovery, one per entity: on each connect, and when a provider is shown or hidden |

The state:

```json
{
  "claude_plan": "Max",
  "claude_weekly": 46,
  "claude_weekly_resets": "2026-11-15T02:00:00Z",
  "claude_five_hour": 31,
  "claude_five_hour_resets": "2026-11-12T21:00:00Z",
  "claude_fable": 4,
  "claude_fable_resets": "2026-11-15T02:00:00Z",
  "codex_plan": "Plus",
  "codex_weekly": 41,
  "codex_weekly_resets": "2026-11-16T13:52:00Z",
  "codex_five_hour": 18,
  "codex_five_hour_resets": "2026-11-12T22:26:00Z",
  "copilot_plan": "Pro",
  "copilot_monthly": 25,
  "copilot_monthly_resets": "2026-12-01T00:00:00Z",
  "needs_you": 1,
  "working": 2,
  "done": 1,
  "caches_expiring": 1,
  "caches_expiring_sessions": [{ "name": "api", "expires": "2026-11-12T20:41:00Z" }],
  "sessions": [{ "name": "shop", "state": "working", "provider": "claude" }]
}
```

Each provider's keys start with its name; a provider's values are `null` while Trayward doesn't
show it (switched off, or not used on this PC), and so are limits the plan doesn't have (Claude's
5-hour limit on Ultra unless it's simulated, Fable's on plans without one or while it's switched
off). The sessions are every provider's, each with its `provider`. `needs_you`, `working` and `done`
count as the widget's dots do. `caches_expiring` counts the sessions that need you or have finished whose prompt
cache runs out within 10 minutes (when the warning bubble comes); `caches_expiring_sessions` says
which, and when each runs out.

Event types: `needs_you` and `done` (a session of any provider, whether or not a bubble shows),
`limit_warning` and `free_again`. In Home Assistant the device "Trayward `<node>`" (with Trayward's
version and a link to its repository) gets, per provider, sensors for its limits (%), when they
reset (timestamps) and its plan: Claude's while Claude Code is used on the PC, Codex's and Copilot's while Trayward shows them
(their entities are removed when it stops). A limit the plan doesn't have gets no entity (it would
always be unknown): Claude's 5-hour limit on Ultra, unless it's simulated, and Fable's while there's
none or it's switched off. Then sessions needing you, working and done (with the session list as an
attribute), caches expiring soon (with those sessions and when their caches run out as an
attribute), a "Needs you" binary sensor and a "Session" event entity. Entities of earlier
versions, whose keys didn't name a provider (`weekly`, `plan`, …), are removed. Only names and states
go out: workspace names, no prompts, replies, titles or paths.

## The web companion

Experimental and off by default: a small page on the local network, so a phone can see what the
flyout shows and a session's live view. This part is the server in the core (`core/src/web/`); the
app starts it with the addresses, the page's files and the answers (`router::Site`), and stops it.
It's the one server Trayward runs, so it's built to take as little as it can:

- **HTTPS only.** The port never speaks plain HTTP (a plain request gets no answer, the connection
  closes). TLS 1.3 only, through Windows' SChannel (`os::tls::ServerStream`): its cipher suites are
  all AEAD with forward secrecy, where 1.2 would take the system's default suites, CBC ones among
  them. The phones' browsers all speak it (Chrome on Android, Safari since iOS 12.2); a client that
  speaks 1.2 at most gets no connection.
- **A certificate authority of its own** (`web/cert.rs`; keys, signatures and the store are
  `os::cert`'s): two certificates, each with an ECDSA P-256 key made by Windows' key storage
  provider (CNG) with the user's profile, never exportable, kept in a certificate store of the
  user's own (`Trayward`, not "Personal", never the trusted roots). The DER is built in plain Rust
  and signed through CNG (`NCryptSignHash`; its `r` and `s` made into DER as X.509 wants them).
  - **The CA**, "Trayward local CA" (with its key's id as the unit, so a phone that still has an
    earlier one tells them apart): valid 2 years; `CA:true` with path length 0 and key usage
    `keyCertSign, cRLSign`, both critical; a subject key id. This is what a phone installs
    (`/certificate.crt`, served to anyone: it's no secret), and its SHA-256 fingerprint is the one
    Trayward shows for the user to compare when installing it. It stays the same until it's
    renewed.
  - **It vouches only for addresses on local networks:** name constraints (critical, RFC 5280
    4.2.1.10) permit IP addresses in 10.0.0.0/8, 172.16.0.0/12, 192.168.0.0/16 and fc00::/7
    (`web::ranges::LOCAL_RANGES`: the private IPv4 ranges and IPv6's unique local addresses, where the
    server listens) and one host name, `invalid` (RFC 6761: nobody can own it), so no real host
    name. Why: the CA's key can't be exported, but any program running as the user can sign with it
    through CNG, as Trayward does. Without the constraints, malware on the PC could make a
    certificate for any website, and every phone that installed the CA would trust it. With them, a
    certificate it signs for anything else (a website, a public address, even `localhost`) is
    refused by the browser's own check, which honours the constraints of a CA the user installed
    (Chrome's, Firefox's and Apple's; a test checks Windows' with a forged one), so even someone
    using its key can't impersonate websites. They hold no name of the PC's own, so a new PC name
    or network needs no new CA. The rest still holds: only the user's own phones should install it
    (and remove it when the web companion is switched off), since a program with the key could still
    pose as another device on the local network. **It vouches only for TLS servers:** its
    extended key usage is `serverAuth` alone (not critical), which Apple, Windows and Firefox hold
    what it signs to, so a certificate made with its key can't sign mail (S/MIME, whose names the
    constraints leave open), code, or a login. A CA made before the constraints or that usage (an
    earlier build) is replaced by a new one when it's loaded (`cert::constrained`), as when it runs
    out.
  - **The server's**, "Trayward web companion": signed by the CA (its authority key id the CA's);
    `CA:false` and key usage `digitalSignature`, both critical; `serverAuth`; it names the PC's
    addresses the server listens on that are on those networks (`cert::names`), and nothing else:
    no host name, no loopback address, which the constraints would refuse. With none (only global
    or other addresses), no certificate is made and the web companion says it couldn't be. Valid
    397 days at most (what Apple and the browsers take from public CAs; a CA the user installed
    isn't held to it, but nothing is lost) and never past the CA.
  - **Made again by itself** (`get_or_create`, on every start): the server's certificate when it
    runs out within 30 days, doesn't name all of the PC's current local addresses, or isn't the
    CA's: a new key, signed by the same CA, so a phone that installed the CA keeps trusting it
    without doing anything. The CA when it runs out within 30 days (after ~2 years), was made to
    last longer than 2 years or hasn't the name constraints and the usage (both: made by an
    earlier version). Its own span tells, not how long it has left: a clock set back doesn't take
    a CA the phones trust. What's replaced is removed with its key.
  - **Renew** (`renew`) makes a new CA and server certificate: every phone has to install the new
    CA (or warns), and the fingerprint changes. Renewed while it doesn't listen, the server's
    certificate names the addresses the last one did (with none, nothing is changed). **Delete**
    removes both, their keys and the store.
  - **What the handshake sends:** the server's certificate alone. SChannel adds a chain only from
    the system's stores, and the CA is in Trayward's own, so a phone that hasn't installed the CA
    warns, and its warning shows the server's certificate (its fingerprint, `server_sha256`,
    changes when it's made again). The way through: accept the warning once, download
    `/certificate.crt` and install it, comparing its fingerprint with the CA's that Trayward
    shows (that comparison is what makes it safe: a CA swapped on the way has another one). A
    browser that trusts the CA needs nothing else: the CA is its trust anchor.
  - No `Strict-Transport-Security`: with HSTS, a renewed CA would lock the browser out with no way
    past the warning.
- **Strict HTTP/1.1** (`web/http.rs`): `GET` and `POST` only (405 for others), an absolute path
  decoded once (no `.` or `..` segments, no control characters or backslashes, no broken escapes:
  400), request line and headers at most 8 KB (414 or 431), at most 50 headers (431), no folded
  headers, a single `Host`, `Content-Length`, `Cookie`, `Origin`; no `Transfer-Encoding`; a body
  only for `POST`, at most 8 KB (413). A refused request is answered and the connection closes.
  Every answer has a fixed `Content-Security-Policy` (only its own scripts, styles, images and
  connections, no `data:` images; no plugins, no frames; no base or form elsewhere; Trusted Types,
  so an HTML or script sink given a plain string throws), `X-Content-Type-Options: nosniff`,
  `Referrer-Policy: no-referrer`, one Trusted Types policy only (`trusted-types trayward-sw`:
  `app.js` hands the browser the service worker's address through it, and it lets nothing else
  through), a `Permissions-Policy` that turns off what the page never uses
  (camera, microphone, location, payment, USB and other devices, screen capture, passkeys, wake
  lock), and `Cross-Origin-Opener-Policy` and `Cross-Origin-Resource-Policy` of `same-origin` (no
  other site's window shares its process or reads its answers); API answers `Cache-Control:
no-store`; no CORS headers, ever. No `Strict-Transport-Security`: browsers ignore it for an
  address, and with a certificate of its own it would lock the page out after a renewal.
- **Where a request is from** (`web/checks.rs`), before it's routed: `Host` must be one of the
  server's own names or addresses with its port (421 otherwise: a page of another site pointed at
  this PC by DNS sends its own name); a `POST` must come with the server's own `Origin`; and
  `Sec-Fetch-Site`, when sent, must be `same-origin` (for the page itself also `none`, opened
  directly, or anything for a top-level navigation, `Sec-Fetch-Mode: navigate` and
  `Sec-Fetch-Dest: document`: a camera app hands the QR code's address to the browser as if from
  another site; the page holds nothing, and it can't be framed). 403 otherwise.
- **Pairing** (`web/pairing.rs`): Trayward shows a QR code with a one-time code (128 random bits
  from the system, `os::random`; valid 5 minutes, one at a time, for one device; wrong tries count
  towards the lockouts below, but don't end it, so nobody else on the network can). The phone sends it (`POST /pair`, JSON `{"code", "name"}`): the code is used up, and the
  phone gets a ticket (128 random bits) to ask with and a number of 6 random digits
  (`Asking::check`, drawn without bias) that the pairing window shows too. The window asks the user
  ("Pixel 8 wants to pair", the number, the address; Allow, Deny): the same number on both says it's
  the phone in the user's hand asking; the phone asks again with its ticket
  (`{"ticket"}`, every 1.5 seconds) until the answer: still waiting, refused (denied, or not
  answered within 2 minutes, `ASK_MINUTES`), or, allowed, a key of its own (256 random bits), once,
  in a cookie `__Host-trayward` (`Secure; HttpOnly; SameSite=Strict; Path=/`, 400 days). A ticket
  works only from the address (IPv6: its /64) that asked. So a code someone else saw, photographed
  or caught pairs nothing unless the user allows it. What the PC's OK can't tell apart is a page in
  between that passes the phone's own request on (someone on the network posing as the PC, before
  the phone trusts the CA): the phone itself checks for that, by trusting the CA (compared by its
  fingerprint when installed) before it pairs, after which the browser refuses anyone else; so the
  pairing window says to pair only without a warning, and the page shows no fingerprint of its own
  (one there would prove nothing: a page in between could show any). Trayward keeps only each key's SHA-256 hash with the device's id, name (one line, at
  most 40 characters), when it was paired and last seen; the app keeps that list (the `Devices`
  trait). Every request's key is hashed and compared with every device's in constant time. A
  device can be removed on its own (its streams end at once) or all of them. Its name drops
  control characters and Unicode's invisible format characters (bidi overrides and isolates,
  zero-width ones: `clean_name`), so it can't fake its look in the device list. Browsers send a
  cookie to every port of a host, so the key also goes to other HTTPS services on the PC's address:
  the settings advise not to open any from a paired phone.
- **Inactive devices expire** (`pairing::INACTIVE_DAYS`, 90 days): a device not seen for that
  long (its last request, or an event stream it has open) is removed, so a phone that was lost,
  sold or reset doesn't keep a way in for good (its cookie lasts 400 days). It's checked when the
  server starts and at most hourly after that (`EXPIRY_CHECK_MINUTES`: by the accepting thread, and
  on a request with a key), and a key whose device is past it is refused and removed at once; its
  streams end with it. It pairs again with a new code.
- **Lockouts**: wrong codes and unknown keys count against the address they came from (an IPv6
  address's /64): 5 within 10 minutes lock it out for 10 minutes (429 with `Retry-After`); 50 from
  anywhere close pairing for 10 minutes. A known key always works, so others can't lock a phone out;
  a request without a key is no failure (401). An unknown key's refusal (401 or 429) also tells
  the browser to forget its cookie (`Max-Age=0`), and the key of a device removed since Trayward
  started (the newest 64, kept in memory) is refused without counting: a removed phone that still
  holds its cookie doesn't lock its own address out of pairing again. The counts stay when the server starts again on
  another network (`companion::System` keeps its pairing, unless a device was removed while it was
  stopped).
- **Routes** (`web/router.rs`): without a key, only the page's files (with its texts,
  `/text.json`: the app's translations, nothing of the user's), `POST /pair` and the CA's
  certificate; with one, `GET /api/status` and `GET /api/live/<session>` (JSON from the app; a
  session's id is letters, digits, `-` and `_`, at most 64), and their event streams
  `/api/events` and `/api/live/<session>/events` (`text/event-stream`), and what the phone may do
  with sending (`GET /api/me`, `POST /api/unlock`, `POST /api/live/<session>/send`; below).
  Everything else under `/api/` is 401 without a key, 404 with one.
- **Sending text to a session** (`web/send.rs`; experimental, off by default): the one thing the
  page can change on the PC, so it's fenced in. It's on only while the user switched it on and set a
  PIN on the PC; switched off, every device loses its right. A device sends only with its own right
  (`Device::may_send`, given on the PC, never by pairing) and after the PIN (`POST /api/unlock`,
  `{"pin": …}`), which opens it for 10 minutes; 5 wrong PINs in a row take its right away (the
  answer is `taken`, and the PC says so), so a guesser gets five tries: the count is kept with the
  device (`Device::pin_wrong`, in the state file), so restarting Trayward gives no new ones; a right
  PIN, or a new PIN, starts it anew. The PIN has 6 characters at least and is kept as a salted hash (SHA-256, 10,000 rounds),
  never as itself. A PIN is compared outside the lock every request needs, one per device at a
  time (another sent meanwhile: `soon`, 429), so tries sent at once still get five. Browsers offer fingerprints and passkeys (WebAuthn) only to a site with a domain
  name, never to an address (and Chrome refuses `.local` names), so it's a PIN, and one the phone
  keeps nowhere: its field is a text field shown as dots (`-webkit-text-security`), not a password
  field a password manager would offer to keep, with autocomplete, autocorrect and spellcheck off
  so the keyboard doesn't learn it (a browser without the dots gets a password field, never filled). `GET /api/me` says where the device stands:
  `{"send": "off" | "no" | "pin" | "open"}` (with `until` while open). A text (`POST
/api/live/<session>/send`, `{"text": …}`) is made plain lines (`send::clean`: 20 at most, runs of
  spaces as one space, no control or invisible characters, no backslash at a line's end, which
  Claude Code would take as a line break, no empty line at the start or end and one at most between
  others) of at most 1,000 characters, and refused unless it starts
  with a letter or a digit (of any script), a quote, an opening bracket or `@` (`send::first_ok`):
  anything else could be one of Claude Code's commands or shortcuts (`!` runs a shell command
  without the model, `/`, `#`, `&`, `?`), now or later, and an allowed list can't grow by itself; one
  a device every 5 seconds (429 with `Retry-After`), counted from each text that got as far as the
  terminal, sent or not (`Pairing::start_send` takes the gap before the text is typed, so a second
  request can't slip in meanwhile; a session that couldn't take it gives it back). The page hands
  it to the app (`Site::send`) only for a session with a live view that runs in a terminal on this
  PC (`"terminal": true` in its row) and waits for a prompt (idle or done): else 409 (`busy`,
  `elsewhere`) or 404 (`gone`). Then the request's thread waits for what became of it (a second or
  so; one text at a time, the page's sender is behind a lock): `{"sent": true}` once it was typed
  and Enter pressed, else 409 (`in_use`, `draft`, `unseen`, `unsent`, below) or 503 (`failed`).
  Refusals are `{"error": …}`, so the page can say why. Requests are the page's own, as every
  `POST` (its origin, `Sec-Fetch-Site`), and their body is JSON (at most 8 KB).

  The app (`app/web.rs`) looks again before it types: sending still on, the session still in a
  terminal on this PC, its Claude process the one that started then (a pid can be another
  process's by now: its start time is compared), waiting for a prompt, and no text typed into it
  in the last 5 seconds (it works on that before its hook says so; one from another phone would
  queue behind it); else the phone hears `gone`, `elsewhere` or `busy`, and a bubble says why not.
  The server waits 15 seconds at most: a text the app gets to only after 4 (its UI thread was
  busy) isn't typed, since the typing might outlast the wait and the phone, told it failed, would
  send it again. It types the text through the terminal helper (`terminal::type_into`): Trayward
  starts itself as `trayward-terminal type <pid> <start time>` with the text in an environment
  variable (never on the command line, which other programs can read); the helper checks the
  process is still that one, attaches to its console (a console it can't attach to for another
  reason than its being gone, a terminal run as administrator, is `failed` with the reason) and:
  - **Not while the PC is in use:** if the keyboard or mouse was used in the last 10 seconds
    (`GetLastInputInfo`), it types nothing (`in_use`). The text would go in with what's typed there.
  - **Only into an empty input line** (`web/screen.rs`): it reads the console's visible rows
    (`CONOUT$`, `ReadConsoleOutputCharacterW`) and finds Claude Code's input line: the last two
    rules across the screen (`────`, or an older Claude Code's box; the first, and only the first,
    may end in the session's name, `──── Game ─`) with the prompt sign (`❯`, `>`) right below the
    first, and no more than a footer below the second (6 rows; the panel of background work Claude
    Code shows right under its `↓ to manage` hint, `● main`, `◯ general-purpose …`, doesn't count,
    nor does what it says tell a turn runs). Text there may be a draft, or what Claude Code shows in
    an empty line, faint: the prompt it suggests after a turn, the hint of a session that hasn't had a prompt yet
    (`Try "…"`). The note of the editor Claude Code is connected to, at the line's start
    (`[⧉ In notes.md]`, `[⧉ Selected 3 lines from notes.md]`), is its own and goes with the prompt as
    context: no draft, read past (it ends at a `]` followed by a space or the line's end). A console's screen doesn't tell faint text (its attributes are the same) and the
    cursor sits at a draft's start too (after Home), so the first character of the text is typed
    and looked at: a suggestion or a hint goes whole, the line shows that character alone, and the
    rest is typed; a draft gets it where its cursor is, and Backspace takes it back (`draft`; the
    draft as it was, else `unsent`). No such line (a menu, a dialog, a search in its place, another program) is
    `unseen`; a screen that can't be read is `failed`, with the reason. Either way nothing is
    typed: anything not recognised counts as not empty. Nor is a text that wouldn't end in the
    helper's time (10 seconds from its start, a second to spare): stopped then, it would wait half
    typed.
  - **Types it** into the console's input (`CONIN$`, `WriteConsoleInputW`): a key press and release
    for each UTF-16 unit, in parts of 16 characters 10 ms apart, as fast typing (a long text at once
    may look like a paste, which Claude Code folds away).
  - **Enter only when the line shows it:** 400 ms later (text and Enter at once look like a paste to
    Claude Code, which keeps a pasted Enter as a line break) it reads the screen again: Enter only if
    the input line holds the same characters as the text (spaces aside; a wide character may read
    twice, an emoji as `�`) and the PC's last input is still the one from before typing. Else the
    text waits in the input line unsent (`unsent`): whatever took the keys (vim's normal mode, a
    menu), it never gets an Enter. So does a text whose keys failed after some went in. A line
    break goes as a backslash and Enter; an Enter that sent the line instead (the input line empty
    again) is `failed`, saying so, and the rest isn't typed.

  It writes what became of the text (`terminal::Typed`) and the app hands that back to the request
  and shows a bubble: the phone's name, the start of the text and the session, or why it wasn't
  sent. It works the same in a console window, Windows Terminal and VS Code's terminal (each a
  console underneath, whose screen reads the same); a test types into a Node program that reads its
  console raw and draws an input line as Claude Code does.
  **Sessions in WSL** (`terminal::console_of`): their terminal is a Linux one (`/dev/pts/N`)
  that a Windows console shows, the console of the `wsl.exe` (or the distribution's launcher) that
  started its shell; typed into, its keys reach the Linux terminal, and read, it shows what Claude
  Code draws, so typing, reading dialogs, answering and stopping work as for a session on Windows
  once that console is found. Inside the distribution (`wsl.exe -d <distro> -e sh -c`, the process
  id and start time as arguments, never in the script), Trayward checks the session's process is
  still Claude Code started then (`/proc/<pid>/comm` and the start time in `/proc/<pid>/stat`) and
  reads its terminal (`/proc/<pid>/fd/0` to `2`, a `/dev/pts/N`); else it's `gone`. Then it reads
  the titles of the consoles of the Windows processes such a terminal can be in (`wsl.exe`,
  `bash.exe`, the distribution's launcher), writes a random marker as the Linux terminal's title
  (an OSC 0 sequence, which shows nothing; its title before kept on the terminal's stack of titles,
  where it has one), looks which console took it (the first of them, as `wsl.exe` starts itself
  again in the same console), and puts that console's title back (none, if it couldn't be read
  before). One look at a time for a terminal: the live view's and a phone's would take each
  other's marker for the title. Found, it's kept by the distribution, the Linux process and its
  start time while that Windows process lives (its start time); finding it takes about a second,
  the first time. A terminal no console shows (one of WSLg, ssh into WSL, GNU screen) gets its
  title back from that stack (else none), and its session isn't offered to phones for 5 minutes,
  so the marker isn't written into its title again with each look. The check of the process
  runs again for every text, answer and stop (one `wsl.exe` run), so keys never go to a console
  whose session ended; a session whose start time isn't known isn't reached at all. Whatever the
  steps take, keys go nowhere after the phone was told it failed: each run in WSL ends by then, and
  the helper (which types for up to 10 seconds) only starts in time to end by then too. **Go to session** uses it too, so a
  session in WSL can be switched to now, as one on Windows. A session in a terminal of VS Code's WSL
  window can't be reached: that terminal belongs to VS Code's server inside the distribution, with no
  console on Windows. The same check inside the distribution finds it (one of the session's parent
  processes runs from `.vscode-server`), once per session process and on a thread of its own, and
  until then and after, the phone offers neither sending nor answering for it and says why
  (`unreachable`).

  **Sessions in tmux** (`terminal::Tmux`): the same check reads the session's `TMUX` (the tmux
  server's socket) and `TMUX_PANE` from `/proc/<pid>/environ`, and takes them only when that pane's
  terminal (`#{pane_tty}`) is the session's own; the socket must be an absolute path of plain
  characters and the pane `%` and digits, and both go to tmux as arguments, never into a script.
  Then Trayward reads the pane with `tmux capture-pane -p` and types through tmux: a text from an
  environment variable passed into WSL (`WSLENV`) goes through standard input into a buffer of its
  own (`load-buffer`), which is pasted as it is and dropped (`paste-buffer -d -r`, not as a
  bracketed paste), never on a command line; keys with `send-keys`,
  semicolons at its end as their key code (`-H 3b`), since tmux takes an argument that ends in one as
  the end of its command. Every step is one `wsl.exe` run (about 150 ms): pressing keys and reading
  the pane after a moment go in one, and no run starts or goes on after the phone was told it
  failed. Before any key, the pane must be as its screen was read: not in a mode (copy mode,
  scrolled back, where keys are tmux's own commands), its window's panes not synchronized (keys
  would go to all of them) and its input on (`#{pane_in_mode}`, `#{synchronize-panes}`,
  `#{pane_input_off}`); else nothing is pressed and the PC says why. And it must still show what
  it showed when Trayward last read it, as far as the checks read it (the script hashes
  `capture-pane`'s output with `sha256sum`, the rows below the input line's bottom rule only as
  their number and whether one says a turn runs, since a status line there changes by itself; a
  dialog whole; and compares it with the read's, which the read's run hashed the same way): the
  steps are separate `wsl.exe` runs, and a dialog that came up in between would take the keys
  (Enter or a digit picks an option). Keys
  after a run that didn't read the pane wait for the next read; only Esc alone (stopping a turn,
  while the screen moves) goes without. Keys go to a session in WSL only while its Claude Code is
  the program in front in its terminal (`/proc/<pid>/stat`: not stopped, its process group the
  terminal's foreground one): one suspended with Ctrl+Z, with another program started in its
  place, would otherwise get them. The checks
  are the same code as for a console (`terminal::Term`). It works wherever tmux is shown, VS Code's
  WSL window included, and is tried before that window's check. **Go to session** looks for the
  console of a tmux client that shows the pane's session (`tmux list-clients`).

  **Other terminals on Linux** (`terminal::reach`): a session that's in no tmux pane may be in a
  terminal that takes keys and gives its text from outside, named in its `/proc/<pid>/environ`
  (only a process of the user's own, `os::process_environ`), the innermost first: a **GNU screen**
  (`STY`, `SCREENDIR`; taken only while that screen's server, the `STY`'s pid, is one of the
  session's parents and the process it started for the window is on the session's terminal; the
  window isn't taken from `WINDOW`, the number it started with, but asked for: the window's title
  is set to a marker through the session's terminal, `screen -Q windows` says which window has
  it, and the title is put back), a **kitty** window (`KITTY_WINDOW_ID` and `KITTY_LISTEN_ON`,
  which kitty sets only with its remote control listening on a socket; taken only while `kitten @
ls` shows the session's process in front in that window, or that window's own process among
  its parents and on the session's terminal), a **WezTerm** pane (`WEZTERM_PANE` and
  `WEZTERM_UNIX_SOCKET`; taken only while `wezterm cli list` shows that pane on the session's
  terminal). So a session on a terminal of its own inside a pane (an editor's terminal, `script`)
  is passed over: the keys would go to the program around it. Each name must be plain (an
  absolute path, digits) and goes to the terminal's program as an argument; the program is run by
  its whole path (`os::find_program`), and one that isn't installed is why the session can't be
  typed into. Each runs the same script as tmux (`terminal::pane`), with its own way to read and
  type: screen with `hardcopy` (into a file of the user's own, removed) and, for a text, that file
  read into a register and pasted (`readreg`, `paste`: as it is, in screen's register `T`, which
  that overwrites; no text with characters past 16
  bits, such as emoji, which a screen window can't show), kitty with `kitten @ get-text` and
  `send-text --stdin` (taken as it is) and `send-key`, WezTerm with `wezterm cli get-text` and
  `send-text --no-paste` (not as a paste), keys as the bytes a terminal sends. A text reaches the
  script in an environment variable and the program through standard input or that file, never
  on a command line. The same hash of what the checks read holds keys back when the pane changed
  since it was read. A screen 4 is refused (its `hardcopy` cuts each character to a byte), which
  the PC says once. Whether a screen window is scrolled back (copy mode) can't be told from
  outside: keys end it and don't reach Claude Code, and the checks after the first key stop there.
  Other terminals (GNOME Terminal, Konsole, Alacritty) take no keys from outside; zellij's actions
  reach only the pane in focus.

  The settings keep the PIN's hash encrypted for the Windows account (DPAPI, like the MQTT
  password), and each device's right with the device (`Device::may_send`, in the state file).

  **Answering a dialog** (experimental, off by default, its own switch; it works only while sending
  is on, and needs the same right and PIN): while a session waits for the user, Claude Code shows a
  dialog in place of its input line, a permission (`Do you want to proceed?`, `❯ 1. Yes`, …, `No`)
  or a question (its AskUserQuestion tool), from a rule across the terminal down to a row with
  `Esc to cancel` (or `esc to cancel`: versions differ); a number key picks an option at once. `GET /api/live/<session>/choices` has the
  app read it (`terminal::look_into`, the helper's `look`; `web/screen.rs`'s `dialog`) only for a
  session in a terminal here that waits for the user (`needs_you`), and answers its rows, the options
  a phone may pick (`Dialog::answers`: of a permission only `Yes` and `No…`, never a lasting
  "always allow" or a mode switch; of a question its own options, its field for an answer of one's
  own, `Type something else`, its last option, as `"typed": true` while it's empty, and `Submit`
  as the number 0, never "Chat about this", which some versions add) and a key (a SHA-256 of what
  it shows). A question with several parts shows as tabs (`Ask  Color ✔  Size  Submit`), one
  question each, read and answered one at a time, a number going on to the next, the last with
  the answers given and `1. Submit answers`. Its tabs come as `"tabs"` (`{"label", "done"}`), and
  `{"tab": n}` with the tab's label goes to one: the cursor to the first option (on a field's
  text the arrows would move in it), ← as many times as there are tabs (they stop at the first;
  which one shows isn't read, only a terminal's colour says), then → n times. One with options to tick (`[ ]`, `[✔]`) ticks one per
  answer, and its `Submit`, not numbered, sends them (`Next` in one of several questions, which goes on to the next). The phone reads the dialog again after each
  answer. Its kind is a question only with Claude Code's extras last, or, without them, with tabs
  or boxes and a first option that isn't `Yes` (a permission's is): never by a row the model may
  have written alone. What the model wrote shows inside a
  dialog (a command, a file, an option's label), always indented, so it can't fake what's read:
  a rule counts only from the terminal's first column and across its width, a rule-like row
  inside what a dialog asks makes it no dialog, the options' numbers must stand in one column
  with no label twice, and a question is one only with Claude Code's two extras last, in order.
  One device reads a dialog once a second at most, and answers one once a second at most (each
  starts the helper, an answer shows a bubble; `soon`, 429). Invisible format characters in what a
  dialog shows (bidi controls, zero-width ones) come as their code points (`⟨U+202E⟩`,
  `screen::marked`), and so do they in a tool call's summary in the live view: the browser and
  DirectWrite would reorder a command by them, the terminal doesn't, so a command would read
  otherwise than it runs. The phone heads a permission and a question differently (a question an
  agent words like a permission says it's a question).
  `POST /api/live/<session>/answer` (`{"number", "label", "key"}`, and `"text"` for the field)
  has the helper's `answer` read the screen again and press the number only when nobody used the
  PC for 10 seconds, the dialog has the same key and the option is one a phone may pick with that
  label (else `changed`, 409), a text going only with the field; the dialog the same after 1.5
  seconds (looked at every 250 ms), its cursor where it was, is `unsent`. In a question the cursor
  goes to the option first, with ↓ or ↑ and looked at (`terminal::move_to`): on the field a digit is
  typed into it, on `Submit` it does nothing. `Submit` is ↓ to it and Enter. The field is ↓ to it,
  the text typed in (one line, as a text sent is: `send::clean`; in parts, as a prompt), and Enter
  only once the field shows it whole, wrapped or not (`screen::field_shows`), the rest of the
  dialog is as it was and the PC wasn't used; else it waits there (`unsent`). Claude Code takes the
  arrows from a console as their keys, from tmux as `send-keys Up`/`Down`. Without the
  switch, both are `answer_off` (403), and `GET /api/me` says `"answer": true` while it's on.
  Every answer shows a bubble; reading one doesn't. One job that presses keys runs at a time per
  session (a text, an answer, a stop, from any phone or the live view): another meanwhile is
  `busy`, since its keys could land on what the first one brought up. A text's line breaks are typed as Claude Code
  takes one typed: a backslash, then Enter (it removes the backslash); each such Enter only after
  the same checks as the last one (no dialog, the line shows what was typed so far, the PC not
  used), and the line must still hold it afterwards (broken, not sent), else the rest isn't typed
  (`unsent`).

  **Stopping a turn** (`POST /api/live/<session>/stop`, `{}`; with the right to send and the PIN,
  once a second per device): only for a session in a terminal here that works on a turn
  (`working`, else `idle`, 409); the helper's `stop` presses Esc only when the terminal shows a
  turn running (`screen::working`: the footer below the input line has "esc to interrupt" as one of
  its `·`-separated parts, and no dialog is in its place, which Esc would refuse) and the input
  line is empty (with a draft there, Esc would act on it instead: `draft`), then looks for 1.5 seconds whether the hint went
  (`unsent` if not). It isn't held back while the PC is in use: Esc stops a turn and takes nothing
  typed there away. Every stop shows a bubble. Text isn't typed while a turn runs either (the
  footer says Esc stops it: `busy`), whatever the session list said: a turn can start without a
  prompt (a background task's notification), and a dialog it brings up would take the rest of the
  keys. A console's helper looks between the parts it types (16 characters each) and stops when a
  dialog came up. Text is never typed while a dialog shows (it
  would take the keys: a digit picks an option), neither before typing nor before Enter; after
  Enter, the text still in the input line (a list of suggestions took Enter) is `unsent`. One
  phone's job waits 5 seconds at most while another's is done (then `busy`), and the helper
  types or answers only into the session's own process, by its start time: one whose start
  time isn't known isn't typed into.

- **Event streams** (`web/events.rs`): the app publishes JSON to a topic; each stream has a queue
  of 16, and one that's full is dropped (the browser comes back), so a slow phone holds up no one
  and publishing never waits. A stream's first event is what its topic is now (it's subscribed
  before that's read, so nothing published in between is missed). A heartbeat comment every 15
  seconds keeps the connection open.
- **Its port alone** (`os::net::listen`): the listener's socket says `SO_EXCLUSIVEADDRUSE` before
  it's bound (Winsock through the `windows` crate, then handed to std's `TcpListener`), so no other
  program can bind the same address and port while it runs, not even with `SO_REUSEADDR`, and take
  its connections over. Elsewhere std's listener (a listening port there can't be bound again
  unless both sockets ask for `SO_REUSEPORT`).
- **Only from the local ranges** (`web::local_range`, `web/ranges.rs`): a connection from outside
  `10/8`, `172.16/12`, `192.168/16` and `fc00::/7` (an IPv4 address in IPv6 counts as its IPv4 one)
  is closed at once, before the handshake (one from loopback is let in: the server never listens
  there, but its tests do). The same ranges as the addresses it listens on.
- **Limits** (`web/server.rs`): one thread accepts connections on every address; each connection has
  a thread of its own (never the UI thread). At most 16 connections, 8 of them from one device (an
  IPv6 address counted by its /64; a browser opens up to 6, and a stream it closed counts until its
  next heartbeat), more are closed at once; 8 streams (503), 4 of them a paired device's (the page
  keeps two open: one more ends that device's oldest, so one phone can't hold them all). 10 seconds for the
  handshake and for each request in all, a deadline: reads wait 100 ms at a time, and after every
  read, whatever it got, the thread looks at the time, so one that sends a byte now and then is cut
  off too; past the deadline the socket reads nothing more (`os::tls`'s `Polled`), also in the middle
  of a TLS record, where SChannel would read on by itself. 10 seconds for a write, 8 requests per
  connection. A port that's taken is said so. Stopping closes the listeners and every stream and
  connection within a moment.

How the app runs it (`web/companion.rs` in the core, `app/web.rs` and `web_companion.rs` in the
app; its settings: [Web companion page](settings.md#web-companion-page)):

- **Switched on only after a warning** (Settings → Extensions → **Web companion (experimental)**,
  off by default): what it shows, to whom, and that Windows Firewall will ask. Its page in the
  settings is there while it's on.
- **Private networks only** (`companion::networks`): the PC's addresses come from the adapters
  that are up (`GetAdaptersAddresses`, the loopback adapter left out), each with what its network
  is to Windows (the Network List Manager over COM: `INetworkListManager::GetNetworkConnections`,
  each connection's adapter id and its network's category). It listens on the addresses of private
  and domain networks only, and of those only on the ones in a local range (`web::local_range`:
  `10/8`, `172.16/12`, `192.168/16`, `fc00::/7`): never on a global IPv6 address, which a router that
  lets IPv6 in makes reachable from the internet, nor on a public IPv4 address a VPN's or a company's
  network marked private gives the PC. Never on a public network's (or one Windows doesn't know),
  never on all addresses at once (`0.0.0.0`), never on loopback, link-local (`169.254/16`,
  `fe80::/10`), multicast or broadcast addresses, nor on temporary IPv6 addresses (privacy
  extensions: they change every day) or ones not yet usable. IPv4 first; the QR code holds the
  first. On a public network only, the settings say so in yellow, with what to do (make it private
  in Windows' settings); with only addresses outside the local ranges, they say that. Linux has no
  such category (`os/linux/net.rs`): an address counts as on a private network when it's in a local
  range on a real interface, as the kernel describes it (`/sys/class/net/<if>`: of the Ethernet type
  and hardware, or a bridge with a hardware port; never a point-to-point link), with a list of
  virtual interfaces' names as a second check; an IPv6 address's flags come from
  `/proc/net/if_inet6` (temporary, deprecated, still being checked). An address that went away
  before the server bound it is passed over; the others are listened on all the same.
- **Its lifecycle** on a thread of its own (`companion::spawn`), never the UI thread: it takes the
  app's commands (on or off and the port, pair, cancel, remove one or all, renew, forget, stop) and
  reports how it stands (off, starting, listening on these addresses, no private network, failed:
  the port taken, listening failed, the certificate couldn't be made), the devices, and pairing
  codes. Every 10 seconds while it's on it looks at the network again: other private addresses
  start the server again on them (the server certificate made anew by `get_or_create` when it
  doesn't name them), only another public or global one is just said; a server certificate that
  runs out within 30 days starts it again too. The network starts it again at once the first time,
  then at most once a minute (`RESTART_GAP_MS`): addresses that keep changing (rogue router
  advertisements) would otherwise start it, and make a server certificate, every 10 seconds. A
  later look still finds the change, so it follows within the minute. A failure is tried again when the network or the settings
  change, not over and over. Switching off and exiting stop the server; the thread waits for its
  threads (2 seconds at most). The steps are tested with a fake system (`Backend`), the real one
  (`System`) on 127.0.0.1 only.
- **The port** is 47832 unless changed (1024 to 65535; the settings' Port field): a change starts
  the server again there.
- **Pairing a phone**: the settings' **Pair a phone** asks the thread for a code (`Server::start_pairing`)
  and opens the pairing window: a QR code (the `qrcodegen` crate, medium error correction, black on
  white whatever the theme, the standard's 4-module quiet zone, each module a whole number of
  pixels) holding `https://<address>:<port>/#pair=<code>&ca=<the CA's SHA-256 in hex>`. Both are in
  the fragment, which the browser never sends, so the page reads them on the phone. Next to it the
  address, the CA's fingerprint (what the phone installs) and the server certificate's (what a
  browser's warning shows), each with Copy, and a countdown of the code's 5 minutes. **New code**
  makes another, closing the window cancels it. A phone that pairs while it's open shows there by
  its name. Screen readers hear each part, never the code.
- **The paired devices** live in the state file (`state.json`, `web_devices`): each one's id,
  name, its key's SHA-256 hash (never the key), when it was paired and last seen. The app hands
  them to the thread at start; the server's pairing saves through a store (`companion::Kept`) that
  reports every change back, and the app saves it with the rest of the state (`store::Writer`). A
  state file from before has none. Removing works whether it listens or not.
- **The activity log** (`web/activity.rs`) lives in the state file too (`web_activity`), for the
  PC's user only: shown in the settings, never on a phone's page, nor sent anywhere. The app adds an
  entry when a phone's text, answer or stop ended (done, or refused and why: the bubble's words), a
  phone sent a wrong PIN or lost its right (the store's `pin_wrong` and `send_taken`, as reports),
  and a request to pair was allowed, refused or not answered (with the address it came from). An
  answer names what the dialog asked: the app keeps the last dialogs read for phones (16, by their
  key) and finds the one an answer's key is for. Both apps make their entries with the core's
  `activity::Recorder` (it remembers the phone asking to pair and the dialogs read between the
  companion's reports) and list them with `activity::rows`; on Linux the tray keeps the log and
  hands the settings window its rows over `Web1.State`, and its Clear log comes back as
  `Web1.ClearLog`, both answered only to Trayward's own window (by the program the tray started:
  a hurdle against other programs pairing or reading by mistake, not a boundary against one of the
  user's own that wants to, which could read the same files). A text is kept to its first 80 characters, and
  every text is cleaned (`activity::clean`: invisible format characters as code points, line breaks
  as `⏎`, other control characters left out). The same entry within an hour is counted on the last
  one; the log keeps 200 entries and 30 days at most. Reading a dialog isn't logged (it changes
  nothing, and comes every few seconds), nor is anything in the demo, which shows made-up entries.
- **Renew** makes a new CA and server certificate (`cert::renew`) and starts again; **Forget
  everything** stops, removes every device, deletes the certificates and their keys
  (`cert::delete`) and switches off. Switching off alone keeps both.
- **Its page**: see below.
- **The demo** never starts the thread: it never listens and never touches the certificate store.
  Its page in the settings shows a made-up address (`https://192.168.1.20:47832`), made-up
  fingerprints and two made-up phones; its QR code holds a made-up code; removing and the
  certificate's buttons only say what they would do.

**The page** a paired phone sees (`assets/web/`, built into the exe by `core/src/web/site.rs`; its data
`core/src/web/data.rs` and `web/page.rs`; its settings and what it shows:
[Web companion page](settings.md#web-companion-page)):

- **Served from a shared snapshot** (`page::Page`, the `router::Site` the server gets): its files,
  the status and each watched session's feed as JSON. The server's threads read it under a read
  lock; the app writes it on the UI thread and never waits on a phone. When the server starts it
  hands the page its event hub (`Site::attach`), so the app publishes through the page; a stopped
  server's hub is closed, and nothing is published (`Command::Publish` to the companion's thread
  would have sent every event through another thread, and the app couldn't ask who follows what).
- **The status** (`GET /api/status`, then `/api/events`) is what the flyout shows, made from the
  same models (`web_page::claude_limits`, `session`, the flyout's session rows), and goes out when it
  changed, at most once a second (`page::Throttle`, looked at by every refresh and the
  once-a-second tick):

  ```json
  {
    "version": 1,
    "now": 1800000000,
    "lang": "en",
    "text": { "limits": "Limits", "…": "…" },
    "updated_at": 1799999940,
    "error": null,
    "limits": [
      {
        "provider": "claude",
        "plan": "Max",
        "at": null,
        "rows": [
          {
            "label": "Weekly",
            "used": 83.4,
            "resets_at": 1800180000,
            "level": "warn",
            "note": null,
            "simulated": false
          }
        ]
      }
    ],
    "sessions": [
      {
        "id": "…",
        "provider": "claude",
        "title": "Checkout flow redesign",
        "project": "shop",
        "state": "needs_you",
        "since": 1799999880,
        "waiting": "Claude needs your permission to use Bash",
        "details": "Opus 5.5 · 42k ctx",
        "urgent": true,
        "agents": 2,
        "watching": "Wait for the pipeline",
        "live": true
      }
    ],
    "hidden": 1
  }
  ```

  `level` is the flyout's colour (`warn` from 80 %, `crit` from 95 %); `state` is `working`,
  `needs_you`, `done` or `idle`; times are unix seconds, and `now` is the PC's clock, so the page
  counts "3m" and "Resets in 2h 05m" right on a phone whose clock is off. The project is what the
  flyout shows (the VS Code window's or the folder's name), never a whole path; Codex's and
  Copilot's rows are there when they're on. `text` holds every text the page shows, in the app's
  language (`web::site::texts`, translated like the rest of the app).

- **A live view** (`GET /api/live/<session>`, then `…/events`): only of a session the status lists
  with `"live": true` (a Claude Code session, with Session details on); any other is 404. It's the
  session's row with its feed (`live.rs`) after it:

  ```json
  {
    "version": 1,
    "now": 1800000000,
    "id": "…",
    "title": "…",
    "state": "needs_you",
    "…": "the rest of its row",
    "found": "read",
    "earlier": true,
    "waiting_call": 6,
    "entries": [
      {
        "kind": "prompt",
        "seq": 1,
        "at": 1799999460,
        "doc": { "blocks": [{ "type": "text", "spans": [{ "text": "Fix it" }] }] }
      },
      {
        "kind": "call",
        "seq": 6,
        "at": 1799999880,
        "tool": "Bash",
        "summary": "git push",
        "result": "open",
        "text": ""
      }
    ]
  }
  ```

  A prompt's or a reply's `doc` is `rich.rs`'s document: blocks of `type` `text`, `heading`
  (`level`), `item` (`marker`: `bullet`, `number` with its `number`, `task` with `done`), `code`
  (`lang`, `text`), `table` (`rows` of cells, the head first) and `rule`, each with its `indent` and
  `quote` when not 0; spans with their `text` and only the styles they have (`strong`, `em`,
  `strike`, `code`, `image`) and a link's address (`link`), to show, never to follow. An image is
  its words ("[image: a chart]"), never its address. A call's `result` is `ok`, `error` or `open`;
  `waiting_call` is the call the session would wait on (`live::waiting_call`).

- **Read only while watched** (`page::Watches`): the app looks every second which sessions'
  live views a phone follows (the hub's `following`) and reads those transcripts (`live::watch`,
  as the live window does), no others: a watch starts when a phone opens the view and ends when none
  has it open any more, or the session goes. Each feed is made into JSON on its watch's thread
  (`data::FeedJson`, each entry's Markdown read once), handed to the page and published; a feed
  from a watch that ended since is dropped. Until the first feed, a live view says it's reading
  (`found: looking`). Switched off, every watch ends. A session offers a live view only with Session
  details and the Live view extension on, as on the PC (`App::web_status`): a phone shows no more
  than the PC does.
- **The page's rules** (`assets/web/`): HTML, CSS and two JavaScript modules (`app.js` starts
  `page.js`), no third-party code, no fonts, scripts or images from elsewhere, nothing inline: the
  CSP (`script-src 'self'; style-src 'self'`) forbids inline scripts and styles and `style`
  attributes, so a bar's width is set through the CSSOM (`element.style.width`). Every node is
  made with `createElement` and `textContent`: never `innerHTML` or anything else that makes HTML
  of text, no event handler attributes, no addresses from data (the one link is the page's own
  certificate). Links in replies are text with their address after them, as in the live window.
  Safari's data detectors are off (`format-detection`), so it makes no links of phone numbers,
  dates, addresses or email addresses in an agent's text either. A test greps the scripts for the APIs they mustn't use, and another renders a malicious reply
  (`<img onerror=…>`, `</script>`, `javascript:` links) and finds only text.
- **On the phone** (`page.js`): the fragment says what to show (`#pair=…` the pairing screen,
  `#live/<session>` a live view, else the status). Pairing asks for a name (from the browser:
  "Android phone", "iPhone"), `POST /pair`, takes the code out of the address
  (`history.replaceState`) once it's used, and asks again with its ticket until the PC answered. The views follow their event stream
  (`EventSource`): the browser comes back by itself after a dropped connection; one the server
  refused is tried again after 1, 2, 4, 8, 16, then every 30 seconds (and at once when the page is
  shown again), and the page says "Offline" meanwhile; 401 says the phone isn't paired, 429 for
  how long it's locked out. A live view keeps each entry's nodes while it doesn't change, follows
  the end unless scrolled up (then **New below**), and announces the waiting banner politely
  (`aria-live`). A bar fixed at the bottom repeats the state (hidden from screen readers, which have
  it above) with Top and End; while the session works a line runs along its top and the state's dot
  breathes (both still with `prefers-reduced-motion`). While this phone may send text (`GET /api/me`, asked when
  a live view opens) and the session runs in a terminal (`"terminal": true`), the bar has a box
  above it: the PIN first when it's due (shown as dots, kept nowhere on the phone), then
  a text and **Send**, which waits while the session works or needs the PC; a refusal says why
  (`{"error": …}`), and one about the PIN or the phone's right changes the box. Light or dark follows the phone, high contrast its colours (`forced-colors`).
- **Tested** in Node (`scripts/tests/web/`, `node --test`, no packages) with a fake document that
  records what's built, and fake fetch, EventSource and timers; at least 90 % of the scripts
  covered. `npm run web-preview` serves the page with made-up data on 127.0.0.1 (plain HTTP, the
  server's headers), for a desktop browser's phone emulator; its data
  (`scripts/web-preview/fixture.json`) is made by the app's own builders, and a Rust test says
  when it's out of date.

## Update check

Once a day (and when "Check now" in Settings → About is clicked), `GET
api.github.com/repos/TheDelta/Trayward/releases/latest`, without a login. A newer version
(`v1.2.3`; drafts and pre-releases don't count) shows in Settings → About (with a dot after About
in the sidebar), at the bottom of the flyout, as a dot on the widget (and a line in its tooltip) and
in the right-click menu, and a bubble tells about it once per version; the flyout's × skips a version
(kept in `state.json`: then only About and the menu show it, until a newer one is out); a click opens its release page (only pages of the project on GitHub). The check
itself downloads nothing (see [Updating itself](#updating-itself)). No release yet (404) counts as up to date. When it last asked, the newer
release it found and which version a bubble already told about are kept in `state.json`; after a
restart the release shows again only while it's newer than the running version, and with the check
switched off it doesn't show at all. The bubble waits for the first seconds after a start. The demo
never asks: it makes up a newer release, to show where one appears.

On Linux it's the same check (`core/src/update.rs`: when it's due, what it says), switched off on
the General page. There the release shows as the flyout's last lines, in the tooltip and in the menu,
and a notification tells about it once per version.

## Updating itself

Windows only, and only after **Update** or with **Install** chosen in Settings → About
(`core/src/self_update.rs`: what's checked; `src/updater.rs`: the files; `src/app/updates.rs`: when).

- **Which copies:** the plain exe in a folder that can be written to. Not one a package manager put
  there (seen by its folder: winget, Scoop, Chocolatey, the Store), which would lose track of it,
  and not one in cargo's `target` folder.
- **The download** comes from the release on github.com, over HTTPS and without a login: first
  `trayward-update.txt` and its signature, then `trayward.exe`. GitHub sends each on to where it
  keeps its files; Trayward follows only to `github.com` and `*.githubusercontent.com`.
- **What's checked,** before a byte is written: one of the public keys built in signed the text, the
  text is for the version that was offered (an older release can't pass for a new one), and the exe
  has the size and SHA-256 sum it names. How releases are signed:
  [Signed updates](maintenance.md#signed-updates). While no key is built in, updating isn't offered.
- **The swap:** Windows lets a running exe be renamed, not replaced. The new one is written as
  `trayward.update-new.exe`, the running one becomes `trayward.update-old.exe`, and the new one
  takes its name, so the hooks and "Start with Windows" stay right.
- **The way back:** Trayward starts the old exe once more as a helper (`trayward-update`) and ends as
  with Exit. The helper starts the new version and watches it for some seconds. If it can't be started (Smart
  App Control may block it), crashes, or shows no window within 30 seconds, the helper puts the old
  exe back and starts it; that one says so in Settings → About and keeps the version in `state.json`
  (`update_failed`), so it isn't installed by itself again. A minute after a start that went well,
  the old exe is deleted.
- **By itself,** a version is installed when no window of Trayward is open and no keys are being
  typed for a phone. A download that failed is tried again a day later.

## Log

`trayward.log` (`core/src/log.rs`), next to the exe or, when that folder can't be written to, in
Trayward's data folder; how much is in Settings → About → Log (`LogLevel`, Errors by default). The
Windows app only: the demo, the hook mode and the Linux app keep none.

- **A line** is the time (UTC), its kind, the part it's about and what happened:
  `2026-12-23T13:45:34.120Z ERROR usage: RateLimited`. Tokens (`forge::redact`) and the
  home folder's path are taken out, and what's too long is cut; whoever logs something leaves out
  sessions' names, projects and texts.
- **A failure that repeats** (`log::state`) is logged once, and again only when it changes or, with
  Info, when it works again. Switching something off is neither (`log::forget`).
- **`glab` and `gh`:** a host a session's project is on, or Trayward has a token for, has no working
  login or gives no answer. Which host, and what it said, stays out: it can name projects.
- **Crashes:** a panic is logged with its place in the code and the kind of panic, not the text it
  stumbled over, before the process ends. Each run writes `START` first and `END` last; a start that
  finds the last run without its `END` says so (a log begun because the one before was full has a
  `START … goes on` for the run it continues). That also covers what Trayward can't log itself:
  a crash in a system library, or being ended by the system or in Task Manager.
- **A shutdown** writes `END` only once Windows really ends the session: it can be called off, and
  then the run goes on.
- **The system monitor** says when reading the GPU or the disk takes over 3 seconds, while it's
  still at it, and when Windows gives no value at all.
- **Written on a thread of its own**, so nothing waits for the disk; ending waits (a second at
  most) until everything is written. At 1 MB the file becomes `trayward.old.log`; while a program
  keeps it from being renamed it grows to 2 MB, and then starts over.
- **Two Windows users** who run the same exe at once share its log: a start can then take the other's
  run for one that didn't end properly.

## Taskbar placement

Windows 11 has no supported way to add things to the taskbar. The widget is a small transparent
window placed inside the taskbar, left of the tray area, and re-attached when Explorer restarts.
With many apps pinned, left-aligned icons or labelled buttons, taskbar buttons can run underneath
the widget. Trayward finds where the buttons end with UI Automation (every few seconds, on its own
thread) to decide whether the usage bars fit; **Solid background** hides what still runs underneath.

**On the Widgets button.** Windows has no API to keep room on the taskbar, but it keeps the app
buttons away from its own Widgets button (the weather). Settings → Taskbar → **Position: Widgets**
puts the widget there: UI Automation finds the button (automation id `WidgetsButton`) on each
taskbar, wherever Windows puts it (the left end with centred icons, next to the tray with
left-aligned ones). A widget narrower than the button takes all of it, its content centred and the
button covered in the taskbar's colour (as with Solid background), so the weather doesn't show
beside it and the whole button is the widget's to point at. When it's wider than the button, it leaves
out the usage bars (even when they're always wanted), then the system monitor's columns one at a
time from the left (network and disk before CPU, memory and GPU), and then goes slim by itself
(`widget::fit`); the settings' Position and System monitor cards say what was left out, with the
button's width and what all of it would need. If it's still wider, it reaches from the button
towards the middle of the taskbar. Without a Widgets button (Widgets switched off in Windows'
taskbar settings) it sits next to the tray, and the settings card says how to switch Widgets on.

**Taskbar at the top, left or right.** Windows 11 can put the taskbar at any edge. Which one is
worked out from the taskbar's shape and place on its display. At the top the widget is the same
as at the bottom. At the left or right it sits just above the tray area (on other displays'
taskbars, above the clock, found by UI Automation). On a taskbar wide enough (one with labels) it's
the widget as at the bottom, two lines high and centred, without bars, plan name or pinned session.
When all of it doesn't fit there (the system monitor with many values), it's stacked in parts that
are each laid out as at the bottom where they fit: the monitor's columns side by side (merged into
two if needed), below them the session dots next to the limits. Otherwise it's a column as wide as
the taskbar: the system monitor's
values, the session dots a line per state, then every limit on a line of its own, label left and
value right. Its lines are inset like the tray's icons (a tenth of the width, 5 to 16 px a side)
and at most 132 px wide, so a label and its value stay together on a taskbar with labels. On a
narrow one, a part (the monitor's values, the limits) whose lines don't all fit side by side is
stacked as a whole, the label above the value, centred like the clock. No usage bars, no
plan name, no pinned session, and no turns: there's room for all limits at once. **Position:
Widgets** doesn't apply there. The flyout, bubbles and tooltip open from the taskbar's edge: the
one the taskbar takes from the work area, or, when it hides itself, the screen edge nearest to the
widget.

**Slim.** Settings → Taskbar → **Display mode: Slim** (or the right-click menu) makes the widget narrower: the session dots in a row on top,
and below one limit at a time, taking turns as often as Settings → Taskbar → **Take turns** says
(weekly, the 5-hour limit, today's limit, then Codex's and Copilot's when they're shown). A plan
without a 5-hour limit (Ultra) has the weekly and today's limit. With turns off, it shows the
weekly limit. The slim
widget leaves out the plan's name, a pinned session and the system monitor; the tooltip still shows
everything. It's as wide as its widest limit, so the turns don't move it, and the clock picks the
turn, so widgets on several taskbars show the same limit.

**Several displays.** With "Show my taskbar on all displays", each other display has a taskbar of
its own (`Shell_SecondaryTrayWnd`). Settings → Taskbar → **Show on taskbars** puts a widget on the
main taskbar, on all of them, or on the taskbars of chosen displays. These taskbars have no tray
window, so the widget sits left of their clock, which UI Automation finds too (it waits for that
before showing; without a clock, left of the show-desktop strip). Displays are named by their
model (from Windows' display configuration) and remembered by the monitor's device path, which
stays the same across restarts as long as it's plugged into the same port. A chosen display that
isn't connected is skipped; if none is, the main taskbar shows the widget, so it never disappears.
The flyout, statistics and settings open next to the widget you clicked last; bubbles appear on the
display of the window in front.

The widget is a layered (per-pixel transparent) window drawn in software. The flyout, the bubble and
the settings and statistics windows draw with Direct2D in software too, on purpose: a GPU render
target loads the graphics driver into the process, which on an NVIDIA card took about 70 MB more
memory and 35 more threads, far more than a few small windows need. Each window's render target is
released once it's hidden and made again when it shows. While it waits, Trayward uses about 15 MB
(Task Manager's memory column).

## Source code map

Three crates: the Windows app (`src/`: the widget, the windows, the settings), the core
(`core/src/`, the crate `trayward-core`: the logic without the UI) and the Linux app
(`linux/src/`, experimental). Everything the core needs from
the system goes through its `os` module, so the core can serve an app on another system; see
AGENTS.md, "Providers and platforms".

The app:

| File                     | Contents                                                                             |
| ------------------------ | ------------------------------------------------------------------------------------ |
| `src/main.rs`            | Entry point: the app, the hook (`trayward-hook`) or the terminal helper              |
| `src/app/mod.rs`         | App state, event queue and its handling, timers, saving the state                    |
| `src/app/procs.rs`       | Start-up, the message loop, window procedures                                        |
| `src/app/actions.rs`     | What the settings and statistics windows' actions do; message boxes, links           |
| `src/app/notify.rs`      | Notifications: bubbles, sounds, limit warnings, week summary, away mode, MQTT        |
| `src/app/views.rs`       | The models the windows draw: widget, tooltip, flyout, statistics, settings           |
| `src/app/web.rs`         | The web companion's thread and reports, what phones ask for, the live view's dialog  |
| `src/widget.rs`          | The widget, one per taskbar it's shown on, and its placement                         |
| `src/taskbars.rs`        | The taskbars, the displays they're on, and which ones show the widget                |
| `src/flyout.rs`          | The flyout with limits and sessions                                                  |
| `src/menu.rs`            | Right-click menu                                                                     |
| `src/settings_window/**` | The settings window: its window, cards and controls, pages, forms, status lines      |
| `src/edit.rs`            | The settings' text fields: Windows' edit controls over the drawn boxes               |
| `src/help.rs`            | The settings' "?": short help on hover, its section of docs/settings.md on click     |
| `src/i18n.rs`            | The app's translations (all its German in `i18n/de.rs`), on top of the core's        |
| `src/hits.rs`            | Clickable areas of the flyout, the settings and the statistics window; Tab's order   |
| `src/a11y.rs`            | Screen readers: the drawn windows' areas, names and states for UI Automation         |
| `src/stats_window/`      | The statistics window (`mod.rs`), what its pages are drawn with (`ui.rs`), its pages |
| `src/live_window.rs`     | The live view's window: a session's prompts, replies, tool calls, what it waits for  |
| `src/web_companion.rs`   | The web companion on the app's side: what the settings show, the demo's              |
| `src/web_page.rs`        | The web companion's page on Windows: its status from the flyout's models             |
| `assets/web/`            | The page itself: HTML, CSS, `app.js` and `page.js` (no third-party code)             |
| `src/pair_window.rs`     | The web companion's pairing window: a QR code, the address, the fingerprints         |
| `src/qr.rs`              | QR codes (`qrcodegen`) as whole-pixel rectangles, with their quiet zone              |
| `src/rich_view.rs`       | Draws Markdown as `rich.rs` reads it: styled text, lists, code, quotes, tables       |
| `src/sysmon.rs`          | The optional system monitor: CPU, memory, GPU, network and disk use                  |
| `src/frame.rs`           | What the drawn windows share: scale, title bar, corners, the focus ring              |
| `src/gfx.rs`             | Direct2D and DirectWrite drawing                                                     |
| `src/theme.rs`           | Light and dark colours, and a contrast theme's                                       |
| `src/uia.rs`             | Where the taskbar buttons end and the clocks of other taskbars start (UI Automation) |
| `src/bubble.rs`          | The "done" / "needs you" bubble                                                      |
| `src/tip.rs`             | The widget's tooltip                                                                 |
| `src/plan.rs`            | How each plan's name looks                                                           |
| `src/logo.rs`            | The GitLab and GitHub logos for their bubbles                                        |
| `src/terminal.rs`        | Switching to a session in a terminal; the helper that attaches to its console        |
| `src/sound.rs`           | Built-in sounds and playback                                                         |
| `src/vscode_switch.rs`   | Switching to a session's VS Code window                                              |
| `src/settings.rs`        | Preferences in the registry, "Start with Windows"                                    |
| `src/win.rs`             | Small Win32 helpers: window messages, windows, clipboard, the hook's delivery        |

The core, in `core/src/`:

| File                    | Contents                                                                                                                                              |
| ----------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------- |
| `lib.rs`                | What the core is: the logic without the UI                                                                                                            |
| `os/mod.rs`             | What it asks of the system; the clock, running and finding programs, folders                                                                          |
| `os/windows/`           | Windows: processes, time, language, folders, HTTPS, TLS, certificates, ports, secrets                                                                 |
| `os/linux/`             | Linux: processes, time, language, folders, HTTPS and TLS (OpenSSL) through the environment's proxy, certificates, secrets (Secret Service), addresses |
| `os/other.rs`           | Fallbacks: what Linux lacks yet, and every part on other systems (FreeBSD in CI)                                                                      |
| `os/sqlite.rs`          | One value read from an SQLite database with the system's own SQLite                                                                                   |
| `os/paths.rs`           | How a system compares paths: case, separators; `file://` addresses                                                                                    |
| `os/proc_stat.rs`       | Linux's `/proc/<pid>/stat`, read on Linux and for WSL's sessions                                                                                      |
| `os/tls_server.rs`      | A TLS connection as the server, for both systems                                                                                                      |
| `collector.rs`          | Background thread: session lists, transcripts, window names, archived sessions                                                                        |
| `vscode.rs`             | VS Code windows: which one holds a session, its name                                                                                                  |
| `vscode_state.rs`       | Archived sessions, from VS Code's global state                                                                                                        |
| `i18n.rs`               | English and German: the language; the core's German in `i18n/de.rs`                                                                                   |
| `fuzzing.rs`            | The fuzzer's entry points (`fuzz/`): every parser of outside input                                                                                    |
| `docs.rs`               | Where the docs' headings are on GitHub: the settings' help, on both systems                                                                           |
| `log.rs`                | The log file: levels, each run's start and end, crashes, nothing private in it                                                                        |
| `stats.rs`              | Statistics from transcripts, prices, disk usage                                                                                                       |
| `setup.rs`              | What a session loads: skills, MCP servers, instructions, memory, and their sizes                                                                      |
| `keep.rs`               | Kept statistics: sessions' numbers after Claude Code deletes their transcripts                                                                        |
| `usage.rs`              | Reading the login, fetching usage                                                                                                                     |
| `sessions.rs`           | Session states and how the session list and hook events change them                                                                                   |
| `registry.rs`           | Claude Code's session lists on Windows and in WSL                                                                                                     |
| `resume.rs`             | The command that continues a session in its folder, quoted for its shell                                                                              |
| `transcripts.rs`        | Incremental transcript reading: title, model, tokens, agents, background work                                                                         |
| `jsonl.rs`              | Append-only JSON-lines files read as they grow (transcripts, Copilot's events)                                                                        |
| `live.rs`               | The live view's feed of one transcript, and the thread that reads it as it grows                                                                      |
| `rich.rs`               | Markdown read into blocks and styled text for the live view (`pulldown-cmark`)                                                                        |
| `codex.rs`              | Codex: limits and sessions from its files                                                                                                             |
| `codex_ask.rs`          | Codex's limits as they are now, asked through Codex itself                                                                                            |
| `codex_stats.rs`        | Statistics from Codex's session files                                                                                                                 |
| `live/codex.rs`         | The live view's feed of a Codex session                                                                                                               |
| `codex_heard.rs`        | What Codex's hooks told, for the thread that reads its files                                                                                          |
| `copilot.rs`            | Copilot: sessions from its files, the monthly limit through gh                                                                                        |
| `mailbox.rs`            | The session mailbox (opt-in): finding and reading its folder                                                                                          |
| `extensions.rs`         | The user's own extensions (opt-in): their JSON files, read when they change                                                                           |
| `addon.rs`              | The add-on trayward-ci: when it's started and again, what the settings say of it                                                                      |
| `extensions/options.rs` | The options an extension offers, and the file with the user's picks                                                                                   |
| `forge.rs`              | Merge and pull requests and pipelines, via glab and gh                                                                                                |
| `push.rs`               | Away mode's pushes: the services, their setup, the request per service                                                                                |
| `away.rs`               | Away mode's rules: who counts as away, what goes to the phone, waiting for a reply                                                                    |
| `markdown.rs`           | Gotify's Markdown: images as links, HTML as text, code blocks whole when cut                                                                          |
| `update.rs`             | The update check: GitHub's latest release, compared with this version                                                                                 |
| `self_update.rs`        | What a release has to show before it's installed: its signature, version and sum; which copies of Trayward may install it                             |
| `mqtt.rs`               | MQTT: the client, Home Assistant discovery, reconnecting                                                                                              |
| `web/`                  | The web companion: certificates, HTTP, checks, pairing, routes, events, lifecycle                                                                     |
| `web/data.rs`           | The page's status and live views as JSON                                                                                                              |
| `web/page.rs`           | The page as served: the shared snapshot, publishing, reading only what's followed                                                                     |
| `web/site.rs`           | The page's files, built in, and its texts in the app's language                                                                                       |
| `terminal/`             | Keys in a session's terminal: the checks before and after each key, tmux, screen, kitty and WezTerm panes, jobs                                       |
| `limits.rs`             | An agent's own limit settings, and what's kept of its weekly limit: its readings and the weeks that are over                                          |
| `alerts.rs`             | When limit warnings, "free again", the countdown and the weekly summary come                                                                          |
| `snooze.rs`             | Notifications held back for a while: the menus' choices, until when                                                                                   |
| `sounds.rs`             | Which notifications play a sound, one for several of a moment                                                                                         |
| `chimes.rs`             | The built-in sounds, synthesised: their names, what they're like, as WAV                                                                              |
| `gpg.rs`                | The GPG signing key's cache, and the timer's estimate of how long it stays unlocked                                                                   |
| `status.rs`             | The settings' status lines both apps show: GnuPG, `glab` and `gh`, a host's login                                                                     |
| `lists.rs`              | How the statistics' lists are searched and sorted; what Claude Code's own folders are for                                                             |
| `stats_text.rs`         | What both apps' statistics say: the change against the period before, what a session loads, which calls a list shows                                  |
| `week_chart.rs`         | The weekly limit drawn over its week: its readings, the weeks before it, what the chart says                                                          |
| `export.rs`             | The statistics' lists as CSV, the same in both apps                                                                                                   |
| `sysmon.rs`             | The system monitor's shared part: the sample, the loop that samples what's switched on, its words                                                     |
| `flyout_text.rs`        | What both apps' flyouts say: the forecast, a day of the weekly bar, how many sessions stand how                                                       |
| `forecast.rs`           | Weekly budget per day, pace, simulated 5-hour limit                                                                                                   |
| `refresh.rs`            | When to ask for the usage: back-off, Retry-After, the plan's checks, the rest                                                                         |
| `hook.rs`               | The hook mode Claude Code runs (the app delivers its message)                                                                                         |
| `tracking.rs`           | Adding and removing the hooks in Claude Code's settings, and Codex's (`tracking/codex.rs`)                                                            |
| `store.rs`              | Saved state (and moving it over from the app's earlier name)                                                                                          |
| `welcome.rs`            | When the Welcome page shows, and the agents it finds                                                                                                  |
| `timefmt.rs`            | Time formatting                                                                                                                                       |
| `percent.rs`            | Percent-encoded addresses (`%20`) undone                                                                                                              |
| `demo.rs`               | Demo mode: made-up sessions, transcripts, usage and history                                                                                           |

The Linux app (experimental, [linux.md](linux.md)), in `linux/src/`:

| File             | Contents                                                                                         |
| ---------------- | ------------------------------------------------------------------------------------------------ |
| `lib.rs`         | What the two programs share; empty on other systems                                              |
| `main.rs`        | The program `trayward`, the tray                                                                 |
| `prefs.rs`       | The settings (`~/.config/trayward/settings.json`), which both programs read and write            |
| `bin/gtk.rs`     | The program `trayward-gtk` (feature `gtk`): the settings and statistics windows                  |
| `windows/`       | Those windows in GTK 4 and libadwaita: the settings, the statistics, a live view                 |
| `app/`           | Its state and loop, running the core's decisions (`app/mod.rs`); its parts are listed below      |
| `view.rs`        | What the tray shows: the bars, the label, the tooltip, the menu                                  |
| `flyout.rs`      | The flyout of the GNOME Shell extension, as JSON: Windows' flyout, worded by the core's rules    |
| `tray.rs`        | The tray icon over D-Bus: a StatusNotifierItem and its menu (`com.canonical.dbusmenu`)           |
| `icon.rs`        | The icon: the two limits drawn as bars                                                           |
| `notify.rs`      | Notifications over `org.freedesktop.Notifications`                                               |
| `autostart.rs`   | "Start at login": the XDG autostart entry                                                        |
| `hooks.rs`       | Claude Code hooks: the hook mode's messages over a Unix socket                                   |
| `switch.rs`      | Switching to a session's window: KWin's scripting on KDE, EWMH on X11                            |
| `x11.rs`         | X11's window list and activation, through the system's libX11 loaded at run time                 |
| `signals.rs`     | SIGTERM, SIGINT and SIGHUP end it as Quit does, so it saves first                                |
| `i18n.rs`        | Its German (`i18n/de.rs`), on top of the core's                                                  |
| `program.rs`     | The tray's program, which the hooks and the autostart entry run (also from the windows)          |
| `idle.rs`        | How long nobody used the PC (and whether the desktop says), for away mode and typing             |
| `web.rs`         | The web companion as the tray runs it, and its state for the settings window (`Web1`)            |
| `send.rs`        | Typing from a phone into a session in tmux, screen, kitty or WezTerm, as the core checks         |
| `state.rs`       | What the tray tells its windows (`App1.State`, `Web1.State`): status lines, live dialogs         |
| `app/show.rs`    | What the tray shows, made from its state: the view, the flyout, the settings' status lines       |
| `app/news.rs`    | What it tells the user: sessions, limit warnings, the weekly summary, away mode's pushes         |
| `app/act.rs`     | What the menu's, the flyout's and the windows' clicks do; the settings file read and saved       |
| `app/network.rs` | The web companion with what its phones ask for, and MQTT                                         |
| `app/files.rs`   | The session mailbox and the user's own extensions: the core's readers, what they read            |
| `app/run.rs`     | The tray's wiring: the bus, the readers, the loop                                                |
| `sounds.rs`      | Each notification's sound as chosen: the desktop's, a file, one of the core's                    |
| `test_bus.rs`    | The tests' own D-Bus, with stand-ins for the desktop's services                                  |
| `live.rs`        | The live views' dialogs on the tray's side: each open one's own, read and answered               |
| `sysmon.rs`      | The system monitor's readings: `/proc`, the network adapters, the disks, AMD's and NVIDIA's GPUs |

Trayward's GNOME Shell extension, in `gnome-shell/trayward@thedelta.github.io/` (JavaScript):
`extension.js` draws the app's status in the top bar (the app sends it as JSON, `Panel1` in
`tray.rs`) and raises a session's window when the app asks (`io.github.thedelta.Trayward.Shell`,
`Raise`); `flyout.js` draws the flyout as `src/flyout.rs` does on Windows, worded by the app
(`linux/src/flyout.rs`; each click names an entry of the app's menu); `bubble.js` shows notifications as
a bubble; `status.js` is what it decides
(checking the status and the flyout, the bars' widths, where a tooltip goes, which window),
tested with Node in `scripts/tests/gnome-shell/`. Only a running Trayward may ask it to raise a
window: a call from any other program is refused.

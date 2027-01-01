# Changelog

All notable changes to Trayward. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and versions follow
[Semantic Versioning](https://semver.org/):

- **Major** (2.0.0): something you rely on changed: a setting goes away or works
  differently, the command-line flags, the hooks Trayward installs, or where it keeps
  its data.
- **Minor** (1.1.0): new features, nothing breaks.
- **Patch** (1.0.1): fixes.

The lines come from the pull requests: **Actions → Prepare release** adds one for
every pull request merged since the last release, with its author and the issues
it fixes, and opens a pull request to release them (see CONTRIBUTING.md). Each
release's notes on GitHub are its section here.

## [Unreleased]

<!--
  Prepare release adds a line here for every pull request merged since the last
  release, from its title (and from "* fix: …" lines in its squash description).
  Edit anything: a line that mentions a pull request (#12) replaces the ones that
  would be generated for it.

  - Highlights or an intro: a paragraph right here, above the first heading.
  - Breaking changes: a "⚠️ Breaking changes" section (feat!: and fix!: pull
    requests land there by themselves). Say what users have to do, e.g. which
    setting was renamed to what.
  - Upgrade notes, known issues: a "📝 Notes" section.
  - Sections: 🚀 Features, 🐛 Fixes, ⚡ Performance, 🌐 Translations,
    🔒 Security, 📚 Documentation, 📦 Dependencies, 🧰 Maintenance.
-->

## [0.7.0] - 2027-01-01

### 🚀 Features

- **usage:** Show the current limits of Codex, asked through Codex itself by [@TheDelta](https://github.com/TheDelta) in [#273](https://github.com/TheDelta/Trayward/pull/273)
- **stats:** Count Codex's sessions, next to Claude Code's in the same projects by [@TheDelta](https://github.com/TheDelta) in [#274](https://github.com/TheDelta/Trayward/pull/274)
- **sessions:** Show when a Codex session's prompt cache runs out by [@TheDelta](https://github.com/TheDelta) in [#277](https://github.com/TheDelta/Trayward/pull/277)
- **sessions:** Live view and last reply of Codex sessions by [@TheDelta](https://github.com/TheDelta) in [#278](https://github.com/TheDelta/Trayward/pull/278)
- **hooks:** Optional hooks for Codex, so a session shows when it needs your approval by [@TheDelta](https://github.com/TheDelta) in [#279](https://github.com/TheDelta/Trayward/pull/279)
- **web:** Filter the phone's sessions by state, and sort them by [@TheDelta](https://github.com/TheDelta) in [#276](https://github.com/TheDelta/Trayward/pull/276)
- **windows:** Switch to the copy that starts with Windows from another one by [@TheDelta](https://github.com/TheDelta) in [#280](https://github.com/TheDelta/Trayward/pull/280)
- **flyout:** Say what Codex's hooks need while Codex is used by [@TheDelta](https://github.com/TheDelta) in [#289](https://github.com/TheDelta/Trayward/pull/289)
- Give Codex budgets, pace and warnings of its own, and let Claude Code be switched off by [@TheDelta](https://github.com/TheDelta) in [#299](https://github.com/TheDelta/Trayward/pull/299)
- **flyout:** Show how much of Fable's limit the week has room for by [@TheDelta](https://github.com/TheDelta) in [#299](https://github.com/TheDelta/Trayward/pull/299)
- **stats:** Show each project's folder, and combine projects by [@TheDelta](https://github.com/TheDelta) in [#299](https://github.com/TheDelta/Trayward/pull/299)
- **flyout:** Warn today while the week runs out, and fix what the review found by [@TheDelta](https://github.com/TheDelta) in [#299](https://github.com/TheDelta/Trayward/pull/299)
- **settings:** Switch each agent and its hooks on the Welcome page, shown once more by [@TheDelta](https://github.com/TheDelta) in [#299](https://github.com/TheDelta/Trayward/pull/299)

### 🐛 Fixes

- **widget:** No empty 5-hour row for a Codex plan without that limit by [@TheDelta](https://github.com/TheDelta) in [#272](https://github.com/TheDelta/Trayward/pull/272)
- **usage:** Name Codex's three Pro plans: Pro 100, 200 and 500 by [@TheDelta](https://github.com/TheDelta) in [#272](https://github.com/TheDelta/Trayward/pull/272)
- **linux:** Tell the weeks' working time from the sessions that work by [@TheDelta](https://github.com/TheDelta) in [#274](https://github.com/TheDelta/Trayward/pull/274)
- **flyout:** The statistics button finds a Codex session by [@TheDelta](https://github.com/TheDelta) in [#274](https://github.com/TheDelta/Trayward/pull/274)
- **hooks:** See which Codex hooks run, and keep each approval until it's answered by [@TheDelta](https://github.com/TheDelta) in [#282](https://github.com/TheDelta/Trayward/pull/282)
- **stats:** Count a forked Codex session's own work only by [@TheDelta](https://github.com/TheDelta) in [#283](https://github.com/TheDelta/Trayward/pull/283)
- **windows:** Look for the installed copy without holding up the app by [@TheDelta](https://github.com/TheDelta) in [#284](https://github.com/TheDelta/Trayward/pull/284)
- **sessions:** Keep Codex commands that run at the same time in their own rows by [@TheDelta](https://github.com/TheDelta) in [#286](https://github.com/TheDelta/Trayward/pull/286)
- **notifications:** Send a waiting push by the settings as they are then by [@TheDelta](https://github.com/TheDelta) in [#290](https://github.com/TheDelta/Trayward/pull/290)
- **linux:** Hold pushes until the push service was read again by [@TheDelta](https://github.com/TheDelta) in [#290](https://github.com/TheDelta/Trayward/pull/290)
- **linux:** Hold pushes from the moment the settings are read again by [@TheDelta](https://github.com/TheDelta) in [#290](https://github.com/TheDelta/Trayward/pull/290)
- **linux:** Hold pushes until the changed settings could be read by [@TheDelta](https://github.com/TheDelta) in [#290](https://github.com/TheDelta/Trayward/pull/290)
- **linux:** Delete the kept statistics as soon as that's switched off by [@TheDelta](https://github.com/TheDelta) in [#291](https://github.com/TheDelta/Trayward/pull/291)
- **stats:** Say when the kept statistics couldn't be deleted by [@TheDelta](https://github.com/TheDelta) in [#291](https://github.com/TheDelta/Trayward/pull/291)
- **web:** Notify the phone of every session that starts needing you by [@TheDelta](https://github.com/TheDelta) in [#292](https://github.com/TheDelta/Trayward/pull/292)
- **settings:** Write an extension's options again once a pick isn't offered any more by [@TheDelta](https://github.com/TheDelta) in [#293](https://github.com/TheDelta/Trayward/pull/293)
- **windows:** Leave another copy its start and hooks while it can't be read by [@TheDelta](https://github.com/TheDelta) in [#294](https://github.com/TheDelta/Trayward/pull/294)
- **sessions:** Tell Codex's helpers apart also by a long or unfinished first line by [@TheDelta](https://github.com/TheDelta) in [#295](https://github.com/TheDelta/Trayward/pull/295)
- **linux:** Let waiting pushes expire, and keep the tests away from push services by [@TheDelta](https://github.com/TheDelta) in [#298](https://github.com/TheDelta/Trayward/pull/298)
- **usage:** Keep Codex's week whole when its percentage wobbles by a point by [@TheDelta](https://github.com/TheDelta) in [#299](https://github.com/TheDelta/Trayward/pull/299)
- **sessions:** Show a Codex session as working while Windows leaves its file's time as it was by [@TheDelta](https://github.com/TheDelta) in [#299](https://github.com/TheDelta/Trayward/pull/299)
- **stats:** Read nothing of an agent that's off, and keep WSL distributions' projects apart by [@TheDelta](https://github.com/TheDelta) in [#299](https://github.com/TheDelta/Trayward/pull/299)
- **stats:** Let go of everything of an agent that's off, and keep backing off when it's on again by [@TheDelta](https://github.com/TheDelta) in [#299](https://github.com/TheDelta/Trayward/pull/299)
- **web:** Keep the page where it's scrolled to when the status changes by [@TheDelta](https://github.com/TheDelta) in [#301](https://github.com/TheDelta/Trayward/pull/301)

### ⚡ Performance

- **stats:** Read a Codex file's unusable first line again only once it changed by [@TheDelta](https://github.com/TheDelta) in [#295](https://github.com/TheDelta/Trayward/pull/295)

### 📚 Documentation

- Bring the roadmap up to date by [@TheDelta](https://github.com/TheDelta) in [#287](https://github.com/TheDelta/Trayward/pull/287)
- **usage:** Don't link to a private constant by [@TheDelta](https://github.com/TheDelta) in [#299](https://github.com/TheDelta/Trayward/pull/299)

### 🧰 Maintenance

- **usage:** Split how a program's output is read by [@TheDelta](https://github.com/TheDelta) in [#273](https://github.com/TheDelta/Trayward/pull/273)
- **web:** The list's own way comes from one place by [@TheDelta](https://github.com/TheDelta) in [#276](https://github.com/TheDelta/Trayward/pull/276)
- **sessions:** One type for the agents, and what both apps shared twice in the core by [@TheDelta](https://github.com/TheDelta) in [#285](https://github.com/TheDelta/Trayward/pull/285)
- **settings:** Cover when the start entry is taken over by [@TheDelta](https://github.com/TheDelta) in [#294](https://github.com/TheDelta/Trayward/pull/294)
- **windows:** Save once when Trayward ends, and find WSL's sessions in one place by [@TheDelta](https://github.com/TheDelta) in [#296](https://github.com/TheDelta/Trayward/pull/296)

## [0.6.0] - 2026-12-31

### 🚀 Features

- **settings:** Install updates from the settings, signed and checked by [@TheDelta](https://github.com/TheDelta) in [#255](https://github.com/TheDelta/Trayward/pull/255)
- **release:** The public keys that updates are signed with by [@TheDelta](https://github.com/TheDelta) in [#259](https://github.com/TheDelta/Trayward/pull/259)
- **settings:** Only one copy of the CI add-on runs at a time by [@TheDelta](https://github.com/TheDelta) in [#260](https://github.com/TheDelta/Trayward/pull/260)
- **settings:** Run the CI add-on with Trayward, only the signed one by [@TheDelta](https://github.com/TheDelta) in [#261](https://github.com/TheDelta/Trayward/pull/261)
- **release:** The CI add-on is signed too, and updated with Trayward by [@TheDelta](https://github.com/TheDelta) in [#263](https://github.com/TheDelta/Trayward/pull/263)
- **flyout:** Sections collapse to one line, and a wide view with the sessions beside the rest by [@TheDelta](https://github.com/TheDelta) in [#265](https://github.com/TheDelta/Trayward/pull/265)
- **flyout:** Clearer buttons at the top, a calmer hover and space between sessions by [@TheDelta](https://github.com/TheDelta) in [#266](https://github.com/TheDelta/Trayward/pull/266)

### 🐛 Fixes

- **settings:** The empty list of update keys passes the oldest Clippy by [@TheDelta](https://github.com/TheDelta) in [#255](https://github.com/TheDelta/Trayward/pull/255)
- **widget:** System monitor values stay on a busy PC, grey once they are old by [@TheDelta](https://github.com/TheDelta) in [#257](https://github.com/TheDelta/Trayward/pull/257)
- **flyout:** A collapsed CI server says how many are pending and running by [@TheDelta](https://github.com/TheDelta) in [#265](https://github.com/TheDelta/Trayward/pull/265)
- **sessions:** Show how Codex sessions really stand, and switch to them on a click by [@TheDelta](https://github.com/TheDelta) in [#267](https://github.com/TheDelta/Trayward/pull/267)

### 📚 Documentation

- Answers ready for the OpenSSF Best Practices badge by [@TheDelta](https://github.com/TheDelta) in [#254](https://github.com/TheDelta/Trayward/pull/254)

### 📦 Dependencies

- Update field-offset to 0.3.8, which fixes a use after free by [@TheDelta](https://github.com/TheDelta) in [#258](https://github.com/TheDelta/Trayward/pull/258)
- Bump js-yaml from 4.3.2 to 4.3.3 by [@dependabot](https://github.com/apps/dependabot) in [#264](https://github.com/TheDelta/Trayward/pull/264)

### 🧰 Maintenance

- **release:** Sign each release's update once there's a key by [@TheDelta](https://github.com/TheDelta) in [#253](https://github.com/TheDelta/Trayward/pull/253)
- **settings:** The update helper's test runs on made-up time by [@TheDelta](https://github.com/TheDelta) in [#255](https://github.com/TheDelta/Trayward/pull/255)
- **settings:** The pipe to the update helper is kept in a static by [@TheDelta](https://github.com/TheDelta) in [#255](https://github.com/TheDelta/Trayward/pull/255)
- **web:** The stream's test no longer waits for a heartbeat by [@TheDelta](https://github.com/TheDelta) in [#260](https://github.com/TheDelta/Trayward/pull/260)
- **sessions:** Split the Codex reader's pass by [@TheDelta](https://github.com/TheDelta) in [#267](https://github.com/TheDelta/Trayward/pull/267)
- Split two functions SonarQube found too complex by [@TheDelta](https://github.com/TheDelta) in [#269](https://github.com/TheDelta/Trayward/pull/269)
- **web:** Split how the page sets an element's properties by [@TheDelta](https://github.com/TheDelta) in [#269](https://github.com/TheDelta/Trayward/pull/269)
- **sessions:** Split how VS Code's terminals are looked through by [@TheDelta](https://github.com/TheDelta) in [#269](https://github.com/TheDelta/Trayward/pull/269)
- **sessions:** A terminal found twice counts once by [@TheDelta](https://github.com/TheDelta) in [#270](https://github.com/TheDelta/Trayward/pull/270)

## [0.5.0] - 2026-12-27

### 🚀 Features

- Processes, local time, folder changes and HTTPS on Linux, over the system's OpenSSL by [@TheDelta](https://github.com/TheDelta) in [#158](https://github.com/TheDelta/Trayward/pull/158)
- A preview of Trayward on Linux: the limits and sessions in the tray, with notifications by [@TheDelta](https://github.com/TheDelta) in [#160](https://github.com/TheDelta/Trayward/pull/160)
- **linux:** Instant feedback through Claude Code's hooks, over a Unix socket by [@TheDelta](https://github.com/TheDelta) in [#163](https://github.com/TheDelta/Trayward/pull/163)
- **linux:** Switching to a session's window, and Trayward in GNOME's top bar by [@TheDelta](https://github.com/TheDelta) in [#164](https://github.com/TheDelta/Trayward/pull/164)
- **linux:** The settings and statistics windows in GTK 4 and libadwaita by [@TheDelta](https://github.com/TheDelta) in [#165](https://github.com/TheDelta/Trayward/pull/165)
- **linux:** Ready-to-install .deb and .rpm packages, from recipes for Fedora, Arch and Debian by [@TheDelta](https://github.com/TheDelta) in [#166](https://github.com/TheDelta/Trayward/pull/166)
- **linux:** The weekly summary, with when it comes and what it counts in the core by [@TheDelta](https://github.com/TheDelta) in [#168](https://github.com/TheDelta/Trayward/pull/168)
- **linux:** Sounds with the notifications, by the core's rules for when one plays by [@TheDelta](https://github.com/TheDelta) in [#169](https://github.com/TheDelta/Trayward/pull/169)
- **linux:** Secrets in the desktop's Secret Service (GNOME Keyring, KWallet) by [@TheDelta](https://github.com/TheDelta) in [#170](https://github.com/TheDelta/Trayward/pull/170)
- **linux:** Away mode, with its rules in the core by [@TheDelta](https://github.com/TheDelta) in [#171](https://github.com/TheDelta/Trayward/pull/171)
- **linux:** Publishing to an MQTT broker for Home Assistant, with what goes out in the core by [@TheDelta](https://github.com/TheDelta) in [#172](https://github.com/TheDelta/Trayward/pull/172)
- **linux:** The other agents (Codex, Copilot), with Copilot's monthly warning in the core by [@TheDelta](https://github.com/TheDelta) in [#175](https://github.com/TheDelta/Trayward/pull/175)
- **linux:** Certificates, a TLS server and the PC's addresses, for the web companion by [@TheDelta](https://github.com/TheDelta) in [#176](https://github.com/TheDelta/Trayward/pull/176)
- **linux:** The web companion, with its page's files and texts in the core by [@TheDelta](https://github.com/TheDelta) in [#177](https://github.com/TheDelta/Trayward/pull/177)
- **linux:** The cache warning and the push services' priorities, with when a cache warns in the core by [@TheDelta](https://github.com/TheDelta) in [#179](https://github.com/TheDelta/Trayward/pull/179)
- **linux:** A phone types into, answers and stops sessions in tmux, with the checks before each key in the core by [@TheDelta](https://github.com/TheDelta) in [#180](https://github.com/TheDelta/Trayward/pull/180)
- **linux:** The statistics' pages of a project, a session and the weeks, and a session's live view by [@TheDelta](https://github.com/TheDelta) in [#181](https://github.com/TheDelta/Trayward/pull/181)
- **linux:** The GPG key timer in the menu, with its timer and the settings' status lines in the core by [@TheDelta](https://github.com/TheDelta) in [#183](https://github.com/TheDelta/Trayward/pull/183)
- **linux:** Merge and pull requests in the menu, with their notifications and Trayward's tokens in the settings by [@TheDelta](https://github.com/TheDelta) in [#184](https://github.com/TheDelta/Trayward/pull/184)
- **linux:** The system monitor next to the limits, with its sample and sampling loop in the core by [@TheDelta](https://github.com/TheDelta) in [#185](https://github.com/TheDelta/Trayward/pull/185)
- **linux:** The live view from the menu and answering its dialog, and the statistics' lists and charts by [@TheDelta](https://github.com/TheDelta) in [#186](https://github.com/TheDelta/Trayward/pull/186)
- **linux:** The statistics' longest turns, common failures and storage, and sorting the lists by [@TheDelta](https://github.com/TheDelta) in [#187](https://github.com/TheDelta/Trayward/pull/187)
- **linux:** The weeks from one limit reset to the next, and lists saved as CSV by [@TheDelta](https://github.com/TheDelta) in [#190](https://github.com/TheDelta/Trayward/pull/190)
- **linux:** The session mailbox and your own extensions, as on Windows by [@TheDelta](https://github.com/TheDelta) in [#191](https://github.com/TheDelta/Trayward/pull/191)
- **linux:** The web companion's activity log in the settings, as on Windows by [@TheDelta](https://github.com/TheDelta) in [#192](https://github.com/TheDelta/Trayward/pull/192)
- **linux:** Phones type into sessions in GNU screen, kitty and WezTerm too by [@TheDelta](https://github.com/TheDelta) in [#193](https://github.com/TheDelta/Trayward/pull/193)
- **linux:** The GNOME extension opens the flyout Windows has by [@TheDelta](https://github.com/TheDelta) in [#215](https://github.com/TheDelta/Trayward/pull/215)
- **linux:** The tooltip in GNOME's top bar says what Windows' says by [@TheDelta](https://github.com/TheDelta) in [#216](https://github.com/TheDelta/Trayward/pull/216)
- **linux:** A Welcome window on the first start and after an update by [@TheDelta](https://github.com/TheDelta) in [#217](https://github.com/TheDelta/Trayward/pull/217)
- **linux:** Checks for a newer version, and notifications can be snoozed by [@TheDelta](https://github.com/TheDelta) in [#221](https://github.com/TheDelta/Trayward/pull/221)
- **linux:** The rest of Windows' settings: sounds, daily budget, countdown, kept statistics by [@TheDelta](https://github.com/TheDelta) in [#222](https://github.com/TheDelta/Trayward/pull/222)
- **linux:** The rest of Windows' statistics: comparisons, setup, weekly chart, agent map, filters by [@TheDelta](https://github.com/TheDelta) in [#223](https://github.com/TheDelta/Trayward/pull/223)
- **settings:** Switching "Keep statistics" off asks first, saying what is deleted by [@TheDelta](https://github.com/TheDelta) in [#226](https://github.com/TheDelta/Trayward/pull/226)
- **linux:** Notifications can show next to Trayward in GNOME's top bar, as on Windows by [@TheDelta](https://github.com/TheDelta) in [#231](https://github.com/TheDelta/Trayward/pull/231)
- **flyout:** Your own extensions show numbers, statuses, headings and a logo, after your requests by [@TheDelta](https://github.com/TheDelta) in [#233](https://github.com/TheDelta/Trayward/pull/233)
- Trayward-ci, an add-on that shows GitLab's CI runners and pipelines in the flyout by [@TheDelta](https://github.com/TheDelta) in [#234](https://github.com/TheDelta/Trayward/pull/234)
- **settings:** Your own extensions can offer options, picked in Trayward's settings by [@TheDelta](https://github.com/TheDelta) in [#236](https://github.com/TheDelta/Trayward/pull/236)
- **flyout:** A row of your own extension can show details while you point at it by [@TheDelta](https://github.com/TheDelta) in [#237](https://github.com/TheDelta/Trayward/pull/237)
- **settings:** The CI add-on finds your servers itself, has options, says what a runner works on by [@TheDelta](https://github.com/TheDelta) in [#238](https://github.com/TheDelta/Trayward/pull/238)
- A log file, trayward.log, for finding out what went wrong by [@TheDelta](https://github.com/TheDelta) in [#242](https://github.com/TheDelta/Trayward/pull/242)
- How many subagents work, next to the sessions' counts in the flyout and the tooltip by [@TheDelta](https://github.com/TheDelta) in [#243](https://github.com/TheDelta/Trayward/pull/243)
- **settings:** The CI add-on shows GitHub's workflow runs and self-hosted runners too by [@TheDelta](https://github.com/TheDelta) in [#245](https://github.com/TheDelta/Trayward/pull/245)
- **release:** Each release has the CI add-on for Windows and Linux too by [@TheDelta](https://github.com/TheDelta) in [#246](https://github.com/TheDelta/Trayward/pull/246)

### 🐛 Fixes

- The Linux tray's review findings, with refreshing, warnings and announcements shared in the core by [@TheDelta](https://github.com/TheDelta) in [#160](https://github.com/TheDelta/Trayward/pull/160)
- **sessions:** A WSL session whose Claude Code ended but wasn't waited for counts as ended by [@TheDelta](https://github.com/TheDelta) in [#173](https://github.com/TheDelta/Trayward/pull/173)
- **linux:** The interfaces' addresses are read without a raw pointer dereference by [@TheDelta](https://github.com/TheDelta) in [#176](https://github.com/TheDelta/Trayward/pull/176)
- **linux:** The stack's review findings: the settings window's program, D-Bus callers, blocking calls by [@TheDelta](https://github.com/TheDelta) in [#178](https://github.com/TheDelta/Trayward/pull/178)
- **linux:** A session's page resumes it in its folder and offers the live view only while it runs by [@TheDelta](https://github.com/TheDelta) in [#181](https://github.com/TheDelta/Trayward/pull/181)
- **linux:** A status line in the settings is never read as markup by [@TheDelta](https://github.com/TheDelta) in [#183](https://github.com/TheDelta/Trayward/pull/183)
- **linux:** Merge requests' lines and notifications as on Windows, tokens kept off the window's thread by [@TheDelta](https://github.com/TheDelta) in [#184](https://github.com/TheDelta/Trayward/pull/184)
- **linux:** A list's new order starts as on Windows; what's not there yet, complete by [@TheDelta](https://github.com/TheDelta) in [#187](https://github.com/TheDelta/Trayward/pull/187)
- **linux:** A window of another version keeps what it understands of the tray's state by [@TheDelta](https://github.com/TheDelta) in [#188](https://github.com/TheDelta/Trayward/pull/188)
- **linux:** A notification's click counts only when the desktop that showed it says so by [@TheDelta](https://github.com/TheDelta) in [#189](https://github.com/TheDelta/Trayward/pull/189)
- **stats:** The limit weeks' CSV is named as every other list's; every week listed on Linux by [@TheDelta](https://github.com/TheDelta) in [#190](https://github.com/TheDelta/Trayward/pull/190)
- **linux:** A mailbox folder is opened off the tray's loop; a share's file:// address isn't a local folder by [@TheDelta](https://github.com/TheDelta) in [#191](https://github.com/TheDelta/Trayward/pull/191)
- **web:** A phone that lost its right to send text is named one way, "A phone" without a name by [@TheDelta](https://github.com/TheDelta) in [#192](https://github.com/TheDelta/Trayward/pull/192)
- **linux:** Typing into GNU screen needs version 5, as version 4 copies its window with characters cut by [@TheDelta](https://github.com/TheDelta) in [#193](https://github.com/TheDelta/Trayward/pull/193)
- **linux:** Screen's commands waited for, so a busy PC reads its window whole by [@TheDelta](https://github.com/TheDelta) in [#193](https://github.com/TheDelta/Trayward/pull/193)
- **linux:** A terminal's pane is confirmed on the session's own terminal; a text never on a command line by [@TheDelta](https://github.com/TheDelta) in [#193](https://github.com/TheDelta/Trayward/pull/193)
- **linux:** The tray's review fixes: tools beside it, updates, settings saved one by one, the menu as on Windows by [@TheDelta](https://github.com/TheDelta) in [#194](https://github.com/TheDelta/Trayward/pull/194)
- The core's review fixes: German texts, the rate limit's hold, the live view and WSL, shared pieces by [@TheDelta](https://github.com/TheDelta) in [#195](https://github.com/TheDelta/Trayward/pull/195)
- **linux:** The GitLab and GitHub page lists every host, so each can get a token by [@TheDelta](https://github.com/TheDelta) in [#195](https://github.com/TheDelta/Trayward/pull/195)
- **linux:** Paths keep their backslashes and the root; libraries load by name only; the platform's answers in os/ by [@TheDelta](https://github.com/TheDelta) in [#195](https://github.com/TheDelta/Trayward/pull/195)
- **linux:** Data as text, a keyring that never unlocks, real interfaces only, HTTPS through the proxy by [@TheDelta](https://github.com/TheDelta) in [#196](https://github.com/TheDelta/Trayward/pull/196)
- **linux:** The GTK windows as on Windows: a sidebar, Extensions, help, live views apart, signals instead of polling by [@TheDelta](https://github.com/TheDelta) in [#197](https://github.com/TheDelta/Trayward/pull/197)
- **linux:** Packages pull in no GNOME Shell; the extension takes a cargo-built tray; releases don't wait on Linux by [@TheDelta](https://github.com/TheDelta) in [#198](https://github.com/TheDelta/Trayward/pull/198)
- **linux:** No typing offered where idle time is unknown; missing statistics listed; the review's last smells by [@TheDelta](https://github.com/TheDelta) in [#199](https://github.com/TheDelta/Trayward/pull/199)
- The usage's hold after a rate limit runs on the steady clock, so a clock set forward doesn't end it early by [@TheDelta](https://github.com/TheDelta) in [#199](https://github.com/TheDelta/Trayward/pull/199)
- **linux:** What has a risk asks before it's switched on; the web companion can be forgotten by [@TheDelta](https://github.com/TheDelta) in [#207](https://github.com/TheDelta/Trayward/pull/207)
- **linux:** Unlock the keyring from the settings, and menus that stay open by [@TheDelta](https://github.com/TheDelta) in [#208](https://github.com/TheDelta/Trayward/pull/208)
- **linux:** Requests, proxies and long texts keep to their time limits by [@TheDelta](https://github.com/TheDelta) in [#209](https://github.com/TheDelta/Trayward/pull/209)
- **web:** The phone page on Linux shows what the menu shows by [@TheDelta](https://github.com/TheDelta) in [#210](https://github.com/TheDelta/Trayward/pull/210)
- **linux:** Waits over sleep, VLANs, settings read in turn, and other small faults by [@TheDelta](https://github.com/TheDelta) in [#213](https://github.com/TheDelta/Trayward/pull/213)
- **linux:** Readable light colours in the flyout, and a clean end with the Shell by [@TheDelta](https://github.com/TheDelta) in [#215](https://github.com/TheDelta/Trayward/pull/215)
- **sessions:** Background work, new sessions, Codex and Copilot show as what they are by [@TheDelta](https://github.com/TheDelta) in [#224](https://github.com/TheDelta/Trayward/pull/224)
- **notifications:** A new session that asks for you right away is announced too by [@TheDelta](https://github.com/TheDelta) in [#224](https://github.com/TheDelta/Trayward/pull/224)
- **notifications:** What ended before Trayward started isn't announced after a slow start by [@TheDelta](https://github.com/TheDelta) in [#224](https://github.com/TheDelta/Trayward/pull/224)
- **hooks:** A worker's permission prompt and an MCP server's link show as "needs you" at once by [@TheDelta](https://github.com/TheDelta) in [#224](https://github.com/TheDelta/Trayward/pull/224)
- **hooks:** Runs of claude -p and the Agent SDK no longer show up as sessions that are done by [@TheDelta](https://github.com/TheDelta) in [#224](https://github.com/TheDelta/Trayward/pull/224)
- **flyout:** A mailbox message handled while the mailbox is read no longer waits "20,000 d" by [@TheDelta](https://github.com/TheDelta) in [#224](https://github.com/TheDelta/Trayward/pull/224)
- **stats:** Weeks, dates, changed files and going back are right by [@TheDelta](https://github.com/TheDelta) in [#225](https://github.com/TheDelta/Trayward/pull/225)
- **settings:** "Keep statistics" asks before it deletes; Tab, screen readers and bubbles by [@TheDelta](https://github.com/TheDelta) in [#226](https://github.com/TheDelta/Trayward/pull/226)
- **demo:** Removing a token in the demo removes none of yours by [@TheDelta](https://github.com/TheDelta) in [#226](https://github.com/TheDelta/Trayward/pull/226)
- **notifications:** Bubbles show also while no widget is placed, as when Explorer starts again by [@TheDelta](https://github.com/TheDelta) in [#226](https://github.com/TheDelta/Trayward/pull/226)
- **windows:** The flyout on small screens, contrast themes, displays that wake up late by [@TheDelta](https://github.com/TheDelta) in [#227](https://github.com/TheDelta/Trayward/pull/227)
- **widget:** A display that wakes up late keeps its widget, no longer moved to the main taskbar by [@TheDelta](https://github.com/TheDelta) in [#227](https://github.com/TheDelta/Trayward/pull/227)
- **flyout:** With a contrast theme a session's pills show under the pointer, and nothing is faded by [@TheDelta](https://github.com/TheDelta) in [#227](https://github.com/TheDelta/Trayward/pull/227)
- **flyout:** On a small screen everything under the header scrolls when it doesn't fit by [@TheDelta](https://github.com/TheDelta) in [#227](https://github.com/TheDelta/Trayward/pull/227)
- **flyout:** "Updating" no longer runs into the plan's name in German; the mute sign stays put by [@TheDelta](https://github.com/TheDelta) in [#227](https://github.com/TheDelta/Trayward/pull/227)
- **settings:** The double click that picks a sound file no longer clicks what's under the picker by [@TheDelta](https://github.com/TheDelta) in [#227](https://github.com/TheDelta/Trayward/pull/227)
- **demo:** The demo no longer shows the Windows user name in its files' and folders' paths by [@TheDelta](https://github.com/TheDelta) in [#227](https://github.com/TheDelta/Trayward/pull/227)
- **demo:** The made-up tools' files build with Rust 1.85 too by [@TheDelta](https://github.com/TheDelta) in [#227](https://github.com/TheDelta/Trayward/pull/227)
- **settings:** The MQTT connection waits longer each time a broker takes it only to drop it by [@TheDelta](https://github.com/TheDelta) in [#228](https://github.com/TheDelta/Trayward/pull/228)
- **settings:** A git remote on a local drive is no longer taken for a GitLab host by [@TheDelta](https://github.com/TheDelta) in [#228](https://github.com/TheDelta/Trayward/pull/228)
- Gh, glab and git start in the Windows folder, and are stopped when they write without end by [@TheDelta](https://github.com/TheDelta) in [#228](https://github.com/TheDelta/Trayward/pull/228)
- **notifications:** An address in a pushed reply isn't fetched by Discord or Slack for a preview by [@TheDelta](https://github.com/TheDelta) in [#228](https://github.com/TheDelta/Trayward/pull/228)
- **widget:** The widget keeps its background's colour while something covers the taskbar by [@TheDelta](https://github.com/TheDelta) in [#228](https://github.com/TheDelta/Trayward/pull/228)
- **notifications:** A bubble stays while the pointer rests on it by [@TheDelta](https://github.com/TheDelta) in [#228](https://github.com/TheDelta/Trayward/pull/228)
- **sessions:** Switching to a terminal says when Windows refuses it, as for one run as administrator by [@TheDelta](https://github.com/TheDelta) in [#228](https://github.com/TheDelta/Trayward/pull/228)
- Windows open at full size on any display, a period's sessions list, a hung WSL share by [@TheDelta](https://github.com/TheDelta) in [#230](https://github.com/TheDelta/Trayward/pull/230)
- **windows:** Windows open at full size on a display with another scaling; long replies scroll smoothly by [@TheDelta](https://github.com/TheDelta) in [#230](https://github.com/TheDelta/Trayward/pull/230)
- **stats:** A period's sessions tile lists that period's; failed calls match their list by [@TheDelta](https://github.com/TheDelta) in [#230](https://github.com/TheDelta/Trayward/pull/230)
- **sessions:** A hung WSL share no longer holds up the sessions on this PC by [@TheDelta](https://github.com/TheDelta) in [#230](https://github.com/TheDelta/Trayward/pull/230)
- **settings:** Options of later types never cost the file, picks are safe on disk by [@TheDelta](https://github.com/TheDelta) in [#236](https://github.com/TheDelta/Trayward/pull/236)
- **flyout:** A row's details stay up on GNOME, and go when their file is out of date by [@TheDelta](https://github.com/TheDelta) in [#237](https://github.com/TheDelta/Trayward/pull/237)
- Trayward-ci never asks a server with a login that isn't for it, nor one that's off by [@TheDelta](https://github.com/TheDelta) in [#238](https://github.com/TheDelta/Trayward/pull/238)
- The system monitor keeps showing CPU and memory while the PC is busy by [@TheDelta](https://github.com/TheDelta) in [#241](https://github.com/TheDelta/Trayward/pull/241)
- Picks, settings and permissions stay as they were, and failures are said by [@TheDelta](https://github.com/TheDelta) in [#248](https://github.com/TheDelta/Trayward/pull/248)

### 🔒 Security

- No Windows login for local servers, no previews of pushed links, and more by [@TheDelta](https://github.com/TheDelta) in [#228](https://github.com/TheDelta/Trayward/pull/228)

### 📚 Documentation

- **linux:** Headline's doc comment back on headline by [@TheDelta](https://github.com/TheDelta) in [#179](https://github.com/TheDelta/Trayward/pull/179)
- The web page's files and texts are the core's; their tests run on Linux too by [@TheDelta](https://github.com/TheDelta) in [#195](https://github.com/TheDelta/Trayward/pull/195)
- **linux:** The web companion's interfaces, the keyring's lock, the proxy, and the window check as a hurdle by [@TheDelta](https://github.com/TheDelta) in [#196](https://github.com/TheDelta/Trayward/pull/196)
- **linux:** The settings' sidebar and Extensions page, help, the live views; the windows' files by [@TheDelta](https://github.com/TheDelta) in [#197](https://github.com/TheDelta/Trayward/pull/197)
- **linux:** The windows need Rust 1.92; the extension installs without cp; the rpm at a checkout's version by [@TheDelta](https://github.com/TheDelta) in [#198](https://github.com/TheDelta/Trayward/pull/198)
- **linux:** The statistics Windows has and Linux lacks are listed; long lines folded by [@TheDelta](https://github.com/TheDelta) in [#199](https://github.com/TheDelta/Trayward/pull/199)
- The Linux app is experimental; removing it; publishing for Linux and Windows on the roadmap by [@TheDelta](https://github.com/TheDelta) in [#200](https://github.com/TheDelta/Trayward/pull/200)
- **linux:** What Trayward writes, keeps and starts on Linux; CI checks its doc comments by [@TheDelta](https://github.com/TheDelta) in [#212](https://github.com/TheDelta/Trayward/pull/212)
- The README names kept tokens, keyboard and screen readers; the rest matches the code by [@TheDelta](https://github.com/TheDelta) in [#229](https://github.com/TheDelta/Trayward/pull/229)
- **sessions:** The collector's description names its WSL thread without a link by [@TheDelta](https://github.com/TheDelta) in [#230](https://github.com/TheDelta/Trayward/pull/230)
- A phone can stop a running turn, says AGENTS.md too by [@TheDelta](https://github.com/TheDelta) in [#232](https://github.com/TheDelta/Trayward/pull/232)
- **release:** The add-on in every place that says what a release has by [@TheDelta](https://github.com/TheDelta) in [#246](https://github.com/TheDelta/Trayward/pull/246)

### 📦 Dependencies

- Bump the actions group with 2 updates by [@dependabot](https://github.com/apps/dependabot) in [#204](https://github.com/TheDelta/Trayward/pull/204)
- Bump the dev-tools group across 1 directory with 3 updates by [@dependabot](https://github.com/apps/dependabot) in [#206](https://github.com/TheDelta/Trayward/pull/206)
- The fuzzer's lock file with the core's dbus crate on Linux by [@TheDelta](https://github.com/TheDelta) in [#170](https://github.com/TheDelta/Trayward/pull/170)
- Bump SonarSource/sonarqube-scan-action from 8.5.1 to 9.0.0 by [@dependabot](https://github.com/apps/dependabot) in [#205](https://github.com/TheDelta/Trayward/pull/205)
- Bump the dev-tools group across 1 directory with 2 updates by [@dependabot](https://github.com/apps/dependabot) in [#203](https://github.com/TheDelta/Trayward/pull/203)
- Bump lint-staged from 17.7.0 to 17.7.1 in the dev-tools group by [@dependabot](https://github.com/apps/dependabot) in [#239](https://github.com/TheDelta/Trayward/pull/239)
- Bump the actions group across 1 directory with 2 updates by [@dependabot](https://github.com/apps/dependabot) in [#240](https://github.com/TheDelta/Trayward/pull/240)
- Bump taiki-e/install-action from 2.91.5 to 2.91.8 in the actions group across 1 directory by [@dependabot](https://github.com/apps/dependabot) in [#250](https://github.com/TheDelta/Trayward/pull/250)

### 🧰 Maintenance

- The collector and VS Code's reading move into the core, for the app on Linux by [@TheDelta](https://github.com/TheDelta) in [#159](https://github.com/TheDelta/Trayward/pull/159)
- The collector's pass and switching to VS Code, covered by [@TheDelta](https://github.com/TheDelta) in [#159](https://github.com/TheDelta/Trayward/pull/159)
- **linux:** The packages' recipes at 0.4.0, the version released by [@TheDelta](https://github.com/TheDelta) in [#166](https://github.com/TheDelta/Trayward/pull/166)
- The fuzzer's runner gets libdbus's headers, for the core's D-Bus on Linux by [@TheDelta](https://github.com/TheDelta) in [#170](https://github.com/TheDelta/Trayward/pull/170)
- How a system compares paths, in one place (os::PathRules) by [@TheDelta](https://github.com/TheDelta) in [#174](https://github.com/TheDelta/Trayward/pull/174)
- **web:** One TLS server stream for every system, with each system's TLS under it by [@TheDelta](https://github.com/TheDelta) in [#176](https://github.com/TheDelta/Trayward/pull/176)
- The page's table of texts is left out of SonarCloud's copy detection, as the German is by [@TheDelta](https://github.com/TheDelta) in [#177](https://github.com/TheDelta/Trayward/pull/177)
- **linux:** Both apps keep a phone's jobs with the core's Jobs by [@TheDelta](https://github.com/TheDelta) in [#180](https://github.com/TheDelta/Trayward/pull/180)
- **stats:** Reading the state file only takes what it can and moves nothing by [@TheDelta](https://github.com/TheDelta) in [#181](https://github.com/TheDelta/Trayward/pull/181)
- **stats:** The state file is read as the windows read it, and left as it is by [@TheDelta](https://github.com/TheDelta) in [#181](https://github.com/TheDelta/Trayward/pull/181)
- **linux:** Both apps keep the live view's dialog with the core's Dialogs by [@TheDelta](https://github.com/TheDelta) in [#186](https://github.com/TheDelta/Trayward/pull/186)
- **linux:** The review's smaller findings: shared searches, typed tray state, one monitor struct by [@TheDelta](https://github.com/TheDelta) in [#188](https://github.com/TheDelta/Trayward/pull/188)
- **linux:** The tray's logic, its D-Bus parts and phone typing tested; coverage measured in CI by [@TheDelta](https://github.com/TheDelta) in [#189](https://github.com/TheDelta/Trayward/pull/189)
- The Linux app's coverage measured and given to SonarQube Cloud by [@TheDelta](https://github.com/TheDelta) in [#189](https://github.com/TheDelta/Trayward/pull/189)
- **linux:** The tray's app made one way, from its parts; its tests read nothing of VS Code's by [@TheDelta](https://github.com/TheDelta) in [#189](https://github.com/TheDelta/Trayward/pull/189)
- The GTK file dialog for CSV out of coverage, as the other windows by [@TheDelta](https://github.com/TheDelta) in [#190](https://github.com/TheDelta/Trayward/pull/190)
- The GTK Extensions page out of coverage, as the other windows by [@TheDelta](https://github.com/TheDelta) in [#191](https://github.com/TheDelta/Trayward/pull/191)
- **linux:** How a terminal's pane is found, tested with a fake shell; the real terminals' tests in a file of their own by [@TheDelta](https://github.com/TheDelta) in [#193](https://github.com/TheDelta/Trayward/pull/193)
- The core's German grouped by the file its texts are from by [@TheDelta](https://github.com/TheDelta) in [#195](https://github.com/TheDelta/Trayward/pull/195)
- The core's shared pieces used one way by both apps by [@TheDelta](https://github.com/TheDelta) in [#195](https://github.com/TheDelta/Trayward/pull/195)
- Cargo-deny checks the whole workspace with every feature, the Linux app's GTK crates too by [@TheDelta](https://github.com/TheDelta) in [#196](https://github.com/TheDelta/Trayward/pull/196)
- **linux:** The statistics window in files of its own; a project's page lists its own; pure parts measured by [@TheDelta](https://github.com/TheDelta) in [#197](https://github.com/TheDelta/Trayward/pull/197)
- The Windows release doesn't wait for the Linux packages; release candidates' assets named as served by [@TheDelta](https://github.com/TheDelta) in [#198](https://github.com/TheDelta/Trayward/pull/198)
- **linux:** The tests' GNU screen sessions start in a UTF-8 locale, as a user's do by [@TheDelta](https://github.com/TheDelta) in [#198](https://github.com/TheDelta/Trayward/pull/198)
- **linux:** The review's last smells: windows' requests apart from clicks, one announcer, one request line by [@TheDelta](https://github.com/TheDelta) in [#199](https://github.com/TheDelta/Trayward/pull/199)
- **web:** One job flow and one page publisher for both apps by [@TheDelta](https://github.com/TheDelta) in [#211](https://github.com/TheDelta/Trayward/pull/211)
- **linux:** What both apps share is in the core once; docs and texts in step by [@TheDelta](https://github.com/TheDelta) in [#214](https://github.com/TheDelta/Trayward/pull/214)
- Read the release pull request's state without a pipe into grep by [@TheDelta](https://github.com/TheDelta) in [#219](https://github.com/TheDelta/Trayward/pull/219)
- **linux:** Leave the Welcome window out of the coverage, as every GTK window by [@TheDelta](https://github.com/TheDelta) in [#217](https://github.com/TheDelta/Trayward/pull/217)
- **linux:** The tray app in parts, and settings switches read off the UI thread by [@TheDelta](https://github.com/TheDelta) in [#220](https://github.com/TheDelta/Trayward/pull/220)
- **linux:** The wezterm test ends the server it started by [@TheDelta](https://github.com/TheDelta) in [#221](https://github.com/TheDelta/Trayward/pull/221)
- **linux:** A terminal has longer to start on a busy PC by [@TheDelta](https://github.com/TheDelta) in [#222](https://github.com/TheDelta/Trayward/pull/222)
- The built-in sounds, the daily budget's status and the simulated limit are in the core by [@TheDelta](https://github.com/TheDelta) in [#222](https://github.com/TheDelta/Trayward/pull/222)
- **stats:** What the statistics say about a period and a session is in the core once by [@TheDelta](https://github.com/TheDelta) in [#223](https://github.com/TheDelta/Trayward/pull/223)
- **stats:** The filters of a list of calls, its order and a period's setup are in the core by [@TheDelta](https://github.com/TheDelta) in [#223](https://github.com/TheDelta/Trayward/pull/223)
- **stats:** The weekly chart, a session's tokens and its subagents are worked out in the core by [@TheDelta](https://github.com/TheDelta) in [#223](https://github.com/TheDelta/Trayward/pull/223)
- **windows:** What a terminal switch says and which window it looks for are tested by [@TheDelta](https://github.com/TheDelta) in [#228](https://github.com/TheDelta/Trayward/pull/228)
- Complete changelogs, fewer rights for release workflows, more fuzzing; docs match the code by [@TheDelta](https://github.com/TheDelta) in [#229](https://github.com/TheDelta/Trayward/pull/229)
- The exe's manifest no longer names an old version of the app by [@TheDelta](https://github.com/TheDelta) in [#229](https://github.com/TheDelta/Trayward/pull/229)
- Npm run format runs only what fixes files, and the scripts show progress and what to do by [@TheDelta](https://github.com/TheDelta) in [#229](https://github.com/TheDelta/Trayward/pull/229)
- The fuzzer reaches every parser of outside input, and its seeds are what they read by [@TheDelta](https://github.com/TheDelta) in [#229](https://github.com/TheDelta/Trayward/pull/229)
- The taskbar's edges, the menu's side, odd bytes in transcripts and what a push may carry by [@TheDelta](https://github.com/TheDelta) in [#229](https://github.com/TheDelta/Trayward/pull/229)
- The live view's drawing is split into its header, banner, calls and buttons by [@TheDelta](https://github.com/TheDelta) in [#229](https://github.com/TheDelta/Trayward/pull/229)
- **release:** What decides about a release is in release.py, with tests by [@TheDelta](https://github.com/TheDelta) in [#230](https://github.com/TheDelta/Trayward/pull/230)
- **windows:** The window whose size is checked fits on a small screen by [@TheDelta](https://github.com/TheDelta) in [#230](https://github.com/TheDelta/Trayward/pull/230)
- **release:** Git gets only a commit's id and a version it was checked to be by [@TheDelta](https://github.com/TheDelta) in [#230](https://github.com/TheDelta/Trayward/pull/230)
- **release:** What comes from outside reaches git as input, never as an argument by [@TheDelta](https://github.com/TheDelta) in [#230](https://github.com/TheDelta/Trayward/pull/230)
- **settings:** An import Rust 1.85 takes too by [@TheDelta](https://github.com/TheDelta) in [#236](https://github.com/TheDelta/Trayward/pull/236)
- **release:** What licenses.py makes for each program by [@TheDelta](https://github.com/TheDelta) in [#246](https://github.com/TheDelta/Trayward/pull/246)
- Smaller functions and plainer code by [@TheDelta](https://github.com/TheDelta) in [#247](https://github.com/TheDelta/Trayward/pull/247)
- Ready for Rust 1.101, and smaller functions in the phone's page by [@TheDelta](https://github.com/TheDelta) in [#251](https://github.com/TheDelta/Trayward/pull/251)
- **web:** Three smaller functions in the phone's page by [@TheDelta](https://github.com/TheDelta) in [#251](https://github.com/TheDelta/Trayward/pull/251)

## [0.4.0] - 2026-12-20

### 🚀 Features

- **web:** The web companion, experimental: limits, sessions and live views on your phone; it may type, answer and stop by [@TheDelta](https://github.com/TheDelta) in [#156](https://github.com/TheDelta/Trayward/pull/156)
- The core can serve the web companion over HTTPS to paired devices only by [@TheDelta](https://github.com/TheDelta) in [#156](https://github.com/TheDelta/Trayward/pull/156)
- The web companion's certificate comes from a local CA, its port is exclusive, idle devices go by [@TheDelta](https://github.com/TheDelta) in [#156](https://github.com/TheDelta/Trayward/pull/156)
- The web companion can be switched on, listens on private networks, pairs phones by QR code by [@TheDelta](https://github.com/TheDelta) in [#156](https://github.com/TheDelta/Trayward/pull/156)
- The web companion's page shows limits, sessions and live views to paired phones by [@TheDelta](https://github.com/TheDelta) in [#156](https://github.com/TheDelta/Trayward/pull/156)
- The web companion's CA only vouches for addresses on local networks by [@TheDelta](https://github.com/TheDelta) in [#156](https://github.com/TheDelta/Trayward/pull/156)
- The web companion stays on local networks, cuts off slow clients and speaks only TLS 1.3 by [@TheDelta](https://github.com/TheDelta) in [#156](https://github.com/TheDelta/Trayward/pull/156)
- The web page makes no links of agent text, and device names can't fake their look by [@TheDelta](https://github.com/TheDelta) in [#156](https://github.com/TheDelta/Trayward/pull/156)
- A phone pairs with the web companion only once the PC's user allows it by [@TheDelta](https://github.com/TheDelta) in [#156](https://github.com/TheDelta/Trayward/pull/156)
- The web companion's live views need the Live view extension, as on the PC by [@TheDelta](https://github.com/TheDelta) in [#156](https://github.com/TheDelta/Trayward/pull/156)
- The web companion's live view has a bar at the bottom: the state, Top and End by [@TheDelta](https://github.com/TheDelta) in [#156](https://github.com/TheDelta/Trayward/pull/156)
- The web companion's server lets a phone send a session text, when switched on by [@TheDelta](https://github.com/TheDelta) in [#156](https://github.com/TheDelta/Trayward/pull/156)
- A phone the PC allows can type text into a session in a terminal, after a PIN by [@TheDelta](https://github.com/TheDelta) in [#156](https://github.com/TheDelta/Trayward/pull/156)
- A phone the PC allows can answer a session's dialog: allow or refuse once, or pick an option by [@TheDelta](https://github.com/TheDelta) in [#156](https://github.com/TheDelta/Trayward/pull/156)
- A phone can stop a session's turn, and send a text of several lines by [@TheDelta](https://github.com/TheDelta) in [#156](https://github.com/TheDelta/Trayward/pull/156)
- The web companion's page buzzes and beeps when a session starts needing you by [@TheDelta](https://github.com/TheDelta) in [#156](https://github.com/TheDelta/Trayward/pull/156)
- The live view answers a session's dialog from its window, one-time options only by [@TheDelta](https://github.com/TheDelta) in [#156](https://github.com/TheDelta/Trayward/pull/156)
- The web companion's page turns off browser features it never uses and keeps to itself by [@TheDelta](https://github.com/TheDelta) in [#156](https://github.com/TheDelta/Trayward/pull/156)
- The web companion's page installs as an app and notifies while in the background by [@TheDelta](https://github.com/TheDelta) in [#156](https://github.com/TheDelta/Trayward/pull/156)
- Phones send to and answer Claude Code sessions in WSL, and Go to session reaches them by [@TheDelta](https://github.com/TheDelta) in [#156](https://github.com/TheDelta/Trayward/pull/156)
- The phone's live view keeps Back at the top and shows only what fits the session's state by [@TheDelta](https://github.com/TheDelta) in [#156](https://github.com/TheDelta/Trayward/pull/156)
- The live view shows what the agent wrote in full, and a tool call's whole command by [@TheDelta](https://github.com/TheDelta) in [#156](https://github.com/TheDelta/Trayward/pull/156)
- Phones send to and answer Claude Code sessions in tmux in WSL, VS Code's WSL window too by [@TheDelta](https://github.com/TheDelta) in [#156](https://github.com/TheDelta/Trayward/pull/156)
- The web companion keeps a log of what phones did and tried, for the PC's user only by [@TheDelta](https://github.com/TheDelta) in [#156](https://github.com/TheDelta/Trayward/pull/156)
- A phone answers a question in full: an answer of its own, options to tick, several parts by [@TheDelta](https://github.com/TheDelta) in [#156](https://github.com/TheDelta/Trayward/pull/156)
- The live view as a chat, and a cover while the connection is down by [@TheDelta](https://github.com/TheDelta) in [#156](https://github.com/TheDelta/Trayward/pull/156)
- **flyout:** A newer release shows in the flyout, on the widget and on About, and can be skipped by [@TheDelta](https://github.com/TheDelta) in [#161](https://github.com/TheDelta/Trayward/pull/161) (fixes [#144](https://github.com/TheDelta/Trayward/issues/144))
- **settings:** A Welcome page on the first start and after an update; Instant updates is now Claude Code hooks by [@TheDelta](https://github.com/TheDelta) in [#162](https://github.com/TheDelta/Trayward/pull/162) (fixes [#138](https://github.com/TheDelta/Trayward/issues/138))

### 🐛 Fixes

- **notifications:** Every session that changes in one pass is pushed and published, not only one by [@TheDelta](https://github.com/TheDelta) in [#151](https://github.com/TheDelta/Trayward/pull/151)
- **notifications:** A limit warning due together with another limit's comes next, not never by [@TheDelta](https://github.com/TheDelta) in [#152](https://github.com/TheDelta/Trayward/pull/152)
- Kept statistics are saved even while Windows holds their file for a moment by [@TheDelta](https://github.com/TheDelta) in [#153](https://github.com/TheDelta/Trayward/pull/153)
- **sessions:** Background work (a shell, a subagent) no longer keeps a session working by [@TheDelta](https://github.com/TheDelta) in [#154](https://github.com/TheDelta/Trayward/pull/154)
- **settings:** The settings window reacts again after it was closed with a list open by [@TheDelta](https://github.com/TheDelta) in [#155](https://github.com/TheDelta/Trayward/pull/155)
- **web:** The page's calls it doesn't wait for say so (void) by [@TheDelta](https://github.com/TheDelta) in [#157](https://github.com/TheDelta/Trayward/pull/157)

### 🔒 Security

- Pushes to Gotify load nothing from a reply, wherever Markdown is read differently by [@TheDelta](https://github.com/TheDelta) in [#149](https://github.com/TheDelta/Trayward/pull/149)
- A saved password or token stays with its server and never goes to another by [@TheDelta](https://github.com/TheDelta) in [#148](https://github.com/TheDelta/Trayward/pull/148)

### 📚 Documentation

- The README shows the web companion on a phone, light and dark by [@TheDelta](https://github.com/TheDelta) in [#156](https://github.com/TheDelta/Trayward/pull/156)

### 📦 Dependencies

- Bump the dev-tools group with 4 updates by [@dependabot](https://github.com/apps/dependabot) in [#136](https://github.com/TheDelta/Trayward/pull/136)
- Bump the actions group across 1 directory with 2 updates by [@dependabot](https://github.com/apps/dependabot) in [#137](https://github.com/TheDelta/Trayward/pull/137)
- Bump coverage from 7.17.5 to 7.18.0 in the dev-tools group across 1 directory by [@dependabot](https://github.com/apps/dependabot) in [#135](https://github.com/TheDelta/Trayward/pull/135)
- Serde\_json 1.0.157 fixes three advisories; serde back to 1.0.228, as 1.0.229 was yanked by [@TheDelta](https://github.com/TheDelta) in [#140](https://github.com/TheDelta/Trayward/pull/140)
- Windows, windows-core and windows-numerics 0.101.0, together by [@TheDelta](https://github.com/TheDelta) in [#141](https://github.com/TheDelta/Trayward/pull/141)
- Bump the actions group with 2 updates by [@dependabot](https://github.com/apps/dependabot) in [#147](https://github.com/TheDelta/Trayward/pull/147)
- Bump the dev-tools group across 1 directory with 2 updates by [@dependabot](https://github.com/apps/dependabot) in [#146](https://github.com/TheDelta/Trayward/pull/146)
- Bump serde from 1.0.228 to 1.0.230 in /fuzz in the fuzz-crates group across 1 directory by [@dependabot](https://github.com/apps/dependabot) in [#145](https://github.com/TheDelta/Trayward/pull/145)

### 🧰 Maintenance

- **release:** The changelog's tests stay out of the repository whose git hook runs them by [@TheDelta](https://github.com/TheDelta) in [#139](https://github.com/TheDelta/Trayward/pull/139)
- Pull request titles may be 120 characters long, as Dependabot's grouped ones are by [@TheDelta](https://github.com/TheDelta) in [#150](https://github.com/TheDelta/Trayward/pull/150)
- The app decides on a phone's jobs in functions of its own, tested by [@TheDelta](https://github.com/TheDelta) in [#156](https://github.com/TheDelta/Trayward/pull/156)
- The checks before a key goes to a terminal run against a fake Claude Code, and in CI by [@TheDelta](https://github.com/TheDelta) in [#156](https://github.com/TheDelta/Trayward/pull/156)

## [0.3.0] - 2026-12-06

### 🚀 Features

- **flyout:** The weekly bar shows a day's use over its budget darker, and today wider by [@TheDelta](https://github.com/TheDelta) in [#28](https://github.com/TheDelta/Trayward/pull/28)
- **flyout:** A day too narrow for its name in the weekly bar shows its first letter by [@TheDelta](https://github.com/TheDelta) in [#29](https://github.com/TheDelta/Trayward/pull/29)
- **notifications:** A sound of its own when a cache runs out by [@TheDelta](https://github.com/TheDelta) in [#30](https://github.com/TheDelta/Trayward/pull/30)
- **settings:** Mute and snooze on the Notifications page by [@TheDelta](https://github.com/TheDelta) in [#31](https://github.com/TheDelta/Trayward/pull/31)
- **settings:** Away mode after any time up to 10 hours, or always by [@TheDelta](https://github.com/TheDelta) in [#32](https://github.com/TheDelta/Trayward/pull/32)
- **notifications:** The widget and the flyout show when sounds are muted or notifications snoozed by [@TheDelta](https://github.com/TheDelta) in [#33](https://github.com/TheDelta/Trayward/pull/33)
- **flyout:** What you missed stands out: done, not looked at in green, a cache running out in red by [@TheDelta](https://github.com/TheDelta) in [#34](https://github.com/TheDelta/Trayward/pull/34)
- **flyout:** A right-click on a session marks it as seen by [@TheDelta](https://github.com/TheDelta) in [#35](https://github.com/TheDelta/Trayward/pull/35)
- **flyout:** A merge or pull request's tooltip shows its branch and since when its state is by [@TheDelta](https://github.com/TheDelta) in [#36](https://github.com/TheDelta/Trayward/pull/36)
- **flyout:** A finished session stays listed 65 minutes after you looked at it by [@TheDelta](https://github.com/TheDelta) in [#37](https://github.com/TheDelta/Trayward/pull/37)
- **notifications:** Away mode can notify of a finished session and a cache running out, by switch by [@TheDelta](https://github.com/TheDelta) in [#39](https://github.com/TheDelta/Trayward/pull/39)
- **notifications:** An away push ends with an emoji for its state by [@TheDelta](https://github.com/TheDelta) in [#40](https://github.com/TheDelta/Trayward/pull/40)
- **settings:** Your own daily budget for any weekday, the other days share the rest by [@TheDelta](https://github.com/TheDelta) in [#41](https://github.com/TheDelta/Trayward/pull/41)
- **stats:** The weeks can be sorted, and show their sessions as a column by [@TheDelta](https://github.com/TheDelta) in [#42](https://github.com/TheDelta/Trayward/pull/42)
- **stats:** The weeks page shows the weekly limit's reset periods too, day by day by [@TheDelta](https://github.com/TheDelta) in [#43](https://github.com/TheDelta/Trayward/pull/43)
- The connection to an MQTT broker speaks TLS 1.3 and refuses revoked certificates by [@TheDelta](https://github.com/TheDelta) in [#83](https://github.com/TheDelta/Trayward/pull/83)
- The settings, statistics and flyout windows can be used with the keyboard by [@TheDelta](https://github.com/TheDelta) in [#119](https://github.com/TheDelta/Trayward/pull/119)
- Trayward follows Windows' contrast themes by [@TheDelta](https://github.com/TheDelta) in [#120](https://github.com/TheDelta/Trayward/pull/120)
- Screen readers can read and use the settings, statistics and flyout windows by [@TheDelta](https://github.com/TheDelta) in [#121](https://github.com/TheDelta/Trayward/pull/121)
- **notifications:** Away mode can send the agent's last reply along by [@TheDelta](https://github.com/TheDelta) in [#123](https://github.com/TheDelta/Trayward/pull/123)
- **notifications:** Pushes to Gotify render Markdown and take a priority for each kind by [@TheDelta](https://github.com/TheDelta) in [#124](https://github.com/TheDelta/Trayward/pull/124)
- **notifications:** Pushes to ntfy take a priority for each kind by [@TheDelta](https://github.com/TheDelta) in [#125](https://github.com/TheDelta/Trayward/pull/125)
- **sessions:** A live view shows what a session's agent writes and what it waits for by [@TheDelta](https://github.com/TheDelta) in [#128](https://github.com/TheDelta/Trayward/pull/128)
- **sessions:** The live view shows replies and prompts as formatted Markdown by [@TheDelta](https://github.com/TheDelta) in [#129](https://github.com/TheDelta/Trayward/pull/129)

### 🐛 Fixes

- **flyout:** The darker part of a day over its budget starts at a straight edge by [@TheDelta](https://github.com/TheDelta) in [#28](https://github.com/TheDelta/Trayward/pull/28)
- **flyout:** The Budgets bar colours each day by itself, not by the week's pace by [@TheDelta](https://github.com/TheDelta) in [#45](https://github.com/TheDelta/Trayward/pull/45)
- **sessions:** A subagent that ran to its end no longer shows as running in the background by [@TheDelta](https://github.com/TheDelta) in [#54](https://github.com/TheDelta/Trayward/pull/54)
- **sessions:** Lines Claude Code writes again no longer turn a session's context back by [@TheDelta](https://github.com/TheDelta) in [#55](https://github.com/TheDelta/Trayward/pull/55)
- **stats:** A session's MCP tools, servers and agent types stay right after a restart by [@TheDelta](https://github.com/TheDelta) in [#56](https://github.com/TheDelta/Trayward/pull/56)
- **notifications:** "free again" comes also when fresh numbers arrive right after the reset by [@TheDelta](https://github.com/TheDelta) in [#57](https://github.com/TheDelta/Trayward/pull/57)
- **notifications:** The pace warning waits for the week's own pace, not the past weeks' by [@TheDelta](https://github.com/TheDelta) in [#58](https://github.com/TheDelta/Trayward/pull/58)
- **settings:** A question or file picker no longer undoes what the widget's menu changed meanwhile by [@TheDelta](https://github.com/TheDelta) in [#59](https://github.com/TheDelta/Trayward/pull/59)
- **settings:** Text fields follow the window to a display with other scaling by [@TheDelta](https://github.com/TheDelta) in [#60](https://github.com/TheDelta/Trayward/pull/60)
- **settings:** A form keeps its typing focus after Alt+Tab, and Escape cancels it first by [@TheDelta](https://github.com/TheDelta) in [#61](https://github.com/TheDelta/Trayward/pull/61)
- **settings:** The hover highlight follows the pointer when a page's cards move by [@TheDelta](https://github.com/TheDelta) in [#62](https://github.com/TheDelta/Trayward/pull/62)
- **stats:** A session kept by two readers at once no longer loses the write by [@TheDelta](https://github.com/TheDelta) in [#70](https://github.com/TheDelta/Trayward/pull/70)
- **stats:** Calls answered next to a failed one are forgotten, and a too-big error counts once by [@TheDelta](https://github.com/TheDelta) in [#71](https://github.com/TheDelta/Trayward/pull/71)
- **sessions:** A session or reading in the state file that can't be read no longer loses the others by [@TheDelta](https://github.com/TheDelta) in [#73](https://github.com/TheDelta/Trayward/pull/73)
- Extensions written all the time are still read, and a broken folder watch is made anew by [@TheDelta](https://github.com/TheDelta) in [#74](https://github.com/TheDelta/Trayward/pull/74)
- **hooks:** A settings.json that links to a missing file stays a link by [@TheDelta](https://github.com/TheDelta) in [#75](https://github.com/TheDelta/Trayward/pull/75)
- Looking up the GPG signing key never starts GnuPG's agent by [@TheDelta](https://github.com/TheDelta) in [#76](https://github.com/TheDelta/Trayward/pull/76)
- A tool that takes too long is stopped with what it started by [@TheDelta](https://github.com/TheDelta) in [#77](https://github.com/TheDelta/Trayward/pull/77)
- Huge numbers in transcripts and answers no longer overflow the times worked out from them by [@TheDelta](https://github.com/TheDelta) in [#78](https://github.com/TheDelta/Trayward/pull/78)
- Merge and pull requests are found for many sessions on one host too by [@TheDelta](https://github.com/TheDelta) in [#81](https://github.com/TheDelta/Trayward/pull/81)
- The system monitor no longer shows a network spike when an adapter comes up by [@TheDelta](https://github.com/TheDelta) in [#84](https://github.com/TheDelta/Trayward/pull/84)
- **widget:** Putting the widget on a taskbar or taking it off never waits for Explorer by [@TheDelta](https://github.com/TheDelta) in [#85](https://github.com/TheDelta/Trayward/pull/85)
- **widget:** A display that wakes up late no longer moves the widget to the main taskbar by [@TheDelta](https://github.com/TheDelta) in [#86](https://github.com/TheDelta/Trayward/pull/86)
- **hooks:** The settings say when hooks can't arrive because Trayward runs as administrator by [@TheDelta](https://github.com/TheDelta) in [#87](https://github.com/TheDelta/Trayward/pull/87)
- **sessions:** Switching to a session's terminal always gives the tab its title back by [@TheDelta](https://github.com/TheDelta) in [#88](https://github.com/TheDelta/Trayward/pull/88)
- **sessions:** Sessions archived in VS Code stay archived while VS Code writes its state by [@TheDelta](https://github.com/TheDelta) in [#89](https://github.com/TheDelta/Trayward/pull/89)
- **widget:** The widget's menu opens off the taskbar, wherever the taskbar is by [@TheDelta](https://github.com/TheDelta) in [#91](https://github.com/TheDelta/Trayward/pull/91)
- **sessions:** Switching to a terminal lets only Trayward's helper take the foreground by [@TheDelta](https://github.com/TheDelta) in [#92](https://github.com/TheDelta/Trayward/pull/92)
- The build picks the resource compiler for the machine it runs on by [@TheDelta](https://github.com/TheDelta) in [#93](https://github.com/TheDelta/Trayward/pull/93)
- **settings:** Pasting a mailbox folder on a network drive no longer freezes Trayward by [@TheDelta](https://github.com/TheDelta) in [#95](https://github.com/TheDelta/Trayward/pull/95)
- **stats:** Statistics that come after their window closed aren't kept by [@TheDelta](https://github.com/TheDelta) in [#96](https://github.com/TheDelta/Trayward/pull/96)
- **usage:** A change of plan is noticed when the reset time wobbles too by [@TheDelta](https://github.com/TheDelta) in [#98](https://github.com/TheDelta/Trayward/pull/98)
- **demo:** The demo no longer reads VS Code's own settings by [@TheDelta](https://github.com/TheDelta) in [#99](https://github.com/TheDelta/Trayward/pull/99)
- A clock that was set back no longer stops the update check for a while by [@TheDelta](https://github.com/TheDelta) in [#100](https://github.com/TheDelta/Trayward/pull/100)
- **notifications:** The weekly summary isn't lost when Trayward quits before it shows by [@TheDelta](https://github.com/TheDelta) in [#101](https://github.com/TheDelta/Trayward/pull/101)
- **stats:** The command that resumes a session works in folders with brackets by [@TheDelta](https://github.com/TheDelta) in [#103](https://github.com/TheDelta/Trayward/pull/103)
- **stats:** The context size chart keeps its peaks, its drops and its end by [@TheDelta](https://github.com/TheDelta) in [#104](https://github.com/TheDelta/Trayward/pull/104)
- **settings:** Text fields no longer flicker while the settings window changes by [@TheDelta](https://github.com/TheDelta) in [#105](https://github.com/TheDelta/Trayward/pull/105)
- **settings:** Number fields take only the digits of what's pasted by [@TheDelta](https://github.com/TheDelta) in [#106](https://github.com/TheDelta/Trayward/pull/106)
- **settings:** The settings and statistics windows follow the apps' light or dark mode by [@TheDelta](https://github.com/TheDelta) in [#107](https://github.com/TheDelta/Trayward/pull/107)
- **stats:** Going back returns to a list searched and scrolled as it was left by [@TheDelta](https://github.com/TheDelta) in [#108](https://github.com/TheDelta/Trayward/pull/108)
- **notifications:** A pushed reply keeps more, is cut between words and breaks lines at `<br>` by [@TheDelta](https://github.com/TheDelta) in [#124](https://github.com/TheDelta/Trayward/pull/124)

### ⚡ Performance

- The state file is written every half minute at most, not every two seconds by [@TheDelta](https://github.com/TheDelta) in [#67](https://github.com/TheDelta/Trayward/pull/67)
- **widget:** The week's plan is worked out once per frame, without copying the readings by [@TheDelta](https://github.com/TheDelta) in [#68](https://github.com/TheDelta/Trayward/pull/68)
- **sessions:** Very long transcript lines are read in linear time by [@TheDelta](https://github.com/TheDelta) in [#72](https://github.com/TheDelta/Trayward/pull/72)
- **widget:** The taskbar and terminal tabs are looked at for only the elements needed by [@TheDelta](https://github.com/TheDelta) in [#90](https://github.com/TheDelta/Trayward/pull/90)
- **stats:** Clicking through the statistics counts one page at a time by [@TheDelta](https://github.com/TheDelta) in [#102](https://github.com/TheDelta/Trayward/pull/102)

### 🔒 Security

- A revoked certificate is refused for HTTPS by [@TheDelta](https://github.com/TheDelta) in [#82](https://github.com/TheDelta/Trayward/pull/82)

### 📚 Documentation

- The README and the flyout's screenshots show what changed since 0.2.1 by [@TheDelta](https://github.com/TheDelta) in [#49](https://github.com/TheDelta/Trayward/pull/49)
- The bug form lists every part of Trayward to choose from by [@TheDelta](https://github.com/TheDelta) in [#112](https://github.com/TheDelta/Trayward/pull/112)
- Sonar-project.properties and AGENTS.md say what the tests do now by [@TheDelta](https://github.com/TheDelta) in [#113](https://github.com/TheDelta/Trayward/pull/113)
- The roadmap lists what accessibility still lacks, as nice to have by [@TheDelta](https://github.com/TheDelta) in [#127](https://github.com/TheDelta/Trayward/pull/127)

### 📦 Dependencies

- Bump the dev-tools group across 1 directory with 3 updates by [@dependabot](https://github.com/apps/dependabot) in [#46](https://github.com/TheDelta/Trayward/pull/46)
- Bump the actions group across 1 directory with 3 updates by [@dependabot](https://github.com/apps/dependabot) in [#47](https://github.com/TheDelta/Trayward/pull/47)
- Bump the dev-tools group across 1 directory with 3 updates by [@dependabot](https://github.com/apps/dependabot) in [#48](https://github.com/TheDelta/Trayward/pull/48)

### 🧰 Maintenance

- Npm start, demo, stop and build work from WSL too, with Windows' cargo by [@TheDelta](https://github.com/TheDelta) in [#50](https://github.com/TheDelta/Trayward/pull/50)
- Npm 12 is fine besides npm 11, without a warning by [@TheDelta](https://github.com/TheDelta) in [#51](https://github.com/TheDelta/Trayward/pull/51)
- The title help runs after the Pull request workflow, not on pull\_request\_target by [@TheDelta](https://github.com/TheDelta) in [#53](https://github.com/TheDelta/Trayward/pull/53)
- **release:** The notes' spell check runs in a job of its own, away from the release bot's token by [@TheDelta](https://github.com/TheDelta) in [#63](https://github.com/TheDelta/Trayward/pull/63)
- "Core on Linux" runs the core's tests too, not only Clippy by [@TheDelta](https://github.com/TheDelta) in [#64](https://github.com/TheDelta/Trayward/pull/64)
- **hooks:** The pre-push hook works off Windows too, with the core's checks by [@TheDelta](https://github.com/TheDelta) in [#65](https://github.com/TheDelta/Trayward/pull/65)
- The title help checks with a read-only token and comments from a job of its own by [@TheDelta](https://github.com/TheDelta) in [#66](https://github.com/TheDelta/Trayward/pull/66)
- The fuzzer checks for overflows, and reaches the parsers it missed by [@TheDelta](https://github.com/TheDelta) in [#79](https://github.com/TheDelta/Trayward/pull/79)
- **sessions:** The console title is the marker only while looking by [@TheDelta](https://github.com/TheDelta) in [#88](https://github.com/TheDelta/Trayward/pull/88)
- **sessions:** The console title is the marker only while looking by [@TheDelta](https://github.com/TheDelta) in [#89](https://github.com/TheDelta/Trayward/pull/89)
- **sessions:** Every VS Code database is read, and a failing query counts as unread by [@TheDelta](https://github.com/TheDelta) in [#89](https://github.com/TheDelta/Trayward/pull/89)
- **sessions:** A tab that isn't there isn't selected by [@TheDelta](https://github.com/TheDelta) in [#90](https://github.com/TheDelta/Trayward/pull/90)
- **sessions:** A busy runner's UI Automation time-out doesn't fail the tab test by [@TheDelta](https://github.com/TheDelta) in [#90](https://github.com/TheDelta/Trayward/pull/90)
- **sessions:** The helper's answer is read, and a helper that can't start is an error by [@TheDelta](https://github.com/TheDelta) in [#92](https://github.com/TheDelta/Trayward/pull/92)
- The apps' theme is read as well as the taskbar's by [@TheDelta](https://github.com/TheDelta) in [#107](https://github.com/TheDelta/Trayward/pull/107)
- **stats:** The statistics window's layout and drawing are checked to match by [@TheDelta](https://github.com/TheDelta) in [#109](https://github.com/TheDelta/Trayward/pull/109)
- Npm run demo closes the running demo before it builds by [@TheDelta](https://github.com/TheDelta) in [#110](https://github.com/TheDelta/Trayward/pull/110)
- **release:** The release build stops after 45 minutes by [@TheDelta](https://github.com/TheDelta) in [#111](https://github.com/TheDelta/Trayward/pull/111)
- The Python tools install on your PC as in CI, from wheels only by [@TheDelta](https://github.com/TheDelta) in [#114](https://github.com/TheDelta/Trayward/pull/114)
- The windows share their frame code: DPI scale, title bar, corners, placing, painting by [@TheDelta](https://github.com/TheDelta) in [#115](https://github.com/TheDelta/Trayward/pull/115)
- The shared frame code is tested on real windows, which are never shown by [@TheDelta](https://github.com/TheDelta) in [#115](https://github.com/TheDelta/Trayward/pull/115)
- App.rs is split into state, window procedures, actions, notifications and views by [@TheDelta](https://github.com/TheDelta) in [#116](https://github.com/TheDelta/Trayward/pull/116)
- **settings:** The settings window is split into its window, layout, pages, forms, status by [@TheDelta](https://github.com/TheDelta) in [#117](https://github.com/TheDelta/Trayward/pull/117)
- **stats:** The statistics window is split into its window, shared parts and pages by [@TheDelta](https://github.com/TheDelta) in [#118](https://github.com/TheDelta/Trayward/pull/118)

## [0.2.1] - 2026-11-22

### 🐛 Fixes

- The update check finds a release whatever the case of the repository's name by [@TheDelta](https://github.com/TheDelta) in [#26](https://github.com/TheDelta/Trayward/pull/26)

### 🧰 Maintenance

- The core's parsers fuzzed, with cargo-fuzz in CI by [@TheDelta](https://github.com/TheDelta) in [#25](https://github.com/TheDelta/Trayward/pull/25)

## [0.2.0] - 2026-11-22

### 🚀 Features

- **settings:** Where trayward.exe is, on the About page, with its folder to open by [@TheDelta](https://github.com/TheDelta) in [#20](https://github.com/TheDelta/Trayward/pull/20)

### 🐛 Fixes

- **settings:** Each short help text once, with its German beside it by [@TheDelta](https://github.com/TheDelta) in [#22](https://github.com/TheDelta/Trayward/pull/22)

### 📚 Documentation

- The Scorecard badge and link name the repository as GitHub spells it by [@TheDelta](https://github.com/TheDelta) in [#21](https://github.com/TheDelta/Trayward/pull/21)

### 🧰 Maintenance

- **release:** The release commit is made through the API, so GitHub signs it by [@TheDelta](https://github.com/TheDelta) in [#19](https://github.com/TheDelta/Trayward/pull/19)
- All German in one file per crate, i18n/de.rs by [@TheDelta](https://github.com/TheDelta) in [#23](https://github.com/TheDelta/Trayward/pull/23)

## [0.1.0] - 2026-11-22

The first public release: your coding agents' usage limits and sessions in the taskbar.
Tested on Windows 11 with Claude Code. OpenAI's Codex CLI and GitHub Copilot's agent are
supported too, but untested so far: feedback is welcome. Linux, macOS and a signed exe are on
the roadmap. Built in the open: about 450 tests (about 91 % coverage), CodeQL, SonarQube Cloud
and OpenSSF Scorecard, and the exe built by GitHub Actions with a provenance attestation.

### 🚀 Features

- **Limits in the taskbar:** the weekly and 5-hour limits next to the clock, with the
  plan name on plans without a 5-hour limit, and an optional simulated 5-hour limit.
- **On every taskbar you want:** the main one, all of them, or the taskbars of the
  displays you choose; at any edge of the screen (at the left or right, above the tray: two
  lines on a taskbar with labels, a column on one without).
- **Room of its own:** optionally on Windows' Widgets button, which app buttons keep
  away from, wherever Windows puts it. What doesn't fit there gives way step by step (the
  usage bars, then the system monitor a column at a time, then slim), and the settings say
  what's left out.
- **Slim mode:** a narrower widget, its limits taking turns; today's limit takes turns
  with the 5-hour one in the normal widget.
- **Flyout:** reset times, the weekly limit split into days from midnight, each with its
  budget (what a day leaves goes to the days after it), even pace and where your pace
  leads. Pointing at a day shows what it used against its budget, what it saved, and how
  the week stands after it ("Week after this day: 3.0% under pace").
- **Fable's own limit:** on plans that give Fable a share of the weekly limit, its use
  and reset under Weekly; on by default.
- **Every session:** Claude Code sessions on Windows and in WSL with status, title, VS
  Code window, model, context size, tokens, running agents, the prompt cache timer,
  archived sessions, and background work that is still running (👀 Watching). A click
  opens the session in VS Code.
- **Instant updates:** optional hooks for immediate status changes and agent counts.
- **Notifications:** bubbles and synthesised sounds when a session needs you or is
  done, or your own WAV files; warnings when a limit gets close or your pace would use
  up the week early, at levels you choose, and when a limit is free again. Quiet while
  you present, play full screen, have Do not disturb on or snoozed them.
- **Countdown:** a nearly used-up limit shows the time until it resets.
- **Weekly summary:** a bubble on Monday morning about last week, and every week listed in
  the statistics, saved once it's over.
- **MQTT and Home Assistant:** limits (each agent's), sessions and events on your
  broker; Home Assistant finds the entities by itself (MQTT discovery). Over TCP or TLS
  (`mqtts://`); the broker typed in a form (host, port, user name, password) or pasted
  as an address. Sensors for sessions needing you, working and done, and for prompt caches
  about to expire; a limit your plan doesn't have (the 5-hour one on Ultra) gets no
  entity. Off by default.
- **Kept statistics:** sessions' numbers stay after Claude Code deletes their
  transcripts (Settings → Sessions).
- **Update check:** once a day, GitHub's newest release; a bubble and a menu entry when
  there's a newer one. Switch it off in Settings → About.
- **About page** in the settings: version, who made Trayward, the source code.
- **Away mode:** while you're away from the PC, sessions that need you go to your phone.
  Pick the service and fill in what it needs: ntfy (server, topic, access token), Gotify
  (server and app token), a Discord or Slack webhook, or any address that takes JSON; or
  paste an address. `http://` too, for a server on your own network. Kept encrypted;
  Remove forgets it. Off by default.
- **Merge requests and pipelines:** optionally, each session's merge or pull request
  and its pipeline, your own open ones in the flyout, and bubbles when a pipeline ends
  or a request is merged (in the flyout, as bubbles, or both); through `glab` and `gh`,
  with their own login or a read-only token you give Trayward (kept in Windows Credential
  Manager). The settings show whether the tools are found and logged in, and when a token
  runs out.
- **Codex:** OpenAI's Codex CLI as a second provider: its limits next to Claude's,
  its sessions in the list, read from its own files.
- **Copilot:** GitHub Copilot's agent (the CLI and the agent in VS Code): its sessions
  and statistics, and optionally its monthly limit through `gh`.
- **System monitor:** CPU, memory, GPU, network and disk next to the limits, with small
  graphs; off by default.
- **Session mailbox:** for sessions that leave each other messages in a shared folder:
  what's unread and handled, in the flyout; the folder is remembered once found. Off by
  default.
- **Your own extensions:** programs of your own write a JSON file, and Trayward shows its
  rows (a progress bar, a time, a text) in the tooltip and the flyout. Only read: nothing
  in it is run, opened or sent. Read when the file changes; each extension switched on
  one by one. Off by default; the format is in `docs/extensions.md`.
- **Terminal sessions:** a click brings the terminal to the front, in Windows
  Terminal on the session's tab.
- **Pin a session** to the taskbar, with its state or cache timer.
- **Tooltip** on the widget with the limits, their reset times and the sessions.
- **Without Claude Code:** on a PC with only Codex or Copilot, Trayward shows theirs and
  asks Anthropic for nothing.
- **Your plan, in style:** each plan's name has its own look; Ultra a badge that
  shines while you look at it.
- **Statistics:** today, 7 days, 30 days or all time, and per session: prompts, tokens,
  API value, turns, when you work, tools, commands, common failures, files and
  storage; searchable, sortable lists, CSV export, and the overview compared with the
  period before. A session's page copies the command that resumes it. Per project too,
  with which models wrote how much (share and tokens). With kept statistics, they open
  without reading every transcript again.
- **GPG key timer:** how long git can still sign commits without asking, and in the settings
  whether git signs with GnuPG and the key is found; off by default.
- **Settings window** in the style of Windows 11, light and dark, in English and German,
  with a **?** on every setting and every page: a short help on hover, the full help on
  click; drop-down lists, buttons and text fields like Windows' own, and status lines in
  colour. Optional features are extensions: switched on on the Extensions page, each adds
  its page (system monitor, away mode, MQTT, mailbox, your own extensions) or its part of
  the flyout (merge and pull requests, the GPG key timer).
- **Demo mode** (`--demo`): made-up sessions, usage and statistics, for screenshots
  and trying it out, as a Max or an Ultra plan.

[Unreleased]: https://github.com/TheDelta/Trayward/compare/v0.7.0...HEAD
[0.7.0]: https://github.com/TheDelta/Trayward/compare/v0.6.0...v0.7.0
[0.6.0]: https://github.com/TheDelta/Trayward/compare/v0.5.0...v0.6.0
[0.5.0]: https://github.com/TheDelta/Trayward/compare/v0.4.0...v0.5.0
[0.4.0]: https://github.com/TheDelta/Trayward/compare/v0.3.0...v0.4.0
[0.3.0]: https://github.com/TheDelta/Trayward/compare/v0.2.1...v0.3.0
[0.2.1]: https://github.com/TheDelta/Trayward/compare/v0.2.0...v0.2.1
[0.2.0]: https://github.com/TheDelta/Trayward/compare/v0.1.0...v0.2.0
[0.1.0]: https://github.com/TheDelta/Trayward/releases/tag/v0.1.0

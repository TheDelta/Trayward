# trayward-ci: CI runners and pipelines in Trayward's flyout

A small program of its own, not part of Trayward: it asks your GitLab servers for their CI runners and
pipelines and writes them into [an extension file](../../docs/extensions.md), which Trayward shows right
after your merge requests:

```text
GitLab · gitlab.example.com
Pipelines              ● 3 pending   ● 5 running
Runners                        1 active · 1 idle
● build-1                          active 2 jobs
● build-2                                   idle
Projects
group/web              ● 1 pending   ● 2 running
```

It only reads: nothing on the server is started, stopped or changed. GitLab for now (tried with 19.6);
GitHub is to follow.

Point at a runner to see what it works on: each job with its project, pipeline and branch, when it was
queued and started, how long it waited, and how long it has been running.

## Setting it up

It takes a Trayward newer than 0.4.0: that one shows an error instead of so many rows.

1. Build it (there's no download yet), in this folder: `cargo build --release`. The program is then
   `target/release/trayward-ci` (`.exe` on Windows); put it where you like.
2. It needs [glab](https://gitlab.com/gitlab-org/cli), GitLab's command-line tool, in your PATH, and a login
   (below).
3. Try it: `trayward-ci --once` says what it found, or what's wrong.
4. In Trayward: Settings → **Extensions** → **Your custom extensions** on, then switch on the server's card.

There's nothing to configure for that. It finds your servers by the logins there are:

- **Trayward's tokens:** every GitLab server you gave Trayward a token for (Settings → **GitLab and
  GitHub**). They're read from Windows Credential Manager or the desktop's keyring; a token goes to glab as
  an environment variable, never as an argument, and is never written or shown.
- **glab's own login**, for its default server (`glab config get host`): `glab auth login --hostname
gitlab.example.com`, then `glab config set -g host gitlab.example.com`. Its other servers aren't looked
  for, as glab can only list them by logging in to each, and where `GITLAB_TOKEN` or a wrapper sets one
  token for all of them, every server would get it. List those in [a settings file](#a-settings-file).

A server it found once stays, also while its login is locked or expired: its rows then say so. A server
known by Trayward's token alone is never asked with glab's login instead. To be rid of one, switch its card
off; or take its login away, stop the program, delete the server's file and start it again.

## Options

The server's card in Trayward's settings has **Options**. A change
counts within seconds. While the card is switched off, the server isn't asked at all.

| Option        | What it is                                                                                                                                                                                                                                   |
| ------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| **Login**     | Trayward's token or glab's own. Only there when both exist.                                                                                                                                                                                  |
| **Runners**   | **What the login may see**: all of the server's (at most the first 100) if you're an administrator, else your own. **All**, **Only yours** (those of projects and groups you manage), or **None**.                                           |
| **Pipelines** | **What the login may see**: all projects if you're an administrator, else those you're a member of. **Every project's** (at most the first 1000, or 200 where the server takes only few at once), **Only those of your projects**, **None**. |
| **Update**    | How often the server is asked: every 30 seconds to every 15 minutes, a minute unless you pick another.                                                                                                                                       |

### What a login needs

`read_api`; for all of a server's runners it must be an administrator's (with `admin_mode` too, where the
server uses Admin Mode). **A token that may not read runners gets an empty list and no error**: the flyout
then says "none visible". If glab's own login may, pick it under **Login**.

What runs on a runner is known for the server's jobs to administrators (the first 100), to everyone else
for the ten busiest of the projects counted.

## A settings file

Only for what the options don't have: other servers of glab's, a list of projects, another way to run
glab. `config.json` in `%APPDATA%\trayward-ci\` (on Linux `~/.config/trayward-ci/`), or next to the program;
start the program again after a change. What it says is where the options start from: what you pick in
Trayward wins.

```json
{
  "glab": ["wsl.exe", "-e", "glab"],
  "servers": [
    { "forge": "gitlab", "host": "gitlab.example.com", "pipelines": ["group/web", "group/app"] }
  ]
}
```

| Setting   | Default        | What it is                                                                               |
| --------- | -------------- | ---------------------------------------------------------------------------------------- |
| `every`   | `60`           | Seconds between two updates, at least `30`.                                              |
| `glab`    | glab from PATH | Another way to run glab with its own login, as a list. Trayward's tokens never go to it. |
| `find`    | `true`         | `false`: only the servers listed here.                                                   |
| `servers` | none           | Up to five servers, a file for each (Trayward reads at most five files in total).        |

Each server:

| Setting     | Default           | What it is                                                                              |
| ----------- | ----------------- | --------------------------------------------------------------------------------------- |
| `forge`     | required          | `gitlab`.                                                                               |
| `host`      | required          | The server's name, like `gitlab.example.com`.                                           |
| `label`     | GitLab · the host | Its heading in the flyout.                                                              |
| `auth`      | what there is     | `trayward` or `glab`. Without it Trayward's token when there is one, else glab's login. |
| `runners`   | `auto`            | `auto`, `all`, `mine` or `none`, as the option.                                         |
| `pipelines` | `auto`            | `auto`, `all`, `member` or `none`, as the option, or a list of projects.                |

## Keeping it running

- **Windows**, from Task Scheduler at log-on, without a window: program `conhost.exe`, arguments
  `--headless "C:\path\to\trayward-ci.exe"`.
- **Linux**, as a systemd user service, `~/.config/systemd/user/trayward-ci.service`:

  ```ini
  [Unit]
  Description=CI runners and pipelines for Trayward

  [Service]
  ExecStart=%h/.local/bin/trayward-ci
  Restart=on-failure

  [Install]
  WantedBy=default.target
  ```

  Then `systemctl --user enable --now trayward-ci`.

- **A scheduler of your own:** `trayward-ci --once`. Give it how often that is in seconds
  (`--every 300`): when three updates are missing, the flyout shows the rows as out of date.

## When something fails

The last rows stay, with when they were right and the reason in red above them.

**Rate limits:** when the server wants fewer requests (HTTP 429), it waits as long as the server says, at
least one interval, and twice as long each time (up to 15 minutes of its own accord). The flyout counts
down to the next try. The wait holds after a restart and with `--once` too. An update takes two requests
and one more for every further hundred projects, and one for the running jobs if you aren't an administrator.

## Removing it

Stop the program, then delete it, its settings and the files `trayward-ci-….json` and `gitlab-….options` in
Trayward's extensions folder (Settings → **Custom extensions** → **Open**).

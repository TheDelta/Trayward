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

## Setting it up

1. Build it (there's no download yet), in this folder: `cargo build --release`. The program is then
   `target/release/trayward-ci` (`.exe` on Windows); put it where you like.
2. It needs [glab](https://gitlab.com/gitlab-org/cli), GitLab's command-line tool, in your PATH.
3. Write `config.json` into `%APPDATA%\trayward-ci\` (on Linux `~/.config/trayward-ci/`), or next to the
   program:

   ```json
   {
     "every": 60,
     "servers": [{ "forge": "gitlab", "host": "gitlab.example.com" }]
   }
   ```

4. Try it: `trayward-ci --once` says what it found, or what's wrong.
5. In Trayward: Settings → **Extensions** → **Your custom extensions** on, then switch on the server's card.

## Settings

| Setting   | Default  | What it is                                                                        |
| --------- | -------- | --------------------------------------------------------------------------------- |
| `every`   | `60`     | Seconds between two updates, at least `30`.                                       |
| `servers` | required | Up to five servers, a file for each (Trayward reads at most five files in total). |

Each server:

| Setting     | Default           | What it is                                                                                                                                                                 |
| ----------- | ----------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `forge`     | required          | `gitlab`.                                                                                                                                                                  |
| `host`      | required          | The server's name, like `gitlab.example.com`.                                                                                                                              |
| `label`     | GitLab · the host | Its heading in the flyout.                                                                                                                                                 |
| `auth`      | `glab`            | `glab`: glab's own login. `trayward`: the token you gave Trayward for this server (see below).                                                                             |
| `runners`   | `auto`            | `auto`: all of the server's if you're an administrator, else your own. `all`, `mine` (those of projects and groups you manage), `none`.                                    |
| `pipelines` | `auto`            | `auto`: all projects if you're an administrator, else those you're a member of. `all` (at most the first 1000), `member`, `none`, or a list: `["group/web", "group/app"]`. |
| `command`   | glab from PATH    | Another way to run glab, as a list: `["wsl.exe", "-e", "glab"]`. Only with `"auth": "glab"`.                                                                               |

### The login

- **glab's own:** `glab auth login --hostname gitlab.example.com`.
- **Trayward's token** (`"auth": "trayward"`): read from Windows Credential Manager or the desktop's
  keyring, where Trayward keeps it for your merge requests. It goes to glab as an environment variable,
  never as an argument, and is never written or shown.

The token needs `read_api`; for all of a server's runners it must be an administrator's (with `admin_mode`
too, where the server uses Admin Mode). **A token that may not read runners gets an empty list and no
error**: the flyout then says "none visible".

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

- **A scheduler of your own:** `trayward-ci --once`. Set `every` to how often it runs: when three updates
  are missing, the flyout shows the rows as out of date.

## When something fails

The last rows stay, with when they were right and the reason in red above them.

**Rate limits:** when the server wants fewer requests (HTTP 429), it waits as long as the server says, at
least one interval, and twice as long each time (up to 15 minutes of its own accord). The flyout counts
down to the next try. The wait holds after a restart and with `--once` too. An update takes two requests,
and one more for every further hundred projects.

## Removing it

Stop the program, then delete it, its settings and the files `trayward-ci-….json` in Trayward's extensions
folder (Settings → **Custom extensions** → **Open**).

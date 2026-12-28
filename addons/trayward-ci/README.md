# trayward-ci: CI runners and pipelines in Trayward's flyout

A small program of its own beside Trayward: it asks GitLab and GitHub for your CI runners and
pipelines and writes them into [extension files](../../docs/extensions.md), one for each server, which
Trayward shows right after your merge and pull requests:

```text
GitLab · gitlab.example.com
Pipelines              ● 3 pending   ● 5 running
Runners                        1 active · 1 idle
● build-1                          active 2 jobs
● build-2                                   idle
Projects
group/web              ● 1 pending   ● 2 running

GitHub
Workflow runs          ● 1 queued    ● 2 running
Runners                                  1 active
● my-pc                            active 1 job
Repositories
me/app                 ● 1 queued    ● 2 running
```

It only reads: nothing on the server is started, stopped or changed. Tried with GitLab 19.6 and
github.com; how self-hosted runners show for GitHub is tested with made-up answers only, so far.

Point at a runner to see what it works on: each job with its project, pipeline and branch, when it was
queued and started, how long it waited, and how long it has been running.

## Setting it up

**On Windows**, put `trayward-ci.exe` next to `trayward.exe`, both from the same release (newer than 0.5.0), and switch on
Settings → **Extensions** → **CI runners and pipelines**. Trayward checks that the file is the released one, starts it
without a window, switches your servers' cards on and ends it when Trayward ends. You still need `glab` or `gh` with a
login (steps 2 and below); step 4 and "Keeping it running" are done for you then.

**On Linux, or to run it yourself:**

It needs Trayward 0.5.0 or newer (0.4.0 shows an error instead of so many rows) and has the version of
the Trayward it was released with: take both from the same release.

1. Download it from the [latest release](https://github.com/TheDelta/Trayward/releases/latest) and put it where
   you like:
   - **Windows:** `trayward-ci.exe`. Like `trayward.exe` it isn't code-signed yet: SmartScreen may warn, and
     Smart App Control may block it.
   - **Linux** (x86-64; Ubuntu 24.04, Debian 13, Fedora 45 or newer): `trayward-ci-linux-x86_64`, for example
     `install -Dm755 trayward-ci-linux-x86_64 ~/.local/bin/trayward-ci`.

   `trayward-ci-SHA256SUMS.txt` has their SHA-256 sums, and `gh attestation verify <file> --owner TheDelta`
   checks that GitHub built them from this repository. Or build it yourself, in this folder:
   `cargo build --release` puts it into `target/release/`.

2. It needs [glab](https://gitlab.com/gitlab-org/cli) for GitLab and [gh](https://cli.github.com) for GitHub,
   their command-line tools, in your PATH, and a login (below).
3. Try it: `trayward-ci --once` says what it found, or what's wrong.
4. In Trayward: Settings → **Extensions** → **Your custom extensions** on, then switch on the server's card.

There's nothing to configure for that. It finds your servers by the logins there are:

- **Trayward's tokens:** every server you gave Trayward a token for (Settings → **GitLab and
  GitHub**). They're read from Windows Credential Manager or the desktop's keyring; a token goes to glab
  or gh as an environment variable, never as an argument, and is never written or shown.
- **glab's own login**, for its default server (`glab config get host`): `glab auth login --hostname
gitlab.example.com`, then `glab config set -g host gitlab.example.com`. Its other servers aren't looked
  for, as glab can only list them by logging in to each, and where `GITLAB_TOKEN` or a wrapper sets one
  token for all of them, every server would get it. List those in [a settings file](#a-settings-file).
- **gh's own login** for github.com (`gh auth login`). List a GitHub Enterprise server in the settings file.

A server it found once stays, also while its login is locked or expired: its rows then say so. A server
known by Trayward's token alone is never asked with glab's or gh's login instead. To be rid of one, switch its card
off; or take its login away, stop the program, delete the server's file and start it again.

## Options

The server's card in Trayward's settings has **Options**. A change
counts within seconds. While the card is switched off, the server isn't asked at all.

| Option        | What it is                                                                                                                                                                                                                                   |
| ------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| **Login**     | Trayward's token or the tool's own. Only there when both exist.                                                                                                                                                                              |
| **Runners**   | **What the login may see**: all of the server's (at most the first 100) if you're an administrator, else your own. **All**, **Only yours** (those of projects and groups you manage), or **None**.                                           |
| **Pipelines** | **What the login may see**: all projects if you're an administrator, else those you're a member of. **Every project's** (at most the first 1000, or 200 where the server takes only few at once), **Only those of your projects**, **None**. |
| **Update**    | How often the server is asked: every 30 seconds to every 15 minutes, a minute unless you pick another.                                                                                                                                       |

GitHub has less to pick from:

| Option            | What it is                                                                                                                                                                                                                      |
| ----------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| **Runners**       | **What the login may see**: self-hosted runners of your organizations, and of the 30 repositories you administer that were pushed to last. Or **None**. GitHub's own runners aren't listed.                                     |
| **Workflow runs** | **All your repositories'**: also your organizations' and those you work on. **Only those you own**, or **None**. GitHub has no count of everything, so it's the repositories pushed to in the last week, the 20 latest at most. |

A run counts as queued also while it waits for an approval or for others of its group. Of each
repository the last 100 runs are looked at.

### What a login needs

**GitLab:** `read_api`; for all of a server's runners it must be an administrator's (with `admin_mode` too, where the
server uses Admin Mode). **A token that may not read runners gets an empty list and no error**: the flyout
then says "none visible". If glab's own login may, pick it under **Login**.

What runs on a runner is known for the server's jobs to administrators (the first 100), to everyone else
for the ten busiest of the projects counted.

**GitHub:** a classic token `repo`, and `admin:org` for an organization's runners. A fine-grained one
"Actions: read" for the runs, "Administration: read" for a repository's runners and "Self-hosted runners:
read" for an organization's. Only an administrator may see runners. "None visible" says that some of
them the login may not see; "none" that there are none. What runs on a runner is known for the
ten latest runs of the repositories counted.

## A settings file

Only for what the options don't have: other servers of glab's or gh's, a list of projects, another way to
run glab or gh. `config.json` in `%APPDATA%\trayward-ci\` (on Linux `~/.config/trayward-ci/`), or next to the program;
start the program again after a change. What it says is where the options start from: what you pick in
Trayward wins.

```json
{
  "glab": ["wsl.exe", "-e", "glab"],
  "gh": ["wsl.exe", "-e", "gh"],
  "servers": [
    { "forge": "gitlab", "host": "gitlab.example.com", "pipelines": ["group/web", "group/app"] },
    { "forge": "github", "host": "github.com", "pipelines": ["owner/app"] }
  ]
}
```

| Setting   | Default        | What it is                                                                               |
| --------- | -------------- | ---------------------------------------------------------------------------------------- |
| `every`   | `60`           | Seconds between two updates, at least `30`.                                              |
| `glab`    | glab from PATH | Another way to run glab with its own login, as a list. Trayward's tokens never go to it. |
| `gh`      | gh from PATH   | The same for gh.                                                                         |
| `find`    | `true`         | `false`: only the servers listed here.                                                   |
| `servers` | none           | Up to five servers, a file for each (Trayward reads at most five files in total).        |

Each server:

| Setting     | Default                   | What it is                                                                                                                                                        |
| ----------- | ------------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `forge`     | required                  | `gitlab` or `github`.                                                                                                                                             |
| `host`      | required                  | The server's name, like `gitlab.example.com` or `github.com`.                                                                                                     |
| `label`     | GitLab · the host, GitHub | Its heading in the flyout.                                                                                                                                        |
| `auth`      | what there is             | `trayward`, or `glab` or `gh`. Without it Trayward's token when there is one, else the tool's login.                                                              |
| `runners`   | `auto`                    | `auto`, `all`, `mine` or `none`, as the option. For GitHub `auto` or `none`.                                                                                      |
| `pipelines` | `auto`                    | `auto`, `all`, `member` or `none`, as the option, or a list of projects. For GitHub the workflow runs: `auto`, `mine`, `none` or a list of up to 20 repositories. |

## Keeping it running

Not needed on Windows when Trayward starts it.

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

Only one copy runs at a time. A second one says so and ends: with exit code 3, or 0 with `--once`, as
there's nothing left to do then.

## When something fails

The last rows stay, with when they were right and the reason in red above them.

**Rate limits:** when the server wants fewer requests (HTTP 429), it waits as long as the server says, at
least one interval, and twice as long each time (up to 15 minutes of its own accord). The flyout counts
down to the next try. The wait holds after a restart and with `--once` too. An update of a GitLab server
takes two requests and one more for every further hundred projects, and one for the running jobs if you
aren't an administrator.

GitHub gives you 5,000 requests an hour, for all your programs together. An update asks for the list of
your repositories, once for each one's runs and once for each running run's jobs while a runner works. What
didn't change since the last time isn't counted by GitHub, so most of them cost nothing; those without
runners are asked for them every 15 minutes only. When less than a tenth of the hour's requests is left, it
waits for the next hour and says so, so your other programs can go on. With `--once` nothing is remembered:
every request counts.

## Updating it

When Trayward starts it, Trayward also updates it: after its own update, it downloads the add-on of its new version.
Running it yourself: stop the program, replace it with the new release's and start it again. It doesn't look for updates itself;
Trayward does (Settings → About), and the two are released together.

## Removing it

Stop the program, then delete it, its settings and the files `trayward-ci-….json`, `trayward-ci.lock`,
`gitlab-….options` and `github-….options` in
Trayward's extensions folder (Settings → **Custom extensions** → **Open**).

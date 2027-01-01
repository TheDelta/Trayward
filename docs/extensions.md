# Your own extensions

Programs of your own can show what they do in Trayward: a backup's progress, when a job runs next,
whether a build passed. Each writes a JSON file; Trayward reads it and shows its rows in the widget's
tooltip and in the flyout (on Linux, in the tray's menu and tooltip).

Trayward only **reads** these files (and keeps your picks for the options they offer beside them). Nothing in them is run, opened, clicked or sent anywhere: a file
can't start a program, open a link, show a notification or reach your network. It can only say
which rows are shown, within the limits below. Your program runs on its own (from Task Scheduler,
as a service, by hand); Trayward never starts it. The one exception is Trayward's own add-on, below.

One such program comes with each release of Trayward: [trayward-ci](../addons/trayward-ci/README.md) shows your
CI runners and pipelines on GitLab and GitHub. On Windows Trayward can start that one, and only the signed file of
its own release ([CI runners and pipelines](settings.md#ci-runners-and-pipelines)).

## Switching it on

1. Settings → **Extensions** → **Your custom extensions**. This adds the **Custom extensions** page.
2. Your program writes its file into `%LOCALAPPDATA%\Trayward\extensions\` (**Open** on that page
   shows the folder); on Linux into `~/.local/share/trayward/extensions/` (**Open** on the same page there).
3. The file appears on that page with its label, id and description, switched off. Switch it on:
   its rows show in the tooltip and the flyout.

A new file stays off until you switch it on, so nothing shows that you haven't looked at. A file
Trayward can't read is listed with the reason in red.

To try it without a program of your own: `npm run extension-example` (in a clone of this repository)
writes a made-up extension and keeps it up to date every 2 seconds; `-- --remove` removes it again.

## The format (version 1)

One file per extension, UTF-8, with the extension `.json`:

```json
{
  "version": 1,
  "id": "nas-backup",
  "label": "Backup",
  "description": "Nightly backup of the NAS",
  "tooltip": [
    { "label": "Backup", "type": "progress", "value": 42 },
    { "label": "Next run", "type": "time", "value": "2026-11-18T23:00:00+01:00" }
  ],
  "flyout": [
    { "label": "Photos", "type": "progress", "value": 412, "max": 640, "text": "412 of 640 GB" },
    { "label": "Documents", "type": "text", "value": "Done", "state": "ok" },
    { "label": "Videos", "type": "text", "value": "Share offline", "state": "bad" },
    { "label": "Started", "type": "time", "value": "2026-11-18T13:12:00+01:00" }
  ],
  "stale_after": 600
}
```

| Field         | Required | What it is                                                                                                                                             |
| ------------- | -------- | ------------------------------------------------------------------------------------------------------------------------------------------------------ |
| `version`     | yes      | `1`. A file of another version is listed as unreadable.                                                                                                |
| `id`          | yes      | 1 to 40 lower-case letters, digits or hyphens. Your switch is kept under it, so keep it the same. Two files with one id: the first one (by name) wins. |
| `label`       | yes      | The extension's name: its card in the settings, its heading in the tooltip and the flyout. Up to 40 characters.                                        |
| `description` | no       | What it is, on its card in the settings. Up to 100 characters.                                                                                         |
| `tooltip`     | no       | Rows for the widget's tooltip, at most 8.                                                                                                              |
| `flyout`      | no       | Rows for the flyout, under the extension's label, at most 20.                                                                                          |
| `icon`        | no       | `gitlab` or `github`: that logo before the label in the flyout on Windows. Only these two, never a picture of your own.                                |
| `position`    | no       | `after-changes`: in the flyout right after your merge and pull requests. Without it, after the mailbox.                                                |
| `options`     | no       | What the user can pick for it in Trayward's settings, at most 6 (see [Options](#options)).                                                             |
| `stale_after` | no       | Seconds. When the file hasn't changed for longer, it's shown as out of date (see below).                                                               |

### Rows

Each row has a `label` (up to 40 characters), a `type`, mostly a `value`, and optionally a `state`.

| `type`     | `value`                                                                              | Shown                                                                                                                                            |
| ---------- | ------------------------------------------------------------------------------------ | ------------------------------------------------------------------------------------------------------------------------------------------------ |
| `progress` | A number, out of `max` (default 100)                                                 | A bar, and the percentage beside it, or `text` instead when given ("412 of 640 GB"). Below 0 or above `max` stays in the bar.                    |
| `time`     | A time with its time zone: `2026-11-18T23:00:00+01:00` or `…Z`                       | How long until it (`in 2h 05m`) or since it (`5m ago`). Trayward counts it every second: no need to write the file for that.                     |
| `elapsed`  | A time as above                                                                      | How long it's been going on, counted while it shows: `13s`, `4m 05s`, `1h 02m` (on Linux in minutes, but for a row's details).                   |
| `text`     | Text, up to 100 characters                                                           | As written.                                                                                                                                      |
| `status`   | A word or two: `active`, `offline`                                                   | A dot and the word in the state's colour, then in grey `detail` (text: "2 jobs") and the time since `since` (a time as above: "3d"), when given. |
| `counts`   | A list of 1 to 4 numbers, each `{ "label": "pending", "value": 3, "state": "warn" }` | The numbers side by side, each in its own colour (on Windows with a dot): "3 pending", "5 running". A 0 is grey, whatever its state.             |
| `group`    | Text (optional)                                                                      | The label as a small heading for the rows after it, `value` beside it ("4 active").                                                              |

`state` colours the value (and the bar, or the dot): `ok` green, `warn` yellow, `bad` red, `busy` blue
(under way), `off` grey (paused, switched off). Without it, the value has the usual colour and the bar
the accent colour.

In Trayward's flyout on Windows a click on the label collapses the extension to one line. When the first
row of `flyout` is of the type `counts`, its numbers stay on that line, so put the ones that sum it up
first; otherwise it says how many rows are `bad` or `warn`.

A row of the flyout can have `details`: up to 16 more rows, of the same types, that show in a tooltip
while the row is pointed at (in the flyout on Windows and GNOME). Write them with the rest: nothing is
asked for at that moment. While the file is [out of date](#out-of-date) they don't show. Details have no details of their own.

```json
{
  "label": "build-1",
  "type": "status",
  "value": "active",
  "state": "busy",
  "details": [
    { "label": "unit-tests", "type": "group", "value": "group/web" },
    { "label": "Queued", "type": "text", "value": "13:02, for 1m 12s" },
    { "label": "Running for", "type": "elapsed", "value": "2026-12-20T12:03:12Z" }
  ]
}
```

A row of a type this Trayward doesn't know is left out, and a `state`, `icon` or `position` it doesn't
know counts as none, so a file written for a newer version still shows what it can. Other fields are
ignored (a `link` is never opened).

A CI server, for example, with its runners and pipelines:

```json
{
  "version": 1,
  "id": "gitlab",
  "label": "GitLab · gitlab.example.com",
  "icon": "gitlab",
  "position": "after-changes",
  "flyout": [
    {
      "label": "Pipelines",
      "type": "counts",
      "value": [
        { "label": "pending", "value": 3, "state": "warn" },
        { "label": "running", "value": 5, "state": "busy" }
      ]
    },
    { "label": "Runners", "type": "group", "value": "1 active · 1 idle" },
    {
      "label": "build-1",
      "type": "status",
      "value": "active",
      "detail": "2 jobs",
      "state": "busy"
    },
    { "label": "build-2", "type": "status", "value": "idle", "state": "ok" },
    {
      "label": "old-runner",
      "type": "status",
      "value": "offline",
      "since": "2026-12-20T08:00:00Z",
      "state": "bad"
    }
  ],
  "stale_after": 180
}
```

### Options

A program can offer options: Trayward shows them in its settings, and keeps what the user picks in a file
the program reads. That way it needs no settings file of its own to be edited by hand.

```json
"options": [
  {
    "id": "runners",
    "label": "Runners",
    "description": "Whose runners are listed",
    "type": "choice",
    "choices": [
      { "value": "all", "label": "All of the server's" },
      { "value": "mine", "label": "Only yours" }
    ],
    "default": "mine"
  },
  { "id": "quiet", "label": "Failures only", "type": "switch", "default": false }
]
```

| Field         | Required       | What it is                                                                                           |
| ------------- | -------------- | ---------------------------------------------------------------------------------------------------- |
| `id`          | yes            | Its name in the picks' file: 1 to 40 lower-case letters, digits or hyphens, each one only once.      |
| `label`       | yes            | Its name in the settings, up to 40 characters.                                                       |
| `description` | no             | What it does, up to 100 characters.                                                                  |
| `type`        | yes            | `switch` or `choice`. An option of a type this Trayward doesn't know is left out.                    |
| `choices`     | for a `choice` | 2 to 8, each a `value` (as an `id`) and a `label` (up to 40 characters; without it the value shows). |
| `default`     | yes            | What holds until the user picks: `true` or `false`, or one of the values.                            |

The extension's card then has **Options** (on Linux its row unfolds). Trayward writes the picks beside the
extension's file, as `<id>.options`, whole and at once:

```json
{ "version": 1, "id": "ci", "on": true, "options": { "runners": "all", "quiet": false } }
```

- `on` says whether the user switched the extension on. While it's `false`, its rows show nowhere, so the
  program can save itself the work.
- It holds one of the values the file offers, never anything else. A value that's no longer offered is as if
  never picked: the default takes its place in the file.
- Trayward doesn't tell the program: read the file at each update. Without one (Trayward isn't running yet, or
  is older than this), go by your defaults.
- Never offer passwords or tokens as options: the file is plain text.

### Older versions

Trayward 0.4.0 and older read version 1 too, but don't know everything above. They leave out `status`,
`counts`, `elapsed` and `group` rows and ignore `icon`, `position`, `details` and `options`. They don't show a file at all that has more
than 8 rows in `flyout`, or `busy` or `off` on a `progress`, `time` or `text` row.

Text is shown as written but for control characters and invisible direction marks, which are taken
out; longer text is cut with "…".

### Out of date

With `stale_after`, a file that hasn't changed for longer is shown as out of date: in the tooltip,
its heading with a yellow note instead of its rows ("Not updated for 15m"); in the flyout, that note beside the
label and the rows greyed out. That way a program that stopped doesn't leave old values looking
current. Write the file again even when nothing changed if you want it to count as up to date.

### Limits

- At most 5 files are read (by name); the settings say when there are more.
- A file over 64 KB isn't read.
- 8 rows for the tooltip, 20 for the flyout; texts as above. A file with more rows in one of them isn't
  shown: the settings say what's wrong with it.

## Writing the file

Write the whole file to a temporary name first, then rename it over the old one. Trayward reads the
folder when a file in it changes; renaming makes the new file appear at once and whole. (A file
caught half-written is listed as not valid JSON until the next change.) Trayward reads only files
that changed, so writing often costs it nearly nothing; it also looks at the folder once a minute.

PowerShell, run from Task Scheduler for example:

```powershell
$dir = Join-Path $env:LOCALAPPDATA "Trayward\extensions"
New-Item -ItemType Directory -Force $dir | Out-Null

$done = 42  # what your job knows
$file = @{
    version     = 1
    id          = "nas-backup"
    label       = "Backup"
    description = "Nightly backup of the NAS"
    tooltip     = @(
        @{ label = "Backup"; type = "progress"; value = $done }
        @{ label = "Next run"; type = "time"; value = (Get-Date).Date.AddDays(1).AddHours(2).ToString("o") }
    )
    stale_after = 600
}
$temp = Join-Path $dir "nas-backup.json.tmp"
$file | ConvertTo-Json -Depth 5 | Set-Content -Encoding utf8 $temp
Move-Item -Force $temp (Join-Path $dir "nas-backup.json")
```

`ToString("o")` gives the time with its time zone, as the format wants it. Windows PowerShell 5's
`-Encoding utf8` starts the file with a byte order mark; Trayward reads that too.

## Removing an extension

Delete its file, and `<id>.options` if it had options. Its switch is kept in case it comes back under the same id.

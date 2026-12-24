// Builds and runs Trayward on this PC, saying each step as it goes.
//   node scripts/run.mjs start   stop the running Trayward, build the release, start it
//   node scripts/run.mjs demo    close the running demo, build and start it (made-up data, next to
//                                the real one)
//   node scripts/run.mjs stop    stop the running Trayward (not the demo)
//   node scripts/run.mjs build   build the release
// start and demo pass Trayward's own flags on: npm run demo -- --welcome opens the Welcome page.
// Stopping is the same as Exit in its menu: its hidden control window is asked to close, and it
// saves its state. (taskkill without /F doesn't reach that window: it would wait for nothing.)
// In WSL it does the same with Windows' own tools: cargo and the exe run on Windows, through
// Windows PowerShell. Elsewhere it says that this is the Windows app, and
// how to build the Linux one.
import { spawn, spawnSync } from "node:child_process";
import { existsSync, readdirSync, readFileSync } from "node:fs";
import { join, relative, resolve } from "node:path";
import { styleText } from "node:util";
import { root } from "./tools.mjs";

/** In WSL: Linux, with Windows' programs reachable under /mnt. */
const wsl =
  process.platform === "linux" &&
  (Boolean(process.env.WSL_DISTRO_NAME) ||
    /microsoft/i.test(readFileSync("/proc/version", "utf8")));

/** Windows' System32 folder: from Windows itself, or in WSL where its drive is mounted. */
function findSystem32() {
  if (process.platform === "win32") {
    return join(process.env.SystemRoot ?? String.raw`C:\Windows`, "System32");
  }
  if (!wsl) {
    return null;
  }
  // Usually /mnt/c/Windows/System32; Windows may be on another drive.
  const drives = existsSync("/mnt") ? readdirSync("/mnt").filter((d) => /^[a-z]$/.test(d)) : [];
  return (
    ["c", ...drives]
      .map((d) => `/mnt/${d}/Windows/System32`)
      .find((dir) => existsSync(join(dir, "WindowsPowerShell", "v1.0", "powershell.exe"))) ?? null
  );
}

const release = join(root, "target", "release", "trayward.exe");
// Windows' own programs by their full path, not whatever of that name PATH finds first
const system32 = findSystem32();
const powershell = system32 && join(system32, "WindowsPowerShell", "v1.0", "powershell.exe");
const taskkill = system32 && join(system32, "taskkill.exe");
const debug = join(root, "target", "debug", "trayward.exe");

/** A WSL path as Windows sees it (`/mnt/c/work` → `C:\work`), or back; elsewhere as it is. */
function wslPath(path, toWindows) {
  if (!wsl) {
    return path;
  }
  const r = spawnSync("wslpath", [toWindows ? "-w" : "-u", path], { encoding: "utf8" });
  return r.status === 0 ? r.stdout.trim() : path;
}
/** A text as a single-quoted PowerShell string. */
const quoted = (text) => `'${text.replaceAll("'", "''")}'`;

/** Runs a PowerShell command and returns its output; ends the script when PowerShell can't start. */
function powershellOut(command) {
  const r = spawnSync(powershell, ["-NoProfile", "-NonInteractive", "-Command", command], {
    encoding: "utf8",
  });
  if (r.error || typeof r.stdout !== "string") {
    problem(`Couldn't run Windows PowerShell (${powershell}): ${r.error?.message ?? "no output"}.`);
    process.exit(1);
  }
  return r.stdout;
}

const started = Date.now();
const seconds = (ms) => `${(ms / 1000).toFixed(1)} s`;
/** A step, numbered: "[1/3] Building the release". */
let step = 0;
let steps = 0;
// Without a terminal or with NO_COLOR, styleText leaves the text plain.
const say = (text) => {
  step += 1;
  const at = styleText("cyan", `[${step}/${steps}]`);
  console.log(`\n${at} ${styleText("bold", text)}`);
};
const info = (text) => console.log(styleText("dim", `      ${text}`));
/** What went wrong, and what to do. */
const problem = (text) => {
  const shown = styleText(["bold", "red"], `✗ ${text}`, { stream: process.stderr });
  console.error(`\n${shown}`);
};
const shown = (path) => relative(process.cwd(), path) || path;

/**
 * Runs a command in the repository, showing it and its output; ends the script if it fails.
 * In WSL it runs on Windows (Windows' cargo builds the exe), through PowerShell.
 */
function run(cmd, args) {
  info(`> ${cmd} ${args.join(" ")}${wsl ? "   (on Windows)" : ""}`);
  const begin = Date.now();
  const onWindows = `Set-Location -LiteralPath ${quoted(wslPath(root, true))}; & ${cmd} ${args.join(" ")}; exit $LASTEXITCODE`;
  const r = wsl
    ? spawnSync(powershell, ["-NoProfile", "-NonInteractive", "-Command", onWindows], {
        stdio: "inherit",
      })
    : spawnSync(cmd, args, { cwd: root, stdio: "inherit" });
  if (r.status !== 0) {
    problem(
      `${cmd} ${args.join(" ")} failed (exit code ${r.status ?? "none"}): fix what it says above.`,
    );
    process.exit(r.status ?? 1);
  }
  info(`done in ${seconds(Date.now() - begin)}`);
}

/**
 * The running Trayward processes, the real one's or the demo's (`demo`): id and exe. Not the
 * moments it starts itself for (a hook, looking at a terminal).
 */
function running(demo = false) {
  return powershellOut(
    "Get-CimInstance Win32_Process -Filter \"Name='trayward.exe'\" | " +
      "Where-Object { $_.CommandLine -notmatch 'trayward-hook|trayward-terminal' } | " +
      `Where-Object { ($_.CommandLine -match '--demo') -eq $${demo} } | ` +
      'ForEach-Object { "$($_.ProcessId)`t$($_.ExecutablePath)" }',
  )
    .split(/\r?\n/)
    .map((line) => line.trim())
    .filter(Boolean)
    .map((line) => {
      const [id, exe] = line.split("\t");
      return { id, exe: exe && wslPath(exe, false) };
    });
}

/** Whether two paths are the same file (Windows: whatever the case). */
const samePath = (a, b) => Boolean(a && b) && resolve(a).toLowerCase() === resolve(b).toLowerCase();

/**
 * Posts WM_CLOSE to Trayward's control window, or the demo's (`demo`: it has a class of its
 * own). Returns whether the window was there.
 */
function askToClose(demo = false) {
  const windowClass = demo ? "Trayward.Control.Demo" : "Trayward.Control";
  const out = powershellOut(
    "Add-Type -Namespace Trayward -Name Win -MemberDefinition '" +
      '[DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern IntPtr FindWindowW(string c, string t);' +
      '[DllImport("user32.dll")] public static extern bool PostMessageW(IntPtr h, uint m, IntPtr w, IntPtr l);' +
      `'; $h = [Trayward.Win]::FindWindowW('${windowClass}', [NullString]::Value); ` +
      "if ($h -eq [IntPtr]::Zero) { 'none' } else { [void][Trayward.Win]::PostMessageW($h, 0x10, [IntPtr]::Zero, [IntPtr]::Zero); 'sent' }",
  );
  return out.trim() === "sent";
}

const sleep = (ms) => new Promise((done) => setTimeout(done, ms));
/** Waits until `done()` says so or `ms` have passed, looking 5 times a second; `tick(waited)` in between. */
function waitFor(done, ms, tick) {
  const begin = Date.now();
  return new Promise((resolve) => {
    const timer = setInterval(() => {
      const waited = Date.now() - begin;
      if (done() || waited >= ms) {
        clearInterval(timer);
        resolve();
      } else {
        tick(waited);
      }
    }, 200);
  });
}
/** How long Trayward gets to close by itself. */
const CLOSE_WAIT_MS = 10_000;

/** Asks the running Trayward to close (it saves its state), and waits for it. */
async function stop() {
  say("Closing the running Trayward");
  await close(false);
  // A demo started from the release build holds that exe too: the build couldn't replace it.
  if (running(true).some((p) => samePath(p.exe, release))) {
    info(`the demo runs from ${shown(release)} too, which the build replaces:`);
    await close(true);
  }
}

/**
 * Closes the running Trayward, or the running demo (`demo`; only one demo runs at a time), as
 * Exit in its menu would, and waits for it; ends it if it doesn't close in time.
 */
async function close(demo) {
  const what = demo ? "demo" : "Trayward";
  const found = running(demo);
  if (found.length === 0) {
    info(`no ${what} is running`);
    return;
  }
  for (const p of found) {
    info(`process ${p.id}: ${p.exe ? shown(p.exe) : "trayward.exe"}`);
  }
  info("asking it to close (as Exit in its menu)…");
  if (!askToClose(demo)) {
    info("its window wasn't found (still starting?)");
  }
  const begin = Date.now();
  let lastNote = 0;
  await waitFor(
    () => running(demo).length === 0,
    CLOSE_WAIT_MS,
    (waited) => {
      if (waited - lastNote >= 2000) {
        lastNote = waited;
        info(`still closing, waited ${seconds(waited)} of ${seconds(CLOSE_WAIT_MS)}…`);
      }
    },
  );
  const left = running(demo);
  if (left.length > 0) {
    info(`it didn't close within ${seconds(CLOSE_WAIT_MS)}: ending it (taskkill /F)`);
    spawnSync(taskkill, ["/F", ...left.flatMap((p) => ["/PID", p.id])], { stdio: "ignore" });
    await sleep(500);
  }
  if (running(demo).length > 0) {
    problem(`The ${what} is still running; close it from its menu (right-click → Exit).`);
    process.exit(1);
  }
  info(`closed in ${seconds(Date.now() - begin)}`);
}

/** Starts `exe` on its own: it keeps running after this script ends. */
function launch(exe, args = []) {
  say(`Starting ${shown(exe)}${args.length ? " " + args.join(" ") : ""}`);
  if (!existsSync(exe)) {
    problem(`${shown(exe)} doesn't exist: build it first (npm run build).`);
    process.exit(1);
  }
  if (wsl) {
    // A Windows process of its own, not one tied to this WSL shell.
    const argList = args.length ? ` -ArgumentList ${args.map(quoted).join(",")}` : "";
    const pid = powershellOut(
      `(Start-Process -PassThru -FilePath ${quoted(wslPath(exe, true))}` +
        ` -WorkingDirectory ${quoted(wslPath(root, true))}${argList}).Id`,
    ).trim();
    info(`running on Windows as process ${pid}; it stays when this window closes`);
    return;
  }
  const child = spawn(exe, args, { cwd: root, detached: true, stdio: "ignore" });
  child.unref();
  info(`running as process ${child.pid}; it stays when this window closes`);
}

const command = process.argv[2] ?? "start";
// Trayward's own flags after the command (npm run demo -- --welcome), passed on as they are.
const flags = process.argv.slice(3);
console.log(`Trayward: ${command}${wsl ? " (from WSL, on Windows)" : ""}`);
if (!powershell) {
  problem(
    `This starts the Windows app, which runs on Windows only (not on ${process.platform}).` +
      "\n  On Linux, build the Linux app: cargo build --release -p trayward-linux (docs/linux.md)" +
      "\n  In WSL, npm start builds and starts it on Windows, with Windows' cargo.",
  );
  process.exit(1);
}
switch (command) {
  case "start":
    steps = 3;
    await stop();
    say("Building the release");
    run("cargo", ["build", "--release", "--locked"]);
    launch(release, flags);
    break;
  case "demo":
    steps = 3;
    // Only one demo runs at a time: a second one would end at once, and the running one
    // holds the exe the build replaces.
    say("Closing the running demo");
    await close(true);
    say("Building the debug build");
    run("cargo", ["build", "--locked"]);
    launch(debug, ["--demo", ...flags]);
    info("the demo runs next to the real one; it reads nothing of yours");
    break;
  case "stop":
    steps = 1;
    await stop();
    break;
  case "build":
    steps = 1;
    say("Building the release");
    run("cargo", ["build", "--release", "--locked"]);
    info(`→ ${shown(release)}`);
    break;
  default:
    problem(`Unknown command: ${command} (start, demo, stop, build)`);
    process.exit(2);
}
const done = `✓ Done in ${seconds(Date.now() - started)}.`;
console.log(`\n${styleText(["bold", "green"], done)}`);

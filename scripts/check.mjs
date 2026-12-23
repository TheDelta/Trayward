// Every check CI runs; says at the end what failed and what to do.
//   node scripts/check.mjs [--fix] [--no-tests] [--no-rust]
// --fix (npm run format): run only what fixes files (formatting, simple lint), no other check.
// --no-rust: leave out rustfmt, Clippy, the Rust docs, cargo-deny, the crates' licenses and the Rust
// tests (CI runs them
// in their own jobs).
import { spawnSync } from "node:child_process";
import { styleText } from "node:util";
import { nodeTool, pyTool, root } from "./tools.mjs";

const fix = process.argv.includes("--fix");
const tests = !process.argv.includes("--no-tests");
const rust = !process.argv.includes("--no-rust");
const ci = Boolean(process.env.GITHUB_ACTIONS);
// For zizmor's online audits
const token = process.env.GH_TOKEN || process.env.GITHUB_TOKEN;

const node = (pkg, ...args) => [...nodeTool(pkg), ...args];
const py = (tool, ...args) => [pyTool(tool), ...args];
const python = process.platform === "win32" ? "python" : "python3";
// The add-on's crate is a workspace of its own: cargo at the top doesn't reach it
const addon = ["--manifest-path", "addons/trayward-ci/Cargo.toml"];

// [name, check command, fix command (optional)]
const all = [
  ...(rust
    ? [
        ["rustfmt (format)", ["cargo", "fmt", "--check"], ["cargo", "fmt"]],
        // The fuzzer's crate is a workspace of its own (fuzz/): the one above doesn't reach it
        [
          "rustfmt (fuzz targets)",
          ["cargo", "fmt", "--manifest-path", "fuzz/Cargo.toml", "--check"],
          ["cargo", "fmt", "--manifest-path", "fuzz/Cargo.toml"],
        ],
        [
          "rustfmt (trayward-ci)",
          ["cargo", "fmt", ...addon, "--check"],
          ["cargo", "fmt", ...addon],
        ],
        ["Clippy (lint)", ["cargo", "clippy", "--all-targets", "--locked", "--", "-D", "warnings"]],
        [
          "Clippy (trayward-ci)",
          ["cargo", "clippy", ...addon, "--all-targets", "--locked", "--", "-D", "warnings"],
        ],
        // Broken links and HTML in doc comments (the rustdoc lints in Cargo.toml deny them)
        [
          "Rust docs",
          ["cargo", "doc", "--no-deps", "--document-private-items", "--workspace", "--locked"],
        ],
        [
          "Rust docs (trayward-ci)",
          ["cargo", "doc", ...addon, "--no-deps", "--document-private-items", "--locked"],
        ],
        // Known vulnerabilities, licenses, sources of the crates (deny.toml)
        ["cargo-deny (dependencies)", ["cargo-deny", "--locked", "--workspace", "check"]],
        [
          "cargo-deny (trayward-ci)",
          ["cargo-deny", "--config", "deny.toml", ...addon, "--locked", "check"],
        ],
        // Every crate in the exe ships its license text (the release's THIRD-PARTY-LICENSES.txt)
        ["Third-party licenses", [python, "scripts/licenses.py"]],
        ["Third-party licenses (trayward-ci)", [python, "scripts/licenses.py", "--addon"]],
      ]
    : []),
  ["Prettier (format)", node("prettier", "--check", "."), node("prettier", "--write", ".")],
  ["markdownlint", node("markdownlint-cli2"), node("markdownlint-cli2", "--fix")],
  // --dot: .github and .vscode too, as the hook sees them
  ["CSpell (spelling)", node("cspell", "--no-progress", "--gitignore", "--dot", ".")],
  ["Ruff (lint)", py("ruff", "check", "."), py("ruff", "check", "--fix", ".")],
  ["Ruff (format)", py("ruff", "format", "--check", "."), py("ruff", "format", ".")],
  [
    "actionlint (workflows)",
    py("actionlint", "-shellcheck", pyTool("shellcheck"), "-pyflakes", ""),
  ],
  ["zizmor (workflow security)", py("zizmor", ...(token ? [] : ["--offline"]), ".github")],
  ["Line endings (LF)", null],
  ...(tests
    ? [
        ...(rust
          ? [
              ["Rust tests", ["cargo", "test", "--locked"]],
              ["Rust tests (trayward-ci)", ["cargo", "test", ...addon, "--locked"]],
            ]
          : []),
        ["Release script tests", [python, "-m", "unittest", "discover", "-s", "scripts/tests"]],
        // The web companion's page (assets/web), with Node's own test runner and coverage
        [
          "Page tests (JavaScript)",
          [
            process.execPath,
            "--test",
            "--experimental-test-coverage",
            "--test-coverage-include=assets/web/*.js",
            "--test-coverage-lines=90",
            "--test-coverage-branches=90",
            "--test-coverage-functions=90",
            "scripts/tests/web/*.test.mjs",
          ],
        ],
        // The GNOME Shell extension's logic (gnome-shell/…/status.js); its GNOME part can't run here
        [
          "Extension tests (JavaScript)",
          [
            process.execPath,
            "--test",
            "--experimental-test-coverage",
            "--test-coverage-include=gnome-shell/**/status.js",
            "--test-coverage-lines=90",
            "--test-coverage-branches=90",
            "--test-coverage-functions=90",
            "scripts/tests/gnome-shell/*.test.mjs",
          ],
        ],
      ]
    : []),
];

// How to get a missing program (see CONTRIBUTING.md)
function install(cmd) {
  const name = cmd
    .split(/[\\/]/)
    .pop()
    .replace(/\.exe$/i, "");
  if (["cargo", "rustc"].includes(name)) return "install Rust with rustup (https://rustup.rs)";
  if (name === "cargo-deny") return "install it with `cargo install --locked cargo-deny@0.21.0`";
  if (["python", "python3"].includes(name)) return "install Python 3.11 or newer";
  if (["ruff", "actionlint", "zizmor", "shellcheck"].includes(name))
    return "install the Python tools with `pip install --require-hashes --only-binary :all: --no-binary actionlint-py -r requirements-dev.txt`";
  return "install the Node tools with `npm ci`";
}

// Files committed with CRLF (or mixed) line endings; .gitattributes wants LF, but for the files
// it marks binary (`attr/-text`), which keep their bytes as sent: the fuzzer's HTTP seeds
function lineEndings() {
  // NOSONAR: git from PATH, on the developer's own machine
  const out = spawnSync("git", ["ls-files", "--eol"], {
    cwd: root,
    encoding: "utf8",
  });
  if (out.status !== 0) return out.stderr || "git ls-files failed";
  const bad = out.stdout
    .split("\n")
    .filter((l) => /^i\/(crlf|mixed)/.test(l) && !/\battr\/-text\b/.test(l));
  return bad.length ? `CRLF line endings in the index:\n${bad.join("\n")}` : "";
}

/** What to do about a failed check, where its fix (`npm run format`) isn't all of it. */
const hints = {
  "Clippy (lint)": "fix the warnings above",
  "Clippy (trayward-ci)": "fix the warnings above",
  "Rust docs": "fix the links and HTML in the doc comments above",
  "Rust docs (trayward-ci)": "fix the links and HTML in the doc comments above",
  "cargo-deny (dependencies)":
    "update the crate named above, or allow it in deny.toml with a reason",
  "cargo-deny (trayward-ci)":
    "update the crate named above, or allow it in deny.toml with a reason",
  "Third-party licenses": "add the license text of the crate named above (scripts/licenses.py)",
  "Third-party licenses (trayward-ci)":
    "add the license text of the crate named above (scripts/licenses.py)",
  "CSpell (spelling)": "fix the word, or add it to cspell.config.yaml",
  "actionlint (workflows)": "fix the workflow named above",
  "zizmor (workflow security)": "fix the workflow named above",
  "Line endings (LF)": "run `git add --renormalize .`",
};

// Without a terminal (CI's logs, a pipe) or with NO_COLOR, styleText leaves the text plain
const seconds = (since) => styleText("dim", `${((Date.now() - since) / 1000).toFixed(1)} s`);
const steps = fix ? all.filter(([, , fixCmd]) => fixCmd) : all;
const failed = [];
const begin = Date.now();
for (const [n, [name, check, fixCmd]] of steps.entries()) {
  const started = Date.now();
  const count = styleText("dim", `[${n + 1}/${steps.length}]`);
  console.log(ci ? `::group::${name}` : `\n${count} ${styleText("bold", name)}`);
  let ok;
  if (check === null) {
    const problem = lineEndings();
    if (problem) console.log(problem);
    ok = !problem;
  } else {
    const [cmd, ...args] = fix && fixCmd ? fixCmd : check;
    const run = spawnSync(cmd, args, { cwd: root, stdio: "inherit" });
    if (run.error?.code === "ENOENT") console.log(`${cmd} not found: ${install(cmd)}`);
    ok = run.status === 0;
  }
  if (ci) console.log("::endgroup::");
  if (!ok) {
    const left = fixCmd ? "run `npm run format`, then fix what it leaves" : "fix the test above";
    failed.push([name, fix ? "fix what it says above by hand" : (hints[name] ?? left)]);
    if (ci) console.log(`::error::${name} failed`);
  }
  const mark = ok ? styleText("green", "✓") : styleText("red", "✗ failed");
  console.log([mark, ...(ci ? [name] : []), seconds(started)].join(" "));
}

const what = fix ? "fixers" : "checks";
if (failed.length) {
  const title = `✗ ${failed.length} of ${steps.length} ${what} failed`;
  console.log(`\n${styleText(["bold", "red"], title)} ${seconds(begin)}`);
  for (const [name, todo] of failed) console.log(`  ${styleText("bold", name)}: ${todo}`);
} else {
  const title = fix ? `✓ Ran all ${steps.length} fixers` : `✓ All ${steps.length} checks passed`;
  console.log(`\n${styleText(["bold", "green"], title)} ${seconds(begin)}`);
}
process.exitCode = failed.length ? 1 : 0;

// Commit messages and pull request titles (the squash commit on main).
// The scopes are the parts of the app, the platforms' own apps (linux, windows), plus the ones
// the changelog sorts by.
export const SCOPES = [
  "ci",
  "demo",
  "deps-dev",
  "deps",
  "flyout",
  "hooks",
  "i18n",
  "linux",
  "notifications",
  "release",
  "security",
  "sessions",
  "settings",
  "stats",
  "usage",
  "web",
  "widget",
  "windows",
];

export default {
  extends: ["@commitlint/config-conventional"],
  rules: {
    "header-max-length": [2, "always", 120], // Dependabot's titles are long ("… group across 1 directory")
    "scope-enum": [2, "always", SCOPES],
  },
  // Dependabot's own titles: it writes "Bump" or "bump" as it reads the history,
  // and its pull requests can't be renamed before the required check runs
  ignores: [(message) => /^(chore|fix|ci)\(deps(-dev)?\): Bump /.test(message)],
};

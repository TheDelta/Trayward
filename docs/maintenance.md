# Maintenance: versions, releases, CI and tooling

The decisions behind the release flow, the workflows, the dependencies and the tool
settings. How to use them: [CONTRIBUTING.md](../CONTRIBUTING.md) and
[.github/workflows/README.md](../.github/workflows/README.md).

## Versions and releases

- **SemVer** (settings, the command-line flags `--demo`, `--welcome` and `trayward-hook`, the hook
  entries in Claude Code's settings, where Trayward keeps its data and the names of its tokens in
  the credential store, `trayward:gitlab:<host>` and
  `trayward:github:<host>`, which the add-on `trayward-ci` reads, are contracts, and so
  are that add-on's own options and its `config.json`, as it has the app's version;
  a major version means one of them breaks). `trayward-terminal`, which Trayward starts itself
  with to look at a terminal, is not one: nothing else calls it.
- **Single source:** `version` in `Cargo.toml`'s `[package]` (with `repository`, the
  URL the changelog links to). The app shows it from `CARGO_PKG_VERSION` (settings
  window), and the exe carries it in its version information (Properties → Details:
  version, author, copyright, description), which `build.rs` writes from `Cargo.toml`'s
  `version`, `authors`, `description` and `repository` and `LICENSE`'s copyright line. `package.json` has no version (private, it would drift). `Cargo.lock`
  follows it, and so do the add-on `trayward-ci`'s two (`release.py` updates them all).
- **CHANGELOG.md** (Keep a Changelog's layout, generated, editable): Prepare release
  adds a line per pull request since the last tag (`scripts/changelog.py`, from the
  squash titles on `main`), sorted by type into emoji sections (⚠️ Breaking changes,
  📝 Notes, hand-written ones, 🚀 Features, 🐛 Fixes, ⚡ Performance, 🌐 Translations
  for `feat` / `fix` with `i18n`, 🔒 Security for `security`, 📚 Documentation, 📦 Dependencies for `deps` / `deps-dev`,
  🧰 Maintenance, also for `ci` whatever the type), "**scope:** Text by [@author] in
  [#12] (fixes [#9])" with explicit links (Markdown files don't autolink); author, bot
  flag and closing issues from GraphQL with the workflow's token. Commits without a
  pull request get their short SHA. Release commits are left out, and so is the first
  commit before the first release (the published code as a whole, which
  `[Unreleased]` describes by hand). Lines of a squash description that are
  Conventional Commits themselves (`* fix(stats): …`, known types only) become lines
  of their own with the same pull request (`changes()`), except one with the title's
  type and scope (GitHub's dialog repeats the title as its first line) and repeats. A
  pull request or SHA already mentioned in `[Unreleased]` (outside comments) isn't
  added again, so hand-written lines win. Titles and their scopes go in as literal text
  (`changelog.plain`): tags like `<synthetic>`, @names and bare addresses in code
  spans, `*`, `_`, `<`, `>`, `[`, `]`, `\` and a backtick without its partner escaped,
  so nothing turns into HTML, emphasis, a link or a ping, and markdownlint (MD033,
  MD034) and Prettier pass. An HTML comment under `[Unreleased]`
  (`changelog.TEMPLATE`) says where highlights and breaking changes go; it's kept
  there and left out of a version's section and of the notes. `notes --github`
  (release page) turns the links back into @mentions / #refs (avatars, hovercards;
  bots keep their `apps/` link) and appends "Full Changelog". The same scripts as
  Marqueefin's, with the version read from Cargo instead of Python.
- **Release flow** (no manual tagging):
  1. Actions → **Prepare release** (`prepare-release.yaml`, input `patch` / `minor` /
     `major` / `rc` / `prepatch` / `preminor` / `premajor` / an exact version).
     `scripts/release.py prepare` adds the changelog lines, sets the version in
     `Cargo.toml` and `Cargo.lock` (the app's and the add-on `trayward-ci`'s, and, for a final version, in the Linux packages' recipes,
     `packaging/rpm/trayward.spec` and `packaging/arch/PKGBUILD`) and, for a final version, turns `[Unreleased]`
     into `[x.y.z] - <date>` with a fresh `[Unreleased]` above it and compare links at
     the bottom. It pushes `release/vX.Y.Z` and opens the pull request
     "chore(release): vX.Y.Z" (unknown words in the new notes in a warning box on top:
     they'd fail its CSpell check) with the notes.
  2. Review (edit the notes on that branch if needed) and squash merge.
  3. **`release.yaml`** sees a push to `main` titled `chore(release): vX.Y.Z` (the
     merged release pull request; other pull requests that touch the version publish
     nothing) that changed the version to that untagged one (the first release may
     keep it): builds `trayward.exe` on Windows (`--locked`, no cache) and the Linux
     packages (`linux-packages.yaml`: `.deb` on Ubuntu 24.04, `.rpm` in Fedora 45) and the add-on
     (`trayward-ci.yaml`, see "Add-ons" below), adds their
     SHA-256 sums, the licenses of the crates in it and a build provenance attestation, then `gh release create --target
<sha>` creates the tag and the release from the changelog section with the exe, the packages and the add-on.
     The packages and the add-on aren't required checks: when one fails, the release goes out without
     it and says so in its summary (a broken recipe shouldn't hold back Windows). A release
     candidate's packages are named with `.` where Debian and rpm write `~` (`1.0.0.rc.1`):
     GitHub serves an asset's `~` as `.`, and the sums name what's downloaded.
     Notes are checked before anything is built or published (in "Is this a
     release?"). Prepare release refuses when nothing was merged since the last
     release (`main`'s newest commit carries a release tag), except to make that
     candidate final. It also warns on top of the pull request when the bump looks too
     small for the notes (`release.py check-bump`: breaking changes need a major
     version, a minor one before 1.0; features at least a minor one).
  4. **A pull request merged between Prepare release and the release merge** would
     reach no changelog: the tag goes on the release merge, and the next release only
     looks at what came after it. So `pull-request.yaml`'s "Release notes" job (on
     `release/v*` branches only, skipped elsewhere) runs `release.py missing`: the
     pull requests merged after the release commit that the notes don't mention.
     Re-running Prepare release adds them (and replaces the branch); a hand-written
     line works too. Lines removed from the notes by hand before that stay removed.
  5. **Queues, not cancellations:** `release.yaml` has no workflow-wide `concurrency`
     (GitHub keeps one pending run per group, so a later push could cancel a waiting
     release); its build and publish jobs each queue in their own group, and only
     real releases reach them. The release exe is built with a pinned Rust (`RUST` in
     `release.yaml`, and the same in `linux-packages.yaml` and `trayward-ci.yaml`: a test holds
     them equal), the one toolchain input of the published exe; raise it by pull request.
- **Why it's built this way:** pushes, tags and pull requests made with the
  workflow's `GITHUB_TOKEN` don't start other workflows. So the tag is created in the
  same run that publishes, and Prepare release uses the **release bot**, a GitHub App
  (`actions/create-github-app-token`, environment `release`: `APP_RELEASE_BOT_ID`,
  `APP_RELEASE_BOT_KEY`; the same App as Marqueefin's can be installed here): its
  token is limited to this repository, contents and pull requests; its branch and pull
  request start CI and the title check like anyone's, and it's the author of the
  release commit (never whoever started the run: see the co-author note in the
  workflow). The bot makes that commit through the Git database API (tree, commit, then
  the branch), not with `git push`: GitHub signs a commit a GitHub App creates that way,
  so it shows as Verified, which `main`'s ruleset needs (signed commits, no bypass). The
  workflow's own token only reads, the checkout keeps no credentials, and the bot's
  token is made in the last step, for the commit and the pull request alone. The dev tools
  from npm (CSpell, for the notes) run in a job of their own before it, which passes on only
  the words it doesn't know: no npm package runs where the token is, or where the commit's
  files are made, and the commit may change only `Cargo.toml`, `Cargo.lock` (the app's
  and the add-on's), `CHANGELOG.md` and the two recipes. The release exe is built without a
  cache (zizmor: cache poisoning), on Windows, and published from Linux, where the
  attestation and `gh` live. It has the C runtime linked in (`.cargo/config.toml`,
  `+crt-static`, for every build): `VCRUNTIME140.dll` isn't part of Windows, and "one
  exe, no runtime" means it starts on a PC without the Visual C++ redistributable. A
  fork doesn't publish (`github.event.repository.fork`): synced with a release commit,
  it would release under its own name.
- **The first release:** the private history isn't published; the public repository
  starts with one commit of the code as it is. Run Prepare release with the version
  `Cargo.toml` has (or a higher one): `release.py` allows the current version while no
  `v*` tag exists, and `release.yaml` releases it although the version didn't change.
- Pushing a tag by hand (`git tag v1.2.3 && git push origin v1.2.3`) still releases;
  the tag must match `Cargo.toml` at that commit.
- **Pre-releases** (`1.0.0-rc.1`): `prepare` adds the new lines to `[Unreleased]`
  and changes the version, but makes no section of its own; the notes come from
  `[Unreleased]` and they become GitHub pre-releases. Bumps work like npm's
  (`minor` of `1.1.0-rc.1` is `1.1.0`; `preminor` of `1.0.0` is `1.1.0-rc.1`, counting
  from rc.1, not npm's rc.0); `rc` is the next candidate (`1.1.0-rc.1` →
  `1.1.0-rc.2`) and refuses a final version.
- `scripts/release.py` (stdlib): `current`, `next <how>`, `prepare <how>`,
  `notes <version>`, `missing`, `check-bump`, `--root <dir>` to work on a copy
  (`scripts/tests/`).
- **Code signing:** not yet. The release has a SHA-256 sum and a build provenance
  attestation (`gh attestation verify trayward.exe --owner <owner>`), which prove
  where the exe was built, but Windows SmartScreen and Smart App Control look for an
  Authenticode signature. A free signing service for open source (e.g. SignPath
  Foundation) would sign it in `release.yaml`, in the build job: it changes the file, so it
  comes before the sums, the attestation and the update's signature (below), and conflicts with
  none of them.

### Signed updates

For Trayward updating itself ([how](how-it-works.md#updating-itself)): a release's
`trayward-update.txt` names the version and the SHA-256 sums and sizes of `trayward.exe` and
`trayward-ci.exe` (which Trayward [starts](how-it-works.md#ci-runners-and-pipelines) only if it's named there), and
`trayward-update.txt.sig` is its signature (`scripts/update_signature.py`; ECDSA P-256 over
SHA-256, which Windows and OpenSSL both check without a new crate).

- **Why not the SHA-256 sum alone:** it's on the same page as the exe, so whoever can replace one
  can replace both. The signature needs a key that isn't there. It covers the version too, so an
  older release, correctly signed, can't pass for a new one. What it can't stop: someone who can
  approve a run of the release workflow, or change it on `main`.
- **Why a key of our own beside Authenticode:** a certificate expires and its publisher can change;
  this key stays the same for every version out there, and works on Linux.
- **The text is a contract** with every published version that updates itself: the first line names
  the format, and lines a version doesn't know are left alone.
- **Two keys** are in `assets/update-keys/`: `current.pem` and `spare.pem`, public keys only.
  Either signature counts. The current private key is the secret `UPDATE_SIGNING_KEY` of the
  environment `release-signing`, with a copy kept offline; the spare's is only offline, with a
  passphrase.
- **In the release:** the job "Sign the update" waits for the maintainer's approval, then signs;
  the publishing job checks the signature against the exe and the add-on it publishes. When the add-on's build
  failed, the exe is signed and released without it. While `assets/update-keys/`
  has no key, the job is skipped and releases go out unsigned. From the first key on, none goes out
  without a signature: a rejected or failed signing publishes nothing.

**Setting it up**, once, by the maintainer:

1. The environment, under Settings → Environments → New environment: `release-signing`, with
   "Required reviewers" (the maintainer; "Prevent self-review" off when there's only one), and
   under "Deployment branches and tags" only the branch `main` and the tags `v*`. Do this before
   the public keys are merged: GitHub makes a missing environment by itself, without any rule.
2. The keys, in a folder outside the repository (Linux or WSL; the spare asks for its
   passphrase):

   ```sh
   openssl genpkey -algorithm EC -pkeyopt ec_paramgen_curve:P-256 -out current.key
   openssl genpkey -algorithm EC -pkeyopt ec_paramgen_curve:P-256 -aes-256-cbc -out spare.key
   openssl pkey -in current.key -pubout -out current.pem
   openssl pkey -in spare.key -pubout -out spare.pem
   ```

3. `current.key`'s text goes into the environment's secret `UPDATE_SIGNING_KEY`. Both `.key` files
   go into an offline backup (a password manager, a USB stick), then off the PC.
4. `current.pem` and `spare.pem` go into `assets/update-keys/`, and into `KEYS` in
   `core/src/self_update.rs` (a test holds both the same), by pull request. From the release after that
   on, Trayward offers to update itself.

**When the current key is lost or stolen:** put the spare's private key into the secret (without
its passphrase: `openssl pkey -in spare.key`) and release: versions out there accept it. In that
release, `current.pem` is the old spare and `spare.pem` a new one, so a stolen key no longer counts
once people have it. Versions that haven't updated yet still accept the stolen key.

## CI and updates

- **One command, everywhere:** `npm run check` (`scripts/check.mjs`) runs every
  check: rustfmt, Clippy, Prettier, markdownlint, CSpell, Ruff lint + format,
  actionlint, zizmor, LF line endings, then the Rust tests and the release scripts'
  tests. CI's "Lint and checks" job runs it without Rust (`--no-rust`), and the Rust
  jobs run the Rust part on Windows; `npm run format` runs only the
  tools that fix files, without the other checks and the tests. Tools
  come from `node_modules` and `.venv` (or PATH), no activation needed.
- **Workflows** (overview for humans: `.github/workflows/README.md`; keep it in step):
  - `ci.yaml` (push to main, pull requests, by hand): "Lint and checks" (Linux),
    "Rust (oldest)" / "Rust (newest)" on Windows (`rust-version` from `Cargo.toml` and
    stable; Clippy, tests; the newest also rustfmt, coverage with cargo-llvm-cov and
    the release build as an artifact). The coverage report's file paths are made
    relative to the repository before upload: llvm-cov writes absolute Windows paths,
    which the scanner on Linux couldn't match to the sources. Rust runs on Windows because the app only
    builds there (`build.rs` needs the Windows SDK's `rc.exe`). "Core on Linux" runs Clippy and the tests (measured) of the core
    crate (`core/`) and of the Linux app (`linux/`, with libdbus's headers installed) on Linux, so the logic keeps building and working on other systems (its Linux module
    `os/linux/` and the fallbacks it takes from `os/other.rs` are tested only there; the runner has
    OpenSSL's headers), and Clippy for FreeBSD, where the core runs on `os/other.rs` alone, so no
    fallback goes missing; it isn't a required check.
  - `pull-request.yaml`: "PR title" (commitlint and CSpell: the title becomes a
    CHANGELOG.md line, which CSpell checks; on failure the run summary explains it),
    and "Release notes" on release pull requests (see the release flow above).
    The commit-msg hook spell-checks the first line too.
  - `pr-title-help.yaml` (`workflow_run` after `pull-request.yaml`, so forks too; not
    `pull_request_target`, which GitHub blocks on public repositories from 2026-12-02,
    and an Actions policy allowing it again would be one more setting to keep): a
    comment on the pull request when the title fails (`scripts/pr_title.py`: commitlint's rules in plain
    words, types and their release-notes sections, scopes, unknown words; words in the
    pull request's own `cspell.config.yaml` and scopes in its `commitlint.config.mjs`
    count, both read as text through the API, never run), updated to "✅ fine now"
    with the release-notes line once fixed; found again by its
    `<!-- trayward:pr-title -->` marker, in a comment of `github-actions[bot]` only
    (anyone could write the marker). The title is quoted as code, so its Markdown,
    @mentions and #refs stay text. Never checks out or runs the pull request's
    code (main's checkout; the pull request found by the run's commit, its title and
    author read through the API, no artifacts; the checks in a job that only reads, the
    comment written by a job where nothing from npm runs); zizmor's
    dangerous-triggers finding is ignored with that reason.
  - `prepare-release.yaml`, `release.yaml`: see above.
  - Weekly, public repository only: `scorecard.yaml` (OpenSSF Scorecard, badge),
    `links.yaml` (lychee, `lychee.toml`). They test `github.repository_visibility`,
    which every event has (a `schedule` payload may lack `repository`).
  - Scorecard's "CII-Best-Practices" check asks for the
    [OpenSSF Best Practices badge](https://www.bestpractices.dev). Trayward isn't registered
    there yet, so that check stays at 0. `.bestpractices.json` holds the answers ready, each with
    where to see it (the site reads the file as proposals once the project is registered): keep
    them true when what they name changes. The ones only a person can vouch for (what they know,
    how fast they answer) are left out.
  - `fuzz.yaml`: cargo-fuzz (libFuzzer) on the core's parsers, through the core's
    `fuzzing` feature (entry points that take raw bytes; never in the app's build).
    The targets are a workspace of their own (`fuzz/`, its own `Cargo.lock`, kept by
    Dependabot), so libFuzzer and its crates never reach the app's lockfile, cargo-deny or
    the exe. On Linux, where the core builds; cargo-fuzz needs a nightly Rust, pinned by
    date in the workflow. Half a minute per target on changes to the core, ten minutes
    each on Sundays; not a required check (it doesn't run on every pull request). It also
    counts for OpenSSF Scorecard's Fuzzing check, which looks for `libfuzzer_sys` in the
    Rust files.
- **Add-ons** (`addons/trayward-ci/`): a workspace of its own with its own `Cargo.lock`, so
  the app's crates and exe don't change with it. It builds the app's core, so both lock
  files move together: Dependabot has the two folders in one entry. ci.yaml's jobs "Rust", "Core on
  Linux" and "Rust dependencies" check it with the app; the scripts and hooks name it beside it.
  - **Released with the app, under its version** (`release.py` sets both, a test holds them equal):
    it's built from the app's core and writes for the app's reader of extensions, so the pair that
    fits comes from one release, and there's one changelog and one release flow. Its own releases
    would need tags of another name and must never be GitHub's "latest", which the app's update
    check reads. The price: a fix of the add-on waits for the app's next release.
  - **`trayward-ci.yaml`** builds it for Windows and Linux, in CI (artifacts to try) and in a
    release: `trayward-ci.exe`, `trayward-ci-linux-x86_64`, `trayward-ci-SHA256SUMS.txt` and
    `trayward-ci-THIRD-PARTY-LICENSES.txt` (one for both, `licenses.py --addon`). As with the Linux
    packages, its failure doesn't hold back a release, whose notes then say it's missing (its users look there).
  - **One Linux program for every distribution**, not a package each: it may link only the C
    library and libdbus. The core can use OpenSSL, whose major version differs (Fedora 45 has 4,
    Ubuntu and Debian 3), so nothing in the add-on may call what needs it (hashes, HTTPS); the
    workflow fails when the program links anything else.
- **Rulesets** (set up in GitHub, not in the repository) on `main`:
  - `main`: pull requests only, squash, signed and linear history, no force push or
    deletion, and the five job names of ci.yaml and pull-request.yaml ("Lint and
    checks", "Rust (oldest)", "Rust (newest)", "PR title", "Release notes") as
    required checks (a job skipped by its `if` counts as passed), from
    GitHub Actions only, with "require branches to be up to date", so every merged
    state has passed CI (what gets released is what was tested). **No bypass**, not
    even for admins. Renaming a job means updating it.
  - `reviews`: one approval by a code owner (`.github/CODEOWNERS`), on the latest
    push. Admins may bypass it in a pull request: GitHub doesn't let you approve your
    own, and since `main` can't be bypassed, the checks still apply. Pull requests
    from the release bot, Dependabot and contributors need the maintainer's approval
    (a leaked bot key can't merge anything).
  - Code scanning (CodeQL, public repository only) and release tags, in two rulesets:
    `v*` can't move or be deleted, for anyone. Who may create one isn't restricted:
    GitHub accepts its Actions integration as a ruleset's bypass only in an
    organisation's repository, and without it the Release workflow couldn't tag. A tag
    is what gets built and published, so the keys that could make one are kept few: the
    release bot only opens the release pull request, and its key lives only in the
    `release` environment, limited to `main`; releases are immutable once published.
    Pushing a tag by hand stays the maintainer's way in. CodeQL runs as
    GitHub's default setup (no workflow file): Rust (generally available since October
    2025, analysed without a build), Python, JavaScript and the workflows.
- **Repository settings** (Settings → General): squash merging only, its default
  message **"Pull request title and commit details"** (`squash_merge_commit_title:
PR_TITLE`, `squash_merge_commit_message: COMMIT_MESSAGES`): the title is what the
  "PR title" check linted (GitHub's default takes a lone commit's message instead), and
  the commit list fills the description with `* fix: …` lines to keep or delete.
  Auto-merge on, branches deleted after merging, "Update branch" suggested, no wiki or
  projects. Actions: only selected actions (GitHub's, verified creators, and the
  patterns `SonarSource/*`, `lycheeverse/*`, `ossf/*`, `taiki-e/install-action@*`,
  `dependabot/*`), full SHAs required, the workflow token read-only by default. Releases are
  immutable (Settings → General → Releases): once published, the exe and the tag stay as
  they are; `gh release create` uploads the assets before it publishes, so the workflow
  works with it. The picture link previews show is `.github/social-preview.png` (1280×640,
  from the demo's pictures), uploaded under Settings → General → Social preview: GitHub
  has no API for it, so a new one has to be uploaded by hand. Discussions are on, with
  a pinned welcome post in Announcements; the issue forms send questions to Q&A.
- **Supply chain in CI:** `npm ci --ignore-scripts` everywhere (no install script of
  any package runs; a pull request's package.json may come from a fork); `cargo …
--locked` (Cargo.lock decides); Python tools from `requirements-dev.txt`, pinned
  **with hashes** (`pip-compile --generate-hashes` from `requirements-dev.in`;
  Dependabot updates both); the read-only token only in the separate "zizmor (online
  audits)" step. actionlint-py is a source package that downloads the actionlint
  binary when installed (the one tool outside the hashes). cargo-llvm-cov comes
  prebuilt in a fixed version from `taiki-e/install-action` (pinned by SHA), which
  checks the download against its own checksums: building it took minutes of every
  Windows run.
- **Actions are pinned to full commit SHAs** with the version as a comment
  (`actions/checkout@<sha> # v<version>`); Dependabot updates both. `persist-credentials:
false` on every checkout that doesn't push; top-level `permissions` minimal,
  widened per job. zizmor checks all of this (online audits in CI with the read-only
  token, `--offline` locally; `.github/zizmor.yaml` sets the Dependabot cooldown it
  expects to 3 days). Node's version has one source: `devEngines.runtime` in
  `package.json` (`^24`: the newest 24.x LTS). npm refuses `npm ci` with another major
  (`onFail: error`), and `actions/setup-node` (`node-version-file: package.json`)
  installs it in CI.
- **Dependabot** (`dependabot.yaml`, auto-merge for safe updates in
  `dependabot-auto-merge.yaml`): cargo, npm, pip, github-actions; weekly, a **3-day
  cooldown** for new releases (`.npmrc` `min-release-age=3` matches it, so npm
  accepts what Dependabot proposes), Conventional Commits prefixes (`fix(deps)` for
  crates, which ship in the exe, `chore(deps-dev)`, `ci(deps)`), grouped (minor /
  patch). Crate updates stay manual. Auto-merge is turned on with the workflow's
  token, so the merge itself starts no workflows on `main` (no CI run, SonarQube
  analysis or `trayward-<sha>` artifact for that commit): the pull request was green
  and up to date, and the next merge or the weekly runs catch up. The release bot's
  key isn't available to Dependabot's runs, which is why it isn't used there.
- **Everything is pinned exactly:** `Cargo.lock`, npm packages in `package.json` (no
  ranges; `.npmrc` `save-exact=true` for new ones, Dependabot
  `versioning-strategy: increase` moves the pin), Python tools by hash, actions by
  SHA. The ranges are `devEngines`: Node `^24`, and npm `^11 || ^12` (only a warning
  otherwise). CI uses the npm that comes with Node 24; npm 12 writes the same lockfile and
  knows `min-release-age` and `save-exact` too (checked with 12.2.0).
- **Release supply chain:** a signed GitHub build attestation for `trayward.exe`,
  the Linux packages and the add-on `trayward-ci` (public repository), and their SHA-256 sums next to them.
- **Rust lints** (`Cargo.toml` `[workspace.lints]`, all three crates): Clippy's default set
  as warnings (errors in CI), plus `undocumented_unsafe_blocks`, `unwrap_used`,
  `expect_used`, `panic` (tests may: `clippy.toml`), `dbg_macro`, `todo`,
  `unimplemented`, `print_stdout`, `print_stderr` and `allow_attributes_without_reason`;
  `unsafe_op_in_unsafe_fn` and `unused_must_use` denied; rustdoc's broken and private
  links and stray HTML denied (`cargo doc` in `npm run check` and CI). Text is
  never cut by position (`string_slice`). Not yet: `indexing_slicing` (about 100 places;
  ROADMAP.md). rustfmt
  (`rustfmt.toml`): 120 columns, `use_small_heuristics = "Max"`.
- **Dependencies** (`deny.toml`, cargo-deny 0.21.0): RustSec advisories (vulnerable,
  unmaintained, yanked), licenses MIT or Apache-2.0 (exceptions by crate name: `foldhash`
  Zlib, `unicode-ident` Unicode-3.0, `target-lexicon` Apache-2.0 with LLVM's exception, build
  time only), crates.io only, no wildcard versions; two versions of a crate only warn. It checks
  every crate of the workspace (`--workspace`: the Linux app isn't a default member) with every
  feature (`all-features`: the GTK windows' crates ship in the Linux packages). CI's "Rust dependencies" job installs it prebuilt
  (taiki-e/install-action, checksums); locally `cargo install --locked`. Its version
  follows the 3-day rule like everything else.
- **Third-party licenses** (`scripts/licenses.py`): MIT and Apache-2.0 want their text
  to go with every copy, and the app is one exe. So each release has
  `THIRD-PARTY-LICENSES.txt` next to it: the crates `Cargo.lock` pins for the Windows exe
  (those it's built from, not the ones only tests use) with the license files from their
  own sources, each different text once, and a line for Rust's standard library. It's
  made in the release's build job, not kept in the repository (it would change with
  every crate update). The README links to the latest one, Settings → About →
  **Licenses** to the one of the running version (`update::licenses_url`). The same
  script without `--out` is a check (`npm run check`, CI's "Rust dependencies"): a crate
  that ships no license file fails it, and gets its text in the script's `EXTRA`. The Linux
  packages have a file of their own inside (`--linux`), the add-on `trayward-ci` one next to it
  (`--addon`).
- **Ruff** (`ruff.toml`): F, E9, B, UP, SIM, DTZ, C90 (max complexity 10), S, I, A, C4,
  PIE, RET, PERF, RUF for the release scripts; `S310` (urlopen on GitHub's fixed API
  URL) ignored. **100 columns** for the scripts and docs (Ruff `line-length`, Prettier
  `printWidth`, `.editorconfig`); Markdown keeps its own breaks (release notes join
  them again, see `changelog.unwrap`).
- **CSpell** (`cspell.config.yaml`): British and American English; Win32 names (all
  caps, with underscores) and Segoe Fluent Icons code points are skipped by pattern,
  the project's own words are listed (sorted).
- **Git hooks** (Husky, installed by `npm ci`): pre-commit runs lint-staged (only
  staged files, fixes restaged, one tool at a time; `cargo fmt` for Rust), commit-msg
  runs commitlint and spell-checks the first line, pre-push runs Clippy and the
  tests. CI sets `HUSKY=0`.
- **SonarQube Cloud**, analyzed in CI (the "SonarQube Cloud" job of `ci.yaml`,
  `sonar-project.properties`) for the coverage: automatic analysis can't read coverage
  reports. The Rust (newest) job uploads `coverage-rust` (`cargo llvm-cov --lcov`, paths
  made relative to the repository); the SonarQube job takes it from the same run and
  makes its paths absolute, and passes the report's own path as an absolute one: the scanner
  makes a module of each Cargo package (the app, the core) and looks for the report from each
  module's folder, so the core got none. "Lint and checks" runs the release scripts' tests
  again under coverage.py and uploads `coverage-python` (Cobertura XML) for it too, and the
  web companion's page's tests under Node's runner (`coverage-js`, lcov with relative paths).
  "Core on Linux" measures the core and the Linux app the same way (`coverage-rust-linux`), and
  the SonarQube job passes all three Rust reports (Windows, Linux, the add-on's). **Coverage** aims at 80 % overall, Sonar's bar for
  new code: the windows are laid out and drawn in tests into memory (`gfx::testing::offscreen`,
  no window), and the Linux app's D-Bus parts run on a bus its tests start (`linux/src/test_bus.rs`,
  `dbus-daemon` with stand-ins for the tray, notifications, KWin, the idle monitor). Left out of
  it, with the reason in `sonar-project.properties`: `app/` (event handling and window
  procedures), the Win32 glue that only runs with real windows (`win.rs`, `edit.rs`,
  `menu.rs`, `uia.rs`, `main.rs`); on Linux the entry points, the tray's wiring
  (`app/run.rs`), the GTK windows' widgets, X11, the keyring, and the tests that type into real
  GNU screen, kitty and WezTerm panes (`terminal/reach_real.rs`: CI has kitty and a screen too old to read, not WezTerm). HTTP and TLS are tested against a server on 127.0.0.1. It runs for `main` and for pull
  requests from this repository only: a fork's pull request gets no secrets in its run,
  and is analyzed once merged. (It used to run on `workflow_run` to analyze forks too,
  checking out their code next to the token; Scorecard and CodeQL rightly flag that
  pattern, whatever the scanner does with the code.) Clippy isn't run by the scanner (it's
  on Linux; CI runs Clippy on Windows).
  Organization and project key are repository variables (`SONAR_ORGANIZATION`,
  `SONAR_PROJECT_KEY`). `main`'s analyses pass `sonar.projectVersion` (read from
  `Cargo.toml` with `sed`, no repository code runs), so with New Code = "Previous
  version" SonarQube shows what each release adds and marks releases in its Activity
  graph. The whole repository is analyzed (SonarQube Cloud ignores `sonar.sources` now), but for
  the release scripts' tests (`sonar.exclusions`). Findings that stay are listed in `sonar-project.properties`
  with their reasons (`sonar.issue.ignore.multicriteria`), not clicked away on the website:
  the release scripts taking file names from their command line, the dev scripts
  starting tools from PATH, and the complexity limit (30) in the files that draw the
  windows and handle their events (`app/`, `flyout.rs`, `settings_window/`,
  `stats_window/`, `widget.rs`, `tip.rs`), where one function per window is the design. Everywhere
  else the limit holds: a function over it is split. Clippy's `redundant_closure_for_method_calls` is on because
  Sonar asks for the same.

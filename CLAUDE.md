# git-tools

A Rust workspace of CLI tools for git repository discovery, analysis, and management.

## Workspace Structure

- **`common/`** - Shared library with git URL parsing, repo discovery, language detection, transport,
  shared config reading, and parallel execution
- **`clone/`** - Acquisition only: clone repos from various spec formats (org/repo, SSH, HTTPS), always
  a flat checkout. Carries no bare-container/layout-conversion code. Worktrees are worktrunk's job
  (`wt`, github.com/max-sixty/worktrunk); the `worktree` crate was retired 2026-11-04.
- **`ls-git-repos/`** - Recursively discover local git repos with language filtering
- **`ls-github-repos/`** - List GitHub org/user repos via API with language filtering
- **`ls-owners/`** - Detect CODEOWNERS files and identify un-owned code paths
- **`ls-stale-branches/`** - Find abandoned branches (no commits for N days)
- **`ls-stale-prs/`** - Find stale pull requests
- **`reposlug/`** - Extract owner/repo slug from git remote

## Build & Test

```bash
otto ci          # Full pipeline: lint + check + test
otto build       # Release build
otto install     # Install all binaries to ~/.cargo/bin
cargo test --workspace  # Run all tests
```

## Install & Wiring

Two separate installers are involved. Don't conflate them.

### 1. Rust binaries → `otto install`

```bash
otto install     # cargo install --path each workspace member into ~/.cargo/bin
```

The `.otto.yml` `install` task loops over `*/Cargo.toml` and runs `cargo install --path <dir>`
for every workspace member, replacing the binaries in `~/.cargo/bin`. This is the only
supported way to install the whole workspace locally.

- Releasing is done with `/shipit`: commit → `bump` (patch by default; `0.x.y` synchronized
  across all crates) → push `main` + annotated `vX.Y.Z` tag → `otto install`. The `v*` tag
  triggers `.github/workflows/release.yml` to build the x86_64 Linux release tarball.
### 2. Shell function `clone` → `clone shell-init zsh`

The `clone` shell function is NOT a static file and NOT a binary — the
**binary emits its own wrapper function** via a `<bin> shell-init <shell>` subcommand
(`zsh` today; the emitter is structured so `bash`/`fish` can be added later). The function
wraps the binary and `cd`s the parent shell into the printed path. Install is one guarded
`eval` line in your `.zshrc` (matching the house `qai`/`aka` pattern):

```zsh
if hash clone 2>/dev/null; then eval "$(command clone shell-init zsh)"; fi
```

`command <bin>` is load-bearing: it runs the on-PATH binary even if a same-named function
is already defined, so the `eval` always *redefines* the function with the freshly emitted
body (the cutover-ordering fix). The `hash` guard degrades gracefully when the binary isn't
installed. The header comment in the emitted body carries the binary's `BUILD_VERSION`, so a
stale function in a long-running shell is diagnosable against `<bin> --version`.

Wrapper contract (do not break it — design: `docs/design/2026-06-29-shell-init-subcommand.md`):

- The **binary** prints the destination path to **stdout**, all errors to **stderr**, and
  exits non-zero on failure.
- The **function** captures stdout, bails on the binary's non-zero exit *before* any `cd`,
  and guards against empty/non-directory output. This is what keeps a failed clone from
  silently `cd`-ing you to `$HOME` (the bug fixed in v0.2.5). If you ever make the binary
  print diagnostics to stdout, you reintroduce that bug.
- `<bin> shell-init` and `-h/--help/-v/--version` pass straight through the function (no
  stdout capture, no `cd`) — so re-emitting interactively after the function is loaded
  prints the script instead of being swallowed.

The function source of truth lives in the binary: `clone/src/shell.rs` (shared
rejection error in `common/src/shell.rs`). The contract is
locked by `tests/shell-functions.zsh` (the `shell-test` otto task), which `eval`s the
*emitted* function and exercises the prints-path / does-the-`cd` / failed-clone guard.

### 3. Reproducible wiring → the `manifest` CLI

The binary installs (`~/.cargo/bin`) are owned by the `manifest` CLI reading
`scottidler/dotfiles/manifest.yml` — NOT by anything in this repo. The `scottidler/git-tools`
block lists the `cargo:` crates to install. The wrapper functions are NOT a `manifest`
symlink anymore: they comes from the `eval` line in the dotfiles-tracked `.zshrc`. To
change what gets installed, edit `manifest.yml` and run `manifest`; to change the wrapper
delivery, edit `.zshrc` (the `eval` lines) — there is no longer a `~/.shell-functions.d/*`
link to hand-edit.

### What NOT to do

- **No bash/Python tools here.** git-tools is Rust-only. The Python predecessor `scottidler/git`
  holds the not-yet-ported helpers (`clone-lite`, `default-branch`, `git-objects`,
  `remote-origin-url`, `reponame`); any tool with a Rust twin here was removed from that repo.
  Don't re-add shell/Python reimplementations of workspace crates.
- **Don't reintroduce a static `shell-functions.sh` or a `~/.shell-functions.d/*` symlink.**
  The wrappers are binary-emitted (`<bin> shell-init zsh`) and installed via the `.zshrc`
  `eval` lines; to change the install, edit `dotfiles/manifest.yml` (binaries) or the
  dotfiles `.zshrc` (eval lines) and run `manifest` — never hand-edit live symlinks.
- **Don't `cargo install --path .`** from a single crate dir expecting the whole workspace — use
  `otto install`.
- **Don't print to stdout from the `clone` binary except the destination path** (see wrapper contract).
- **Tagging**: only via `/shipit`/`bump`, only on `main`, annotated, single flat `v*` tag for the
  whole workspace — never per-crate tags.

## Bare containers (read-only here)

`clone org/repo` always produces a **flat checkout**. The `worktree` crate (`init`,
`migrate`, `flatten`, switch/list/prune/pick) was retired 2026-11-04 in favor of
worktrunk (`wt`); see `docs/design/2026-11-04-retire-worktree-for-worktrunk.md`.
Nothing here creates a bare container any more, but existing ones remain and
discovery still understands them:

```
~/repos/<org>/<repo>/        # the container (the "logical repo")
  .bare/                     # git clone --bare -> database only, no working files
  .git                       # a FILE, one line: "gitdir: ./.bare"
  <branch>/                  # one worktree per checked-out branch
```

- **Repo-path contract.** `~/repos/<org>/<repo>` is the logical repo (one row in
  discovery); with `with_per_worktree`, each worktree is its own row
  (`common::bare::resolve_worktrees` parses `git worktree list --porcelain`).
- **Persona invariant (security).** Worktrees must stay under `~/repos/<org>/`, so the
  `~/.gitconfig` `includeIf "gitdir:~/repos/tatari-tv/"` still fires and commits carry
  the work identity. A worktree placed outside the org prefix silently reverts to the
  home identity.
- **Config** (`common::config`) is YAML-primary at `~/.config/git-tools/git-tools.yml`
  (`$GIT_TOOLS_CFG` overrides the path), falling back to the legacy INI
  `~/.config/clone/clone.cfg` (`$CLONE_CFG` overrides that path) when the YAML
  file is absent. Carries a per-org `orgs.<org>.sshkey` map (`orgs.default` is the
  catch-all). Example: `git-tools.yml.example` at the repo root.
- **No `cd` navigation magic.** The binary prints a destination path to stdout and the
  shell function `cd`s into it (see Install & Wiring). There is no `chpwd` hook.

Module map: `clone/src/{cli,config,shell}.rs` over a thin `main.rs` + testable
`lib.rs`, flat-only. Shared transport (`common/src/transport.rs`) and config reader
(`common/src/config.rs`) live in `common`.

## Key Conventions

- **Error handling**: `eyre::Result<T>` everywhere
- **CLI**: `clap` derive macros with `--version` showing `git describe` output
- **Parallelism**: `rayon` for CPU-bound work, `ParallelExecutor` from common
- **Repo discovery**: `RepoDiscovery` scans `max_depth` levels (default 2, `None`
  = unbounded) for `.git` (dir or file) and bare containers (`.bare/`)
- **Slug format**: Always `owner/repo` - derived from git remote URL or filesystem path fallback
- **Git invocation**: route through `common::git::run` (mutations) / `common::git::output`
  (reads); never hand-roll `Command::new("git")` in production code
- **URL parsing**: `common::git::parse_repospec()` is the host-agnostic parser
  (GitHub/GitLab/Bitbucket/enterprise, all URL forms) returning `RepoSpec`;
  `parse_git_url()` is a thin `Option`-returning shim over it
- **Config**: YAML for all configuration (never TOML for config files)
- **Logging**: `--log-level` flag (per crate) wired to `common::log::init`; stderr target, no `RUST_LOG`
- **Tests**: `#[cfg(test)]` modules with `tempfile` for fixtures
- **Versions**: All crates synchronized at same version, released together

## CI

- **Otto** (`.otto.yml`): lint, check (cargo check + clippy + fmt), test, coverage
- **GitHub Actions**:
  - `.github/workflows/ci.yml`: on push/PR to `main`, runs `cargo fmt --check`, `cargo clippy --workspace --all-targets -D warnings`, `cargo test --workspace`, and a build matrix (ubuntu + macos)
  - `.github/workflows/release.yml`: triggered on `v*` tags, builds the x86_64 Linux release tarball

## Common Crate Modules

- `git::parse_repospec(input) -> Result<RepoSpec>` - host-agnostic parser (all URL forms); `git::slugify_branch` lowercase-hyphenates a branch name
- `git::parse_git_url(url) -> Option<String>` - thin shim over `parse_repospec`; `git::get_repo_slug_from_path` reads `origin` from disk
- `git::run` / `git::output` - the single git-command runner (captured stderr, env overrides, `git::ssh_command` for `GIT_SSH_COMMAND`)
- `log::init(level, project)` - `--log-level` -> stderr, idempotent, no `RUST_LOG`
- `repo::RepoInfo` - path + slug (+ opt-in `worktree`) for a repo; bare containers resolve `path` to the default-branch worktree
- `repo::RepoDiscovery` - find repos under paths (`with_max_depth`, `with_per_worktree`), bare-container aware
- `language::detect_language(path) -> Option<String>` - three-stage detection (markers, extensions, fallback)
- `parallel::ParallelExecutor` - rayon-based parallel repo processing
- `bare::resolve_worktrees(container) -> Result<Vec<WorktreeRow>>` - one `git worktree list --porcelain` parse (path, branch, head, bare, locked); the only consumer is `repo::RepoInfo::worktrees_of`
- `transport::clone_with_fallback` / `transport::try_clone` / `transport::REMOTE_URLS` - the shared acquisition primitives (SSH-first, HTTPS-fallback `git clone`) used by `clone`
- `config::default_branch() -> Result<Option<String>>` / `config::find_ssh_key_for_org(repospec) -> Result<Option<String>>` - the shared config reader: YAML-primary (`~/.config/git-tools/git-tools.yml`, `$GIT_TOOLS_CFG`), falling back to the legacy INI `clone.cfg` (`$CLONE_CFG`, `~/.config/clone/clone.cfg`) when the YAML file is absent. Fail-closed: the first location whose file exists is THE config for the run - a present-but-malformed file is a loud `Err`, never silently skipped in favor of a lower-precedence file. A missing `default-branch` or an unmatched org is a permissive lookup miss (`None`), not an error.

## Design Docs

Located in `docs/design/`. Created via `/create-design-doc`, executed via `/how-to-execute-a-plan`.

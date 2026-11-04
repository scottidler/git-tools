# Retire the worktree crate, adopt worktrunk (wt)

## Motivation

- `worktree` (this repo, `worktree/`) manages git worktrees in a bare-container layout: switch, list, prune, an fzf picker, plus `init`, `migrate`, `flatten`.
- worktrunk (`wt`, github.com/max-sixty/worktrunk, Rust, on crates.io) does switch, list, remove, merge, hooks, and ships a Claude Code plugin (`worktrunk@worktrunk`).
- Two worktree tools means two sets of skills, shell wrappers, and muscle memory. Scott already removed the `worktree` alias in aka.
- Own less code. worktrunk is maintained and has more features.

## Requirements

- Delete the `worktree` crate from the workspace.
- Every reference to the `worktree` CLI in `git-tools`, `dotfiles`, and `claude` is removed or points at `wt`.
- `clone` keeps working, flat checkout only.
- Existing bare containers keep working: `wt` handles bare repos (worktrunk `config.md`, "Bare repository cloned to ...").
- `ls-*` tools keep enumerating bare-container worktrees.

## Non-Goals

- Rebuilding `worktree init`, `migrate`, `flatten` on top of `wt`.
- Rewriting historical docs under `docs/design/`.
- Changing `clone`'s flags beyond help-text and comment edits.

## What changed

`git-tools` (commit `dfece2a`)

- Removed `worktree/` and `common/src/rkvr.rs` (only `worktree migrate/flatten` used it). Archived with `rkvr rmrf`.
- `common/src/bare.rs` trimmed to `WorktreeRow`, `resolve_worktrees`, `parse_worktrees`. `repo/info.rs:67` is the only caller. The mutation primitives (`add_worktree`, `resolve_and_add`, `assert_all_clean`, `is_dirty`, `default_branch`) were only used by `worktree`.
- `tests/shell-functions.zsh` and the `.otto.yml` help line cover `clone` only.
- `clone` help text points at `wt switch --create <branch>`.

`dotfiles` (commit `81ca406`)

- `HOME/.zshrc`: `wt config shell init zsh` replaces `worktree shell-init zsh`.
- `manifest.yml`: `worktree` removed from the `scottidler/git-tools` cargo list; `worktrunk` added to the crates.io list.
- Comment fixes in `sweep-repos` and `manifest.yml`.

`claude` (commit `8756938`)

- Removed `HOME/.claude/skills/worktree/`. Plugin `worktrunk@worktrunk` (user scope, declared in `settings.json`) supplies `worktrunk` and `wt-switch-create`.
- `clone` skill no longer documents `--worktree`, `--migrate`, `--flat`.
- Comment fixes in `branch-name-guard.sh` and `relocate-targets`.

Machine: `cargo uninstall worktree`; `wt` installed from a local clone (`v0.81.0-103-gc60d061cc`).

## Capability lost

- `worktree init <org>/<repo>`: clone into a new bare container. No `wt` equivalent.
- `worktree migrate` / `flatten`: convert a checkout between flat and bare layouts. No `wt` equivalent.
- Net: new repos are flat; bare containers only exist where they already do. Existing ones are read and driven by `wt`.

## Validation

- `otto ci` green in `git-tools` with a non-symlinked `TMPDIR`.
- With the default `TMPDIR` (`/tmp/claude-1000`, a symlink), `repo::discovery::tests::test_discover_mixed_flat_and_bare_container` fails on a path comparison (`/media/...` vs `/tmp/claude-1000/...`). Not confirmed to fail without these changes: the stash check printed no result.
- `zsh tests/shell-functions.zsh` passes.
- `repo::discovery::tests::test_discover_mixed_flat_and_bare_container` fails the same way at v0.4.2 (panel round 1 ran it there): pre-existing, not caused by this change.
- Review-panel round 1 restored the `#[cfg(test)] mod tests;` line in `common/src/bare.rs` (the trim had silently disconnected its 2 tests). `common` is at 80 tests with a non-symlinked `TMPDIR`.
- Panel probes: `wt switch`, `wt list`, `wt remove` all work on a `.bare` fixture. Defaults differ (see Behavior differences).
- Real bare containers for end-to-end checks: `scottidler/github-actions`, `scottidler/ralph-wiggum-loop`, `scottidler/loopr`, `nvidia/skillspector`, `yorkeccak/drata-cli`, `qdrant/qdrant`, `okta/okta-cli-client`, `leonxlnx/taste-skill`, `tatari-tv/throwaway`, `tatari-tv/pr-metrics`. (`second-brain` and `marquee` are not bare.)
- Not run: `bump --gates` on `git-tools`.

## Rollout

- Order: `dotfiles` first, then `git-tools`. The manifest builds each crate from `<repo>/<crate>`, so the new `git-tools` with the old manifest fails on the missing `worktree/` dir; the new manifest with the old `git-tools` is harmless. `claude` is independent.
- Run `cargo uninstall worktree` on every other machine (lappy) after the manifest lands.
- `wt` source: crates.io (`worktrunk` in `manifest.yml`). This machine currently runs a local-clone build, `v0.81.0-103-gc60d061cc`.
- `git-tools` release carries the `clone` help-text change; `clone` is the only binary affected.

## Behavior differences from the old CLI (panel round 1)

- **Placement in a `.bare` container.** With no config, `wt switch --create <b>` puts the worktree at `<container>/.bare.<b>`, not `<container>/<b>`. Non-interactive (every Claude Bash call) it only warns. No `~/.config/worktrunk/config.toml` exists here and none ships in dotfiles. A global bare-layout `worktree-path` template would misplace flat-repo worktrees, so set it per project.
- **Branch names.** The old CLI slugified (`Feature/Auth` -> `feature-auth`). `wt` creates the name as typed and rejects names with spaces. `branch-name-guard.sh` denies `git switch -c Feature/Auth` but allows `wt switch --create Feature/Auth`; the guard does not cover `wt`.
- **Branch deletion.** `wt remove` deletes the branch ref by default. The old `--prune` kept refs.

## Open questions

- Decide the three differences above: a per-project `worktree-path` for the 10 containers, extend `branch-name-guard.sh` to `wt switch --create`, and the `wt remove` branch default.
- `common::config::default_branch()` and the `default-branch` config key have no non-test caller now. Remove or keep?
- Losing `init`/`migrate`/`flatten`: panel says acceptable; `clone` was already flat-only at v0.4.2.
- `bare.rs` could move into `repo/` since one function remains. Not done.

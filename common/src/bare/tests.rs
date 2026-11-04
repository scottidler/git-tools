use super::*;
use std::fs;
use std::path::Path;
use tempfile::TempDir;

fn git_run(dir: &Path, args: &[&str]) {
    let out = git::output(args, Some(dir), None).unwrap();
    assert!(
        out.status.success(),
        "git {:?} failed in {}: {}",
        args,
        dir.display(),
        out.stderr
    );
}

/// Build a real bare container at `<root>/repo` from a local source repo that
/// has `main` plus a slashed remote branch `feature/auth`. Returns the
/// container path. No network - `git clone --bare` from a local source.
fn make_container(root: &Path) -> PathBuf {
    let src = root.join("src");
    fs::create_dir_all(&src).unwrap();
    git_run(&src, &["init", "-b", "main"]);
    fs::write(src.join("README.md"), "hello").unwrap();
    git_run(&src, &["add", "."]);
    git_run(
        &src,
        &["-c", "user.email=t@e.com", "-c", "user.name=t", "commit", "-m", "init"],
    );
    // A colleague's slashed branch we must not rename.
    git_run(&src, &["branch", "feature/auth"]);

    let container = root.join("repo");
    fs::create_dir_all(&container).unwrap();
    let bare = container.join(".bare");
    git_run(
        root,
        &["clone", "--bare", src.to_str().unwrap(), bare.to_str().unwrap()],
    );
    fs::write(container.join(".git"), "gitdir: ./.bare\n").unwrap();
    git_run(
        &container,
        &["config", "remote.origin.fetch", "+refs/heads/*:refs/remotes/origin/*"],
    );
    git_run(&container, &["fetch", "origin"]);
    container
}

#[test]
fn test_resolve_worktrees_bare_entry_only() {
    let tmp = TempDir::new().unwrap();
    let container = make_container(tmp.path());

    // No worktree has been added yet: the only row is the bare entry itself.
    let rows = resolve_worktrees(&container).unwrap();
    assert_eq!(rows.len(), 1);
    assert!(rows[0].bare);
    assert_eq!(rows[0].branch, None);
    assert_eq!(rows[0].head, None, "the bare entry carries no HEAD line");
    assert!(!rows[0].locked);
}

#[test]
fn test_resolve_worktrees_reads_branch_detached_and_locked() {
    let tmp = TempDir::new().unwrap();
    let container = make_container(tmp.path());

    git_run(&container, &["worktree", "add", "main", "main"]);
    git_run(&container, &["worktree", "add", "--detach", "detached"]);
    git_run(&container, &["worktree", "lock", "detached", "--reason", "testing"]);

    let rows = resolve_worktrees(&container).unwrap();
    assert_eq!(rows.len(), 3, "bare entry + main + detached");

    let bare = rows.iter().find(|r| r.bare).expect("bare row present");
    assert_eq!(bare.path, container.join(".bare"));

    let main = rows
        .iter()
        .find(|r| r.branch.as_deref() == Some("main"))
        .expect("main worktree present");
    assert_eq!(main.path, container.join("main"));
    assert!(main.head.is_some(), "checked-out worktree carries a HEAD sha");
    assert!(!main.locked);

    let detached = rows
        .iter()
        .find(|r| !r.bare && r.branch.is_none())
        .expect("detached worktree present");
    assert_eq!(detached.path, container.join("detached"));
    assert!(detached.head.is_some(), "detached worktree still carries a HEAD sha");
    assert!(detached.locked, "the `locked <reason>` line must set locked");
}


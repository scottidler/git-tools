#!/usr/bin/env zsh
# Tests for the `clone` shell-function wrapper emitted by the binary itself via
# `clone shell-init zsh`.
#
# There is no static shell-functions.sh: the binary is the single source of
# truth for its wrapper. This test `eval`s the emitted functions
# (exactly as `.zshrc` does) and exercises the wrapper contract that keeps a
# failed clone from silently `cd`-ing you to $HOME (the bug fixed in v0.2.5):
#
#   * the binary prints the destination path to stdout, errors to stderr,
#     and exits non-zero on failure;
#   * the function captures stdout, bails on a non-zero exit BEFORE any `cd`,
#     and guards against empty / non-directory output.
#
# The emitted body uses `command clone`, which resolves the on-PATH binary at
# call time. We exploit that here: a stub `clone` placed first on PATH is what
# `command clone` resolves to, so the contract is driven without the real
# binary or network.

emulate -L zsh

SCRIPT_DIR=${0:A:h}
REPO_ROOT=${SCRIPT_DIR:h}

# Locate the built binaries the same way the workspace builds them: prefer a
# release build, fall back to debug. The CI `test`/`check` tasks compile the
# workspace before `shell-test` runs, so target/debug exists.
find_bin() {
    local name=$1
    local rel=$REPO_ROOT/target/release/$name
    local dbg=$REPO_ROOT/target/debug/$name
    if [[ -x "$rel" ]]; then
        print -r -- "$rel"
    elif [[ -x "$dbg" ]]; then
        print -r -- "$dbg"
    else
        print -u2 -- "FATAL - could not find a built '$name' binary under target/{release,debug}"
        print -u2 -- "         run 'cargo build -p clone' first"
        exit 1
    fi
}

CLONE_BIN=$(find_bin clone)

fails=0
check() {
    local desc=$1 expected=$2 actual=$3
    if [[ "$actual" == "$expected" ]]; then
        print -- "ok   - $desc"
    else
        print -u2 -- "FAIL - $desc"
        print -u2 -- "         expected: $expected"
        print -u2 -- "         actual:   $actual"
        (( fails++ ))
    fi
}

# --- sandbox -----------------------------------------------------------------
root=$(mktemp -d); root=${root:A}
cleanup() {
    builtin cd /
    command -v rkvr >/dev/null 2>&1 && rkvr rmrf "$root" >/dev/null 2>&1
}
trap cleanup EXIT

# Stub `clone` on PATH whose behavior we drive per-test via env vars:
#   STUB_OUT  - what it prints to stdout (the "destination path")
#   STUB_RC   - the exit code it returns
#   STUB_ARGV_FILE - if set, records argc on line 1 then one arg per line, so a
#                    test can prove the wrapper forwards args without re-splitting
#                    (the eval word-split bug: `clone "New Feature"` must
#                    arrive as ONE arg).
# The emitted function calls `command clone`, which resolves
# this stub because $stubbin is first on PATH.
stubbin=$root/stubbin
mkdir -p "$stubbin"
write_stub() {
    cat > "$stubbin/$1" <<'STUB'
#!/usr/bin/env zsh
if [[ -n "$STUB_ARGV_FILE" ]]; then
    print -r -- "$#" > "$STUB_ARGV_FILE"
    for a in "$@"; do print -r -- "$a" >> "$STUB_ARGV_FILE"; done
fi
[[ -n "$STUB_OUT" ]] && print -r -- "$STUB_OUT"
exit ${STUB_RC:-0}
STUB
    chmod +x "$stubbin/$1"
}
write_stub clone
export PATH=$stubbin:$PATH

dest=$root/repos/org/repo/main
mkdir -p "$dest"
home=$root/home          # a stand-in $HOME to prove we never land here on failure
mkdir -p "$home"

# --- define the wrapper from the EMITTED script (exactly as .zshrc does) ----
eval "$("$CLONE_BIN" shell-init zsh)"

# Sanity: the emitted body (not some stale static file) is what we loaded.
# The body invokes the on-PATH binary via `command clone` (no `$CLONE` env var
# snapshot, which is what the retired static file used).
functions clone | grep -q 'command clone'; check "clone() body uses 'command clone'"       "0" "$?"
functions clone | grep -q '\$CLONE'; check "clone() body drops the \$CLONE snapshot"        "1" "$?"

# --- clone() scenarios -------------------------------------------------------

# Success: binary prints a real dir, exits 0 -> wrapper cd's into it.
builtin cd "$home"
STUB_OUT=$dest STUB_RC=0 clone org/repo
check "clone success -> cd into the printed destination" "$dest" "$PWD"

# Failure: binary exits non-zero -> wrapper bails BEFORE cd, stays put, non-zero.
builtin cd "$home"
STUB_OUT="$dest" STUB_RC=1 clone org/repo 2>/dev/null
rc=$?
check "clone non-zero -> wrapper returns non-zero" "1" "$rc"
check "clone non-zero -> did NOT cd (stayed put)"  "$home" "$PWD"

# Empty stdout (even with rc 0) -> guarded, no cd, non-zero.
builtin cd "$home"
STUB_OUT="" STUB_RC=0 clone org/repo 2>/dev/null
rc=$?
check "clone empty stdout -> wrapper returns non-zero" "1" "$rc"
check "clone empty stdout -> did NOT cd (stayed put)"  "$home" "$PWD"

# Non-directory stdout -> guarded, no cd, non-zero.
builtin cd "$home"
STUB_OUT="$root/does/not/exist" STUB_RC=0 clone org/repo 2>/dev/null
rc=$?
check "clone non-dir stdout -> wrapper returns non-zero" "1" "$rc"
check "clone non-dir stdout -> did NOT cd (stayed put)"  "$home" "$PWD"

# Help/version pass straight through (no path capture, no cd attempt).
builtin cd "$home"
STUB_OUT="ignored" STUB_RC=0 clone --help >/dev/null 2>&1
check "clone --help passes through -> no cd" "$home" "$PWD"

# `clone shell-init` passes straight through too (must NOT be captured + cd'd).
builtin cd "$home"
STUB_OUT="ignored" STUB_RC=0 clone shell-init zsh >/dev/null 2>&1
check "clone shell-init passes through -> no cd" "$home" "$PWD"

# Same class for clone: a trailing `--help` after a spec must pass through.
builtin cd "$home"
STUB_OUT=$dest STUB_RC=0 clone org/repo --help >/dev/null 2>&1
check "clone <spec> --help -> passthrough, no cd" "$home" "$PWD"

# --- result ------------------------------------------------------------------
if (( fails )); then
    print -u2 -- "\n$fails test(s) failed"
    exit 1
fi
print -- "\nall shell-functions tests passed"

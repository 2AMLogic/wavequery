#!/usr/bin/env bash
# Self-test for scripts/check-licence-boundary.sh, the licence-boundary gate.
#
# The gate runs against a throwaway git repository shaped like this one, and
# against synthetic changed-path lists, and every outcome is asserted:
#
#   notices      a planted copyleft licence header fails the scan, including
#                the canonical FSF wording that never uses the abbreviation;
#                the documented mentions, the gate's own scripts and the
#                vendored toolkit trees pass.
#   spec-route   a change that touches docs/specs/ together with anything but
#                docs/sources.md fails; every other change passes.
#
# CI runs this script (.github/workflows/ci.yml). Run it from any directory.
set -euo pipefail

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
GATE="$HERE/check-licence-boundary.sh"
GATE_NAME="$(basename "$GATE")"
SELF_NAME="$(basename "${BASH_SOURCE[0]}")"
[[ -x "$GATE" ]] || { echo "missing or not executable: $GATE" >&2; exit 2; }

FIXTURE="$(mktemp -d)"
trap 'rm -rf "$FIXTURE"' EXIT
REPO="$FIXTURE/repo"

# The fixture commits under a fixed identity and ignores the host's git
# configuration, so a global sign-off or hook setting cannot alter the result.
export GIT_AUTHOR_NAME=self-test GIT_AUTHOR_EMAIL=self-test@example.invalid
export GIT_COMMITTER_NAME=self-test GIT_COMMITTER_EMAIL=self-test@example.invalid
export GIT_CONFIG_NOSYSTEM=1 GIT_CONFIG_GLOBAL=/dev/null

passed=0
failed=0

# track <path> <content>: write a fixture file and stage it.
track() {
  mkdir -p "$REPO/$(dirname "$1")"
  printf '%s\n' "$2" > "$REPO/$1"
  git -C "$REPO" add -- "$1"
}

# git_in_fixture <git args...>
git_in_fixture() { git -C "$REPO" "$@"; }

# run_gate <gate args...>: runs the real gate from inside the fixture.
run_gate() (cd "$REPO" && "$GATE" "$@")

# assert_result <expected-exit> <name> <output must mention, or ''> <exit> <output>
assert_result() {
  local want="$1" name="$2" mention="$3" got="$4" output="$5"
  if [[ "$got" -ne "$want" ]]; then
    echo "FAIL $name: expected exit $want, got $got" >&2
    printf '%s\n' "$output" | sed 's/^/    | /' >&2
    failed=$((failed + 1))
    return 0
  fi
  if [[ -n "$mention" && "$output" != *"$mention"* ]]; then
    echo "FAIL $name: exit $want as expected, but the output does not mention '$mention'" >&2
    printf '%s\n' "$output" | sed 's/^/    | /' >&2
    failed=$((failed + 1))
    return 0
  fi
  passed=$((passed + 1))
  echo "ok   $name"
}

# expect_status <expected-exit> <name> <output must mention, or ''> <gate args...>
expect_status() {
  local want="$1" name="$2" mention="$3"
  shift 3
  local got=0 output
  output="$(run_gate "$@" 2>&1)" || got=$?
  assert_result "$want" "$name" "$mention" "$got" "$output"
}

# expect_route <expected-exit> <name> <changed path>...: feeds the paths to
# the spec-route check the way `git diff --name-only` prints them.
expect_route() {
  local want="$1" name="$2"
  shift 2
  local got=0 output
  output="$(printf '%s\n' "$@" | run_gate spec-route --paths-from - 2>&1)" || got=$?
  assert_result "$want" "$name" '' "$got" "$output"
}

# commit_files <message> <path>...: stages the named paths and commits them.
commit_files() {
  local message="$1"
  shift
  git_in_fixture add -A -- "$@"
  git_in_fixture commit -q -m "$message"
}

# discard <path>...: removes a staged file from the index and the work tree.
discard() { git_in_fixture rm -q -f -- "$@"; }

make_fixture() {
  mkdir -p "$REPO"
  git_in_fixture init -q -b main

  # The two rule statements: allowed to name the licence.
  track CONTRIBUTING.md '| GTKWave (vcd2fst, fst2vcd, libfst) | GPL-2.0+ | Run as external black-box programs only |'
  track CLAUDE.md '- Never copy code from GTKWave (libfst, GPL-2.0+).'

  # The spec route: each specification records its source's licence, and
  # docs/sources.md lists the source. Allowed for the same reason.
  track docs/specs/README.md 'Licence:   <licence of the source>'
  track docs/specs/fst.md 'Licence:   GPL-2.0+'
  track docs/sources.md '| GTKWave | v3.3.100 | GPL-2.0+ | docs/specs/fst.md |'

  # Ordinary content: nothing copyleft may appear here.
  track README.md '# fixture'
  track Cargo.toml '[workspace]'
  track wavequery/src/lib.rs '//! fixture crate'
  track docs/notes.md '# notes'

  # Vendored toolkit trees: installed, never written here.
  local tree
  for tree in .loom .claude .codex .agents; do
    track "$tree/vendored.md" 'installed by the tooling; its own docs say GPL-2.0+'
  done

  # The gate and this self-test at the paths the gate expects them at.
  mkdir -p "$REPO/scripts"
  install -m 0755 "$GATE" "$REPO/scripts/$GATE_NAME"
  install -m 0755 "$HERE/$SELF_NAME" "$REPO/scripts/$SELF_NAME"
  git_in_fixture add -A
  git_in_fixture commit -q -m fixture
}

test_notices() {
  local clean='//! fixture crate'
  local header tree file

  expect_status 0 'notices: documented mentions, gate scripts and vendored trees pass' '' notices

  for header in \
    '// SPDX-License-Identifier: GPL-2.0-or-later' \
    '// SPDX-License-Identifier: AGPL-3.0-only' \
    '// SPDX-License-Identifier: LGPL-2.1-only' \
    '// SPDX-License-Identifier: lgpl-2.1' \
    '// it under the terms of the GNU General Public License as published by' \
    '// GNU LESSER GENERAL PUBLIC LICENSE, Version 2.1'; do
    track wavequery/src/lib.rs "$clean
$header"
    expect_status 1 "notices: a planted header fails: $header" 'wavequery/src/lib.rs' notices
  done
  track wavequery/src/lib.rs "$clean"

  track wavequery/tests/oracle.rs '// SPDX-License-Identifier: GPL-3.0'
  expect_status 1 'notices: a planted header in a test file fails' 'wavequery/tests/oracle.rs' notices
  discard wavequery/tests/oracle.rs

  track docs/formats.md 'The FST format is documented under GPL-2.0+.'
  expect_status 1 'notices: a mention in a document outside the allow-list fails' 'docs/formats.md' notices
  discard docs/formats.md

  # An untracked file is not part of the repository; once staged, it is.
  printf '%s\n' '// SPDX-License-Identifier: GPL-2.0' > "$REPO/wavequery/src/scratch.rs"
  expect_status 0 'notices: an untracked file is not scanned' '' notices
  git_in_fixture add -- wavequery/src/scratch.rs
  expect_status 1 'notices: the same file fails once tracked' 'wavequery/src/scratch.rs' notices
  discard wavequery/src/scratch.rs

  for tree in .loom .claude .codex .agents; do
    file="$tree/planted.md"
    track "$file" '// SPDX-License-Identifier: GPL-2.0'
    expect_status 0 "notices: a planted header under $tree/ is ignored" '' notices
    discard "$file"
  done

  expect_status 0 'notices: the fixture is clean again' '' notices
  if [[ -n "$(git_in_fixture status --porcelain)" ]]; then
    echo 'FAIL notices: the fixture was left with uncommitted changes' >&2
    git_in_fixture status --porcelain >&2
    failed=$((failed + 1))
  fi
}

test_spec_route_paths() {
  expect_route 0 'spec-route: a specification with its provenance row passes' \
    docs/specs/foo.md docs/sources.md
  expect_route 1 'spec-route: a specification with source fails' \
    docs/specs/foo.md wavequery/src/lib.rs
  expect_route 1 'spec-route: the provenance row does not cover a third path' \
    docs/specs/foo.md docs/sources.md scripts/other.sh
  expect_route 1 'spec-route: a specification with a workflow change fails' \
    .github/workflows/ci.yml docs/specs/foo.md
  expect_route 1 'spec-route: a specification with a vendored-tree change fails' \
    docs/specs/foo.md .loom/README.md
  expect_route 0 'spec-route: several specifications and the provenance row pass' \
    docs/specs/a.md docs/specs/README.md docs/specs/deep/b.md docs/sources.md
  expect_route 0 'spec-route: a change with no specification is unaffected' \
    wavequery/src/lib.rs Cargo.toml .github/workflows/ci.yml
  expect_route 0 'spec-route: the provenance row alone passes' \
    docs/sources.md
  expect_route 0 'spec-route: look-alike paths are not specifications' \
    docs/specs.md docs/specs-archive/old.md
  expect_route 0 'spec-route: an empty change passes'
  expect_route 0 'spec-route: blank lines are ignored' \
    '' docs/specs/foo.md ''
}

test_spec_route_git() {
  expect_status 0 'spec-route: the base equal to HEAD passes' '' spec-route --base main

  git_in_fixture checkout -q -b feature
  track docs/specs/new.md 'Licence:   GPL-2.0+'
  track wavequery/src/lib.rs '//! fixture crate
//! changed alongside the specification'
  commit_files 'specification and code' docs/specs/new.md wavequery/src/lib.rs
  expect_status 1 'spec-route: a commit mixing both fails against its base' 'wavequery/src/lib.rs' \
    spec-route --base main

  git_in_fixture reset -q --hard main
  track docs/specs/new.md 'Licence:   GPL-2.0+'
  track docs/sources.md '| GTKWave | v3.3.100 | GPL-2.0+ | docs/specs/fst.md, docs/specs/new.md |'
  commit_files 'specification and provenance' docs/specs/new.md docs/sources.md
  expect_status 0 'spec-route: a commit with the provenance row passes against its base' '' \
    spec-route --base main

  # Rename detection would list only the destination; the path the file
  # left is outside docs/specs/, so the change still fails.
  git_in_fixture reset -q --hard main
  git_in_fixture mv README.md docs/specs/readme.md
  git_in_fixture commit -q -m 'rename into docs/specs'
  expect_status 1 'spec-route: a rename into docs/specs/ still names the path it left' 'README.md' \
    spec-route --base main

  # The base moving on does not make its own commits part of the change.
  git_in_fixture reset -q --hard main
  git_in_fixture checkout -q -b other main
  track docs/notes.md '# notes, expanded on the base'
  commit_files 'unrelated change on the base' docs/notes.md
  git_in_fixture checkout -q main
  git_in_fixture merge -q --no-ff -m 'advance base' other
  git_in_fixture checkout -q feature
  track docs/specs/new.md 'Licence:   GPL-2.0+'
  track docs/sources.md '| GTKWave | v3.3.100 | GPL-2.0+ | docs/specs/fst.md, docs/specs/new.md |'
  commit_files 'specification and provenance, after the base moved' docs/specs/new.md docs/sources.md
  expect_status 0 'spec-route: commits already on the base are not part of the change' '' \
    spec-route --base main

  track wavequery/src/lib.rs '//! fixture crate
//! changed alongside the specification'
  commit_files 'and code' wavequery/src/lib.rs
  expect_status 1 'spec-route: the same change fails once it also touches code' 'wavequery/src/lib.rs' \
    spec-route --base main
}

test_usage() {
  expect_status 2 'usage: no subcommand' ''
  expect_status 2 'usage: an unknown subcommand' 'unknown' everything
  expect_status 2 'usage: notices takes no arguments' 'usage' notices --base main
  expect_status 2 'usage: --base without a value' '--base' spec-route --base
  expect_status 2 'usage: neither --base nor --paths-from' 'usage' spec-route
  expect_status 2 'usage: an unknown option' 'unknown option' spec-route --head main
  expect_status 2 'spec-route: an unresolved base ref is an error' 'no-such-ref' spec-route --base no-such-ref
  expect_status 2 'spec-route: an unreadable path list is an error' 'no-such-list' spec-route --paths-from no-such-list
}

make_fixture
test_notices
test_spec_route_paths
test_spec_route_git
test_usage

echo "$passed passed, $failed failed"
[[ "$failed" -eq 0 ]]

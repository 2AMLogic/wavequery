#!/usr/bin/env bash
# Licence-boundary gate: the rules in CONTRIBUTING.md that a diff can check,
# as one script that CI and a local checkout run the same way.
#
#   notices      Copyleft notice scan. Fails when a tracked file outside the
#                documented allow-list carries GPL, AGPL or LGPL licence
#                notice text (CONTRIBUTING.md, "The one hard rule").
#   spec-route   Spec-route pull request isolation. Fails when a change
#                touches docs/specs/ and also any path other than
#                docs/sources.md (CONTRIBUTING.md, "The spec route for
#                copyleft sources", step 2).
#
# Usage, from anywhere inside the repository:
#   scripts/check-licence-boundary.sh notices
#   scripts/check-licence-boundary.sh spec-route --base <git-ref>
#   scripts/check-licence-boundary.sh spec-route --paths-from <file|->
#
# --base diffs the merge base of <git-ref> and HEAD, which is the change a
# pull request carries. --paths-from reads the changed paths instead, one per
# line, as `git diff --name-only` prints them.
#
# Both checks ignore the vendored toolkit trees (.loom, .claude, .codex and
# .agents): the tooling installs them, nobody writes them here.
#
# Exit status: 0 the check passed, 1 it failed, 2 usage or environment error.
# scripts/test-check-licence-boundary.sh asserts every outcome.
set -euo pipefail

PROG=licence-boundary

# Installed by the tooling rather than written here.
VENDORED_TREES=(.loom .claude .codex .agents)

# Where a copyleft licence may be named. CONTRIBUTING.md and CLAUDE.md state
# the rule. The spec route requires every specification to record its
# source's licence (docs/specs/README.md) and docs/sources.md to list the
# source, so those records are documentation of the boundary as well.
DOCUMENTED_MENTIONS=(CONTRIBUTING.md CLAUDE.md docs/specs docs/sources.md)

# The gate and its self-test cannot avoid naming what they search for.
GATE_SCRIPTS=(scripts/check-licence-boundary.sh scripts/test-check-licence-boundary.sh)

# Case-insensitive. "gpl" alone also covers AGPL, LGPL, GPL-2.0+ and GPLv2;
# the canonical FSF header spells the licence out without the abbreviation,
# hence the second alternative.
NOTICE_PATTERN='gpl|general public license'

SPEC_DIR=docs/specs
SOURCES_FILE=docs/sources.md

usage() {
  cat >&2 <<'EOF'
usage: scripts/check-licence-boundary.sh notices
       scripts/check-licence-boundary.sh spec-route --base <git-ref>
       scripts/check-licence-boundary.sh spec-route --paths-from <file|->

  notices      fail if a tracked file carries copyleft licence notice text
  spec-route   fail if a change touches docs/specs/ and anything but docs/sources.md
EOF
}

usage_error() {
  echo "$PROG: $*" >&2
  usage
  exit 2
}

check_notices() {
  local excludes=() path hits rc=0

  for path in "${VENDORED_TREES[@]}" "${DOCUMENTED_MENTIONS[@]}" "${GATE_SCRIPTS[@]}"; do
    excludes+=(":(exclude)$path")
  done
  # Status 1 means no match; anything above 1 is an error.
  hits="$(git grep -I -n -i -E "$NOTICE_PATTERN" -- . "${excludes[@]}")" || rc=$?
  case "$rc" in
    1)
      echo "$PROG: notices: ok"
      ;;
    0)
      {
        echo "$PROG: notices: FAIL: copyleft licence notice text in tracked files"
        echo
        printf '%s\n' "$hits"
        echo
        echo 'CONTRIBUTING.md ("The one hard rule: written from scratch, and MIT-clean"):'
        echo "  wavequery is MIT and written from scratch. Code or text under the GPL, AGPL or"
        echo '  LGPL does not enter this repository; a copyleft source is read only through'
        echo '  the spec route (docs/specs/, docs/sources.md).'
        echo
        echo 'May name a copyleft licence: CONTRIBUTING.md, CLAUDE.md, docs/specs/, docs/sources.md.'
      } >&2
      return 1
      ;;
    *)
      echo "$PROG: git grep exited $rc" >&2
      exit 2
      ;;
  esac
}

is_spec() {
  case "$1" in
    "$SPEC_DIR" | "$SPEC_DIR"/*) return 0 ;;
  esac
  return 1
}

# check_spec_route <changed paths, one per line>
check_spec_route() {
  local changed="$1" specs=() outside=() path

  while IFS= read -r path; do
    path="${path%$'\r'}"
    [[ -n "$path" ]] || continue
    if is_spec "$path"; then
      specs+=("$path")
    elif [[ "$path" != "$SOURCES_FILE" ]]; then
      outside+=("$path")
    fi
  done <<< "$changed"

  if [[ "${#specs[@]}" -eq 0 ]]; then
    echo "$PROG: spec-route: ok (no specification file changed)"
    return 0
  fi
  if [[ "${#outside[@]}" -eq 0 ]]; then
    echo "$PROG: spec-route: ok (${#specs[@]} specification file(s) changed, nothing else)"
    return 0
  fi

  {
    echo "$PROG: spec-route: FAIL: this change touches docs/specs/ and also other paths"
    echo
    echo 'Specification files changed:'
    printf '  %s\n' "${specs[@]}"
    echo
    echo 'Changed outside docs/specs/, and not docs/sources.md:'
    printf '  %s\n' "${outside[@]}"
    echo
    echo 'CONTRIBUTING.md ("The spec route for copyleft sources", step 2): the session that'
    echo 'reads a copyleft source writes only docs/specs/ and docs/sources.md, so a pull request'
    echo 'carrying a specification changes nothing else. Split the change: the specification and'
    echo 'its docs/sources.md row in one pull request, everything else in another.'
  } >&2
  return 1
}

# changed_paths_since <git-ref>: the paths a merge-base diff of <git-ref> and
# HEAD names. Renames count as two paths, so a file moved into docs/specs/
# still names where it came from.
changed_paths_since() {
  local base="$1" merge_base
  git rev-parse --verify --quiet "$base^{commit}" >/dev/null ||
    usage_error "cannot resolve base ref '$base'"
  merge_base="$(git merge-base "$base" HEAD)" ||
    usage_error "no merge base between '$base' and HEAD"
  git -c core.quotePath=false diff --name-only --no-renames "$merge_base" HEAD
}

main() {
  local check base='' paths_from='' changed

  [[ $# -ge 1 ]] || usage_error 'a check is required'
  check="$1"
  shift

  case "$check" in
    -h | --help)
      usage
      exit 0
      ;;
    notices)
      [[ $# -eq 0 ]] || usage_error 'notices takes no arguments'
      ;;
    spec-route)
      while [[ $# -gt 0 ]]; do
        case "$1" in
          --base)
            [[ $# -ge 2 ]] || usage_error 'option --base needs a git ref'
            base="$2"
            shift 2
            ;;
          --paths-from)
            [[ $# -ge 2 ]] || usage_error 'option --paths-from needs a file path, or - for stdin'
            paths_from="$2"
            shift 2
            ;;
          *)
            usage_error "unknown option '$1'"
            ;;
        esac
      done
      if [[ -n "$base" && -n "$paths_from" ]]; then
        usage_error 'give either --base or --paths-from, not both'
      fi
      if [[ -z "$base" && -z "$paths_from" ]]; then
        usage_error 'spec-route needs --base <git-ref> or --paths-from <file|->'
      fi
      ;;
    *)
      usage_error "unknown check '$check'"
      ;;
  esac

  cd "$(git rev-parse --show-toplevel 2>/dev/null)" || usage_error 'not inside a git work tree'

  case "$check" in
    notices)
      check_notices || exit 1
      ;;
    spec-route)
      if [[ -n "$base" ]]; then
        changed="$(changed_paths_since "$base")"
      elif [[ "$paths_from" == - ]]; then
        changed="$(cat)"
      else
        changed="$(cat -- "$paths_from" 2>/dev/null)" ||
          usage_error "cannot read path list '$paths_from'"
      fi
      check_spec_route "$changed" || exit 1
      ;;
  esac
}

main "$@"

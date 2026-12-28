#!/usr/bin/env bash
# Test the committed copy install in a disposable clone. Optionally pass a
# checkout of the installed Repo Skills tag to repeat after its installer runs.
set -euo pipefail

root=$(git -C "$(dirname "$0")" rev-parse --show-toplevel)
scratch=$(mktemp -d)
trap 'rm -rf -- "$scratch"' EXIT
git clone --quiet --no-hardlinks "$root" "$scratch/consumer"
consumer=$scratch/consumer

verify_handoff() (
    cd "$consumer"
    # Run the same blocking preflight that /repo-handoff uses on Antigravity.
    awk '/^```bash$/ { block=1; next } block && /^```$/ { exit } block { print }' \
        .agents/skills/repo/references/handoff-runtimes.md >"$scratch/preflight.sh"
    test -s "$scratch/preflight.sh"
    bash "$scratch/preflight.sh"
    git check-ignore -q -- .claude/handoff.md

    local hook note payload
    hook=$(jq -er '.["repo-skills-handoff"].SessionStart | select(length == 1) | .[0].command' .agents/hooks.json)
    note=.claude/handoff.md
    payload=$(jq -nc --arg cwd "$consumer/scripts" '{hookEventName:"SessionStart",cwd:$cwd}')

    expect_response() {
        local response
        response=$(cd .agents && LOOM_ROLE="${3:-}" "$hook" <<<"$payload")
        if ! jq -es --argjson expected "$2" '. == [$expected]' <<<"$response" >/dev/null; then
            echo "Unexpected SessionStart response for $1" >&2
            exit 1
        fi
    }

    expect_response 'missing note' '{}'
    echo 'Next session notes' >"$note"
    expect_response 'local note' '{"injectSteps":[{"systemMessage":{"systemMessage":"A local handoff note is available at .claude/handoff.md."}}]}'
    expect_response 'role session' '{}' judge
    git add -f -- "$note"
    expect_response 'tracked note' '{}'
    git rm --quiet --cached -- "$note"
    echo '!/.claude/handoff.md' >>.gitignore
    expect_response 'unignored note' '{}'
    git restore -- .gitignore

    mv "$note" "$scratch/note"
    ln -s "$scratch/note" "$note"
    expect_response 'symlinked note' '{}'
    unlink "$note"
    mv "$scratch/note" "$note"
    mv .claude "$scratch/claude-dir"
    ln -s "$scratch/claude-dir" .claude
    expect_response 'symlinked parent' '{}'
    unlink .claude
    mv "$scratch/claude-dir" .claude
    unlink "$note"
)

verify_handoff
echo 'Fresh checkout passed'
if [[ $# -eq 1 ]]; then
    tag=$(jq -er .tag "$consumer/.claude/skills/repo/install-metadata.json")
    test "$(git -C "$1" rev-parse HEAD)" = "$(git -C "$1" rev-parse "$tag^{commit}")"
    "$1/install.sh" -y "$consumer"
    git -C "$consumer" diff --exit-code HEAD
    verify_handoff
    echo 'Same-version reinstall passed'
fi

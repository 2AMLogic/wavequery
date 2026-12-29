#!/usr/bin/env bash
# guard-agy-bridge.sh - Antigravity CLI (agy) protocol adapter for Repo Skills
# hooks (2AMLogic/repo#1143).
#
# Adapts PreToolUse to the sibling destructive-command guard. On SessionStart,
# announces the presence of a local handoff note without opening it.
#
# A run_command the guard cannot judge is denied: missing jq, a missing or
# non-executable guard, a failed guard run, or a guard answer that is not a
# decision. Everything else (other events and tools, malformed inputs, and any
# SessionStart problem) emits `{}`. Every path exits 0: agy needs a successful
# command to carry a denial.

set -uo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd 2>/dev/null || echo ".")"

INPUT="$(cat 2>/dev/null)" || INPUT=""

# deny_unguarded <fixed text> - the text is interpolated into JSON unescaped,
# because this must work without jq. Never pass it payload or guard output.
deny_unguarded() {
  printf '{"decision":"deny","reason":"BLOCKED: Repo Skills could not check this command: %s. Re-run the Repo Skills installer."}\n' "$1"
  exit 0
}

if ! command -v jq >/dev/null 2>&1; then
  if [[ "$INPUT" =~ \"name\"[[:space:]]*:[[:space:]]*\"run_command\" ]]; then
    deny_unguarded "jq is not on PATH (install jq first)"
  fi
  printf '{}\n'
  exit 0
fi

EVENT="$(printf '%s' "$INPUT" | jq -r '.hookEventName // .hook_event_name // empty' 2>/dev/null)" || EVENT=""
CWD="$(printf '%s' "$INPUT" | jq -r '.cwd // empty' 2>/dev/null)" || CWD=""
TOOL_NAME="$(printf '%s' "$INPUT" | jq -r '.toolCall.name // .tool_call.name // empty' 2>/dev/null)" || TOOL_NAME=""

if [[ "$EVENT" == "SessionStart" ]]; then
  # git check-ignore excludes tracked paths by default, even if a rule matches.
  if [[ -z "${LOOM_ROLE:-}" && "$CWD" == /* ]] &&
     root="$(git -C "$CWD" rev-parse --show-toplevel 2>/dev/null)" &&
     [[ ! -L "$root/.claude" && ! -L "$root/.claude/handoff.md" &&
        -f "$root/.claude/handoff.md" && -r "$root/.claude/handoff.md" ]] &&
     git -C "$root" check-ignore -q -- .claude/handoff.md 2>/dev/null; then
    jq -cn '{injectSteps:[{systemMessage:{systemMessage:"A local handoff note is available at .claude/handoff.md."}}]}'
  else
    printf '{}\n'
  fi
  exit 0
fi

if [[ "$EVENT" == "PreToolUse" ]] || [[ -z "$EVENT" && -n "$TOOL_NAME" ]]; then
  if [[ "$TOOL_NAME" != "run_command" ]]; then
    printf '{}\n'
    exit 0
  fi
  CMD="$(printf '%s' "$INPUT" | jq -rs '
    select(length == 1) | .[0] |
    (.toolCall.args.CommandLine // .tool_call.args.CommandLine) | strings
  ' 2>/dev/null)" || CMD=""
  if [[ -z "$CMD" ]]; then
    printf '{}\n'
    exit 0
  fi
  if [[ ! -x "$SCRIPT_DIR/guard-destructive.sh" ]]; then
    deny_unguarded "the destructive-command guard is missing or not executable"
  fi
  if ! GUARD_OUT="$(jq -cn --arg cwd "$CWD" --arg cmd "$CMD" \
    '{cwd:$cwd, hook_event_name:"PreToolUse", tool_name:"Bash", tool_input:{command:$cmd}}' \
    | "$SCRIPT_DIR/guard-destructive.sh" 2>/dev/null)"; then
    deny_unguarded "the destructive-command guard failed"
  fi
  DECISION="$(printf '%s' "$GUARD_OUT" | jq -r '.hookSpecificOutput.permissionDecision // empty' 2>/dev/null)" || DECISION=""
  if [[ "$DECISION" == "deny" || "$DECISION" == "ask" ]]; then
    REASON="$(printf '%s' "$GUARD_OUT" | jq -r '.hookSpecificOutput.permissionDecisionReason // empty' 2>/dev/null)" || REASON=""
    jq -cn --arg d "$DECISION" --arg r "$REASON" '{decision:$d, reason:$r}'
  elif [[ -z "$GUARD_OUT" || "$DECISION" == "allow" ]]; then
    # The Claude guard signals allow with a successful exit and no output.
    printf '{"decision":"allow"}\n'
  else
    deny_unguarded "the destructive-command guard returned an unreadable answer"
  fi
  exit 0
fi

printf '{}\n'
exit 0

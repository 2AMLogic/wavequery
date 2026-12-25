# Work Plan

Backlog snapshot from current GitHub label state, maintained by the Guide role.

The body below is a snapshot of GitHub label state as of the last merged docs-maintenance PR — it may lag live labels until the next one merges. The `_Generated:` stamp at the top of the generated region dates the snapshot; `git log -1 -- WORK_PLAN.md` finds the merge that wrote it.

<!-- Maintained automatically by the Guide triage agent. Manual edits are fine but may be overwritten. -->

<!-- guide:plan-body:start -->
_Generated: 2026-12-25T08:30:47Z (snapshot; compare against live labels)_
## Operator Attention: Merge-Risk-Hold Pileup

Judge-approved PRs under a hold (`loom:blocked` or `loom:operator`) — a human merge decision, or the prerequisite shown, is missing.

_None._

## Very Important

`loom:very-important` (one counts per workspace); every stage takes these first.

_None._

## Important

`loom:important`; taken before unlabelled work.

- **#46**: Add a wq diff verb that compares two VCD files or two rawfiles within tolerances

## Ready

Human-approved issues (`loom:issue`) ready for implementation — excluding held (`loom:blocked`/`loom:operator`/`loom:frozen`), `loom:building`, and issues with an open linked PR (native admission `OPEN_PR`; listed under Issues with Open PRs).

- **#48**: Measure period, frequency, duty cycle and jitter of a digital or analog signal in the library and wq
- **#49**: Move the 10-90 % transition time from the WASM harness into the library and report it from wq
- **#53**: Spell four-state logic digits once, as Logic::name, instead of four copies
- **#64**: Write non-finite numbers with one library type instead of separate copies in assert and wq

## Issues with Open PRs (Not Dispatchable)

`loom:issue` issues an open linked PR already holds — native admission would refuse them (`OPEN_PR`); listed with the PR and its stage, not counted above.

_None._

## In Progress

Issues currently being built (`loom:building`).

- **#46**: Add a wq diff verb that compares two VCD files or two rawfiles within tolerances
- **#47**: Add a wq sample verb that lists signal values at each clock edge of a VCD
- **#56**: Replace the hand-written merge_crossings in the WASM harness with a stable sort
- **#62**: Remove three test-only library methods (Crossings::nth, RawFile::plots_named, RawFile::into_plots) and the placeholder test

## PRs Awaiting Review

PRs waiting on Judge (`loom:review-requested`).

- **#60**: wasm: replace hand-written merge_crossings with a stable sort
- **#63**: wq: add the diff verb
- **#65**: Add wq sample: signal values at each clock edge of a VCD

## Approved (Awaiting Merge)

PRs that passed review (`loom:pr`); unmarked PRs are queued for Champion auto-merge, PRs marked `*(held …)*` are not (the hold decides).

_None._

## Proposed

Issues carrying `loom:curated`.

- **#46**: Add a wq diff verb that compares two VCD files or two rawfiles within tolerances *(curated)*
- **#47**: Add a wq sample verb that lists signal values at each clock edge of a VCD *(curated)*
- **#48**: Measure period, frequency, duty cycle and jitter of a digital or analog signal in the library and wq *(curated)*
- **#49**: Move the 10-90 % transition time from the WASM harness into the library and report it from wq *(curated)*

## Proposed (Architect / Hermit)

- **#58**: Remove Trace::window and count windowEvents from per-signal totals in the WASM harness *(hermit)* *(held)*

## Epics

_None._

## Backlog Balance

| Bucket | Count |
|------|-------|
| Operator merge-risk holds | 0 |
| Very important | 0 |
| Important | 1 |
| Ready (`loom:issue`, net of holds/building/open-linked-PRs) | 4 |
| In Progress (`loom:building`) | 4 |
| Held, no other bucket | 1 |
| PRs awaiting review | 3 |
| Approved PRs awaiting merge | 0 |
| Curated | 4 |
| Architect / Hermit proposals | 1 |
| Active epics | 0 |
<!-- guide:plan-body:end -->

# Working in wavequery

An agent-first MIT Rust CLI and library for querying VCD, FST, and SPICE `.raw`
waveforms. Read [`README.md`](README.md) for the plan and
[`CONTRIBUTING.md`](CONTRIBUTING.md) before writing code.

## Rules for this repo

- **Licence boundary.** Never copy or translate code from GTKWave (`libfst`,
  GPL-2.0+) or any other copyleft waveform tool. GTKWave source may only be
  inspected on a `Spec:` issue by a session that writes behavioural format notes
  under `docs/specs/` and zero Rust code (`CONTRIBUTING.md` §The spec route for
  copyleft sources).
- **Bounded, deterministic JSON output.** Every CLI query verb must support
  deterministic ordering and bounded output (`--limit` / `--max-events` with a
  `truncated: true` marker) so an agent never receives an unbounded multi-MB
  stdout dump by accident.
- **No unmeasured claims.** Throughput or memory claims must name the trace
  shape, size, hardware, and reproducing command.
- **Public repo.** Zero material from private 2AM Logic repositories enters
  code, docs, issues, or commit messages here.
- **Siblings first.** Align trace schemas and differential comparison helpers
  with `iapyx`, `capsaicin`, and `saleae-tools`.

## Direction

Where this project is going, and what is next, is in [`ROADMAP.md`](ROADMAP.md).
Read it before proposing or planning work. `WORK_PLAN.md` is a generated
snapshot of the tracker, not direction.

<!-- BEGIN LOOM ORCHESTRATION -->
This repository uses [Loom](https://github.com/2AMLogic/loom) for AI-powered development orchestration — see the Loom repository for the full guide (roles, labels, worktrees, configuration). When installed, Loom also writes a locally-substituted copy of that guide to `.loom/CLAUDE.md`.

Work is coordinated through `loom:` labels on issues and pull requests, and the same roles run either under `loom-daemon` or by hand in an attended session — daemon mode is optional. Create the labels once with `.loom/scripts/sync-labels.sh` (an install ships `.github/labels.yml` but does not create the labels on the forge). A pull request ready for review carries `loom:review-requested`; Judge reviews it and applies `loom:pr` (approved) or `loom:changes-requested`; Doctor fixes a `loom:changes-requested` pull request and returns it to `loom:review-requested`. Only a `loom:pr` pull request gets merged, and always via this repo's merge script (`.loom/scripts/merge-pr.sh`) — never a raw forge merge command such as `gh pr merge`. Full state machine: `.loom/docs/label-state-machine.md`.
<!-- END LOOM ORCHESTRATION -->

<!-- BEGIN REPO-SKILLS -->
This repository has [Repo Skills](https://github.com/2AMLogic/repo) v0.29.29 installed —
general repository hygiene and environment commands invoked as `/repo:<command>`. Run
`/repo:help` for the command list, or see `.claude/skills/repo/SKILL.md` for the full
guide. Hygiene commands apply safe, reversible fixes by default and report each
change; run with `--ask` to review first, and `--prune` to allow irreversible
removals. Managed by `install.sh` — edit outside the markers only.
<!-- END REPO-SKILLS -->

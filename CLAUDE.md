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

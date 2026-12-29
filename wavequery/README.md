# wavequery

Agent-first MIT Rust library and CLI for VCD and SPICE raw waveforms: analog measurements, waveform comparison and bounded, deterministic JSON queries. See the [workspace README](../README.md) for the plan; this page documents the `wq` command.

## `wq`

    cargo run --bin wq -- <verb> <file> [options]

`wq` answers one question about a waveform file, compares two, or checks the
assertions of a manifest against a set of traces, and prints the answer as
**one line of JSON** on stdout, in a fixed field order. Every list is cut at a
finite limit and says so, so an agent never receives an unbounded dump by
accident. `wq --help` prints the synopsis.

### Formats, plots and coordinates

- `wq` reads IEEE 1364 VCD files, FST files and SPICE rawfiles (`.raw`), the
  last with an ASCII or a binary payload, real or complex.
- The format is detected from the file, not its name: a rawfile opens with
  `Title:`, a VCD with `$`, an FST file with its header block.
  `--format vcd`, `--format fst` or `--format raw` forces a reader.
- An FST file gives the same answers as the VCD it was converted from, with
  `"format":"fst"`. Every verb that reads a VCD reads it. What it holds is
  what the trace holds: a value change inside a `$dumpoff` region stays, a
  logic signal can take its initial value from the block frame, and a real
  signal is 64 bits wide.
- The scope and variable kinds an FST hierarchy adds for SystemVerilog and
  VHDL (a package, a struct, an interface, a generate block; `bit`, `int`,
  `byte`, `enum` and the rest) are read under their own names, never
  renamed to a VCD kind, and an enumeration table is shown with the signals
  that refer to it. The nine values of VHDL `std_logic` are read by the
  `to_X01Z` rule of IEEE 1164: `u`, `w` and `-` are `x`, `l` is `0` and `h`
  is `1`, and the document says so with `"nine_value":true`. A
  variable-length string has width 0. Its assignments are read at the file's
  integer ticks. A port that `vcd2fst` wrote from an EVCD carries a
  state and two strengths per bit, which have no four-state value: it is
  listed at its width with `"skipped":"port_strength"`, and its changes are
  not read. Not read, each an `invalid_fst` diagnostic that
  names the construct: bzip2 and zstd blocks, a scope, variable or
  attribute type the reader does not know, and a declared length or count
  larger than its bytes can carry (no block may expand past 1 GiB).
- A rawfile holds one or more plots. `--plot <n>` selects one by index and
  `--plot <name>` by a name that only one plot has, for example
  `--plot "Transient Analysis"`. A name that several plots share is an
  `ambiguous_plot` error; select by index instead. Without `--plot` the first
  plot is used.
- **VCD coordinates are whole ticks** in the file's `$timescale`, which every
  document reports, or `null` when the file has none. `slice`, `transitions`,
  `sample`, `margin` and `activity` take whole ticks, as `period` does for a
  one-bit signal, and as the window of a one-bit `delay` trigger does.
  `crossings`, `measure`, `integrate`, `slew`, `period` and `spectrum` on a
  `real` signal, and `delay` on a `real` trigger, take tick counts as numbers
  because an interpolated time falls between ticks. `spectrum` of a clocked
  word takes whole ticks, like `sample`. These queries report
  `coordinate_precision` when a sample tick or a window bound loses precision
  during conversion. For `measure` and `integrate`, this includes a fractional
  bound whose conversion changes the interpolated value. `spectrum` rounds a
  fractional bound like any number, since it moves one grid point at most,
  and accepts a clock edge when its tick converts exactly to a floating-point
  time. Above 2^53 ticks, some ticks still convert exactly, including every
  even tick up to 2^54. Window statistics
  use the requested duration of each segment. Settling includes both decimal
  bounds and reports the requested start when the signal stays in band
  throughout the window.
  At and beyond 2^52 ticks, an
  interpolated crossing or settling time must also be exactly representable.
  Event times are computed on the original segment and rounded once. When
  an inexact event time rounds to a requested decimal window bound, the
  reported coordinate uses that bound's numeric value.
  Whole ticks in this range are written as JSON integers. An exactly
  representable fractional event time is written with enough decimal
  places to preserve the fraction.
- **Rawfile coordinates are the scale of the selected plot**: its first
  variable, `time` for a transient, the swept source for a DC sweep,
  `frequency` for AC. Every rawfile document names the plot and its scale. A
  complex scale, as an AC plot has, is compared by its real part.
- File paths use the operating system's native encoding. The `file` field in
  JSON uses replacement characters for parts of a path that cannot be decoded.

### Names

`wq signals` lists the names every other single-file verb accepts. `diff` has
[its own spelling](#comparing-two-files).

- A VCD signal is named by its scope path, its reference and its bit range:
  `top.clk`, `top.sink.data[0:7]`, `f.b.p.\pulse[7].a`. The name is matched
  as a whole and never guessed: `count` does not find `count[7:0]`, and a
  name that two different signals spell is an `ambiguous_signal` error.
- Two declarations on one identifier code are aliases of one signal. Either
  name finds the same samples, and `slice` lists the signal once, under the
  first name that selected it.
- A rawfile signal is named as the simulator wrote it: `v(out)`, `i(v1)`. Quote
  such a name, or the shell reads its parentheses.
- `#<n>` selects the signal at index `n` of the listing instead: the
  position of the declaration in a VCD, the variable's index in a rawfile.
  The index uses ASCII decimal digits. Other spellings, such as `#sense`,
  are matched as literal names.

### Values and limits

- A four-state value is a string of `0`, `1`, `x` and `z` digits at the
  declared width: `"0"`, `"00000001"`, `"xxxxxxx01"`. The nine `std_logic`
  values of a VHDL FST file are read into these four: `U`, `X`, `W` and `-`
  as `x`, `L` as `0`, `H` as `1`, `0`, `1` and `Z` as themselves. Every
  document over such a file carries `"nine_value":true`, and `wq signals`
  marks the signals whose values were mapped.
- An FST string value holds the first **256 bytes** of the assignment.
  If those bytes form valid UTF-8, the value is an object such as
  `{"text":"ready","truncated":false}`. Otherwise it carries the byte values
  in order, for example `{"bytes":[255,0,128],"truncated":false}`. The byte
  form also preserves a partial UTF-8 character at the cap. The value's
  `truncated` field is true exactly when the original payload exceeded 256
  bytes. The document's `truncated` field reports the event or row limit
  independently. Before the first assignment the value is `null`. An empty
  assignment is `{"text":"","truncated":false}`.
- A real sample is a JSON number. A complex sample is `{"re":..,"im":..}`.
- A number that is not finite is written as its name, `"NaN"`, `"Infinity"`
  or `"-Infinity"`, because JSON has no other way to write it.
- `--limit` and `--max-events` default to 1000, and `--max-distinct` to
  1024. A document says `"truncated":true` exactly when more items exist
  beyond its limit. Filters and the window are applied before anything is
  counted, so a page is always the start of the uncut list.

### Verbs

Options may come before or after the verb, written `--flag value` or
`--flag=value`. Both window ends are included.

| Verb | Question | VCD | Raw |
| ---- | -------- | --- | --- |
| `info [--limit n]` | what is in the file? | header and counts | the plots |
| `signals [--scope p] [--filter t] [--limit n]` | which signals exist? | declarations | variables |
| `slice --signals a,b --start t0 --end t1 [--max-events n]` | what happened in a window? | yes | yes |
| `transitions --signal s [--start t0] [--end t1] [--max-events n]` | how did one signal change? | yes | no (`unsupported`) |
| `sample --clock c --signals a,b [--edge e] [--reading r] [--start t0] [--end t1] [--max-events n]` | what did a register see at each clock edge? | yes | no (`unsupported`) |
| `crossings --signal s --threshold v [--minus s \| --mean s] [--edge e] [--hysteresis b] [--start t0] [--end t1] [--limit n]` | when did it cross a level? | real variables | real plots |
| `measure --signal s [--minus s \| --mean s] [--start t0] [--end t1] [--settling-target v --settling-tol w] [--overshoot [--initial v --final v]]` | what are its statistics, and how far does it ring past a step? | real variables | real plots |
| `integrate --signal s [--times s] [--negate] [--start t0] [--end t1]` | what are the integral and average of a signal or product? | real variables | real plots |
| `slew --signal s [--minus s \| --mean s] [--start t0] [--end t1] [--low v --high v] [--low-fraction f] [--high-fraction f]` | how long does an edge take? | real variables | real plots |
| `eye --signal s --ui time [--phase time] [--clock s] [--minus s \| --mean s]` | how far and how long is a serial eye open? | real data, one-bit or real clock | real transient plots |
| `period --signal s [--minus s \| --mean s] [--threshold v] [--hysteresis b] [--edge rising\|falling] [--start t0] [--end t1]` | how regular is a clock? | one-bit signals, real variables | real transient plots |
| `delay --trigger s --response s [--trigger-edge e] [--response-edge e] [--trigger-threshold v] [--response-threshold v] [--trigger-minus s \| --trigger-mean s] [--response-minus s \| --response-mean s] [--start t0] [--end t1] [--limit n]` | how long from a trigger edge to the next response edge? | one-bit signals, real variables, mixed | real transient plots |
| `margin --clock c --data d [--edge e] [--start t0] [--end t1] [--limit n]` | how long is data stable around each clock edge? | yes | no (`unsupported`) |
| `activity (--signals a,b \| --scope p) [--start t0] [--end t1] [--limit n] [--max-distinct n]` | how much did each signal switch? | yes | no (`unsupported`) |
| `spectrum --signal s [--clock c] [--signed] [--edge e] [--reading r] [--fundamental f] [--taper rectangular\|hann] [--start t0] [--end t1] [--limit n]` | what are the harmonics, noise and spurs of a period? | real variables, clocked words | real transient plots |
| `ac --signal s [--reference r] [--at f] [--loop-gain inverted\|direct] [--limit n]` | what are the gain, bandwidth and margins of a frequency response? | no (`unsupported`) | AC plots |
| `diff <reference> <candidate> [options]` | do two traces match? | two VCD files | two rawfiles |
| `assert <manifest> [--limit n] [--max-events n]` | do the assertions hold on every trace? | the traces the manifest names | the plots the manifest names |

Every document opens the same way. For a VCD:

    "format":"vcd","file":"counter.vcd","timescale":{"magnitude":10,"unit":"ps"}

For a rawfile, with the selected plot and its scale:

    "format":"raw","file":"tran.raw","plot":{"index":0,"plotname":"Transient Analysis"},"scale":{"name":"time","kind":"time"}

`info` lists what a file holds. For a VCD, its header and sizes:

    wq info counter.vcd
    {"format":"vcd",...,"date":"Tuesday noon","version":"synthetic bench","end_time":20,"scopes":2,"signals":9}

For a rawfile, one entry per plot, cut at `--limit`:

    wq info tests/fixtures/multi_binary.raw --limit 2
    {"format":"raw",...,"limit":2,"plots":[{"index":0,"plotname":"AC Analysis","title":"...","date":"...","flags":["complex"],"points":2,"variables":4,"scale":{"name":"frequency","kind":"frequency","start":{...},"end":{...}}},{...}],"truncated":true}

`title`, `date`, the scale bounds and the second plot are elided. ngspice
never sets the imaginary part of `frequency`, so it differs from one run to
the next ([fixtures](tests/fixtures/README.md)). A plot with no points has
`null` bounds.

`signals` lists signals in file order. `--filter` keeps names that contain
the text. `--scope` keeps the declarations whose scope path is the prefix or
lies inside it (`top` covers `top.sink`); it is VCD-only, and `unsupported`
for a rawfile. `index` is what `#<n>` selects.

`kind` is the VCD `$var` type, or the SystemVerilog spelling of an FST-only
type (`bit`, `int`, `shortint`, `longint`, `byte`, `enum`, `shortreal`,
`string`, `port`). Three fields come and go. `enum` names the enumeration an
FST file says the variable takes its values from, as a position (from 0) in
the document's `enums` list. That list holds each table the listed signals
refer to once: its name, and each value as bits with its label, in the file's
order. `--limit` also bounds the labels of all the tables together; a table
that was cut carries `"truncated":true`, and so does the document.
`nine_value` marks a signal
whose nine-value digits were read as four. A port whose values include drive
strengths carries `"skipped":"port_strength"`. A readable string lists
`"kind":"string","width":0` without a `skipped` field. A query that uses a
string or a skipped port as a clock or measurement input returns `unsupported`.

    wq signals counter.vcd --scope top.sink
    {"format":"vcd",...,"limit":1000,"signals":[{"index":6,"name":"top.sink.clk_in","kind":"wire","width":1,"range":null},{"index":7,"name":"top.sink.data[0:7]","kind":"wire","width":8,"range":{"left":0,"right":7}},{"index":8,"name":"top.sink.sensed","kind":"real","width":64,"range":null}],"truncated":false}

    wq signals dc.raw
    {"format":"raw",...,"limit":1000,"signals":[{"index":0,"name":"v(v-sweep)","kind":"voltage"},{"index":1,"name":"v(in)","kind":"voltage"},{"index":2,"name":"i(v1)","kind":"current"}],"truncated":false}

    wq signals tests/fixtures/fst/sv/verilator_sv.fst --filter state
    {"format":"fst",...,"limit":1000,"signals":[{"index":3,"name":"TOP.top.state[2:0]","kind":"logic","width":3,"range":{"left":2,"right":0},"enum":0}],"enums":[{"name":"sv_pkg::state_t","labels":[{"value":"000","label":"IDLE"},{"value":"001","label":"RUN"},{"value":"010","label":"WAIT"},{"value":"011","label":"DONE"},{"value":"111","label":"OOPS"}]}],"truncated":false}

    wq signals tests/fixtures/fst/vhdl/nine.fst --filter nine.s
    {"format":"fst",...,"timescale":{"magnitude":1,"unit":"fs"},"nine_value":true,"limit":1000,"signals":[{"index":0,"name":"nine.s","kind":"logic","width":1,"range":null,"nine_value":true}],"truncated":false}

`slice` merges the selected signals over the closed window `[t0, t1]`.
`signals` holds each selected signal as an `{index, name}` object, in selection
order. The index is from `wq signals` and also identifies the signal in each
`initial` and `events` row, even when names repeat.
`initial` holds the value at `t0` for each signal. For a VCD, it is the last
value written at or before that tick. For a rawfile, it is the sample at
`t0` or the sample with the closest lower coordinate, regardless of sweep
direction. A repeated raw coordinate uses the first sample at `t0` or the
last sample at the closest lower coordinate. When there is no earlier or
exact value, the initial value is `null`. Events are ordered by coordinate,
then selection order, then file order for repeated samples of one signal.
The cap applies to the combined event list.

    wq slice counter.vcd --signals top.clk,top.valid,top.rst_n --start 4 --end 10
    {"format":"vcd",...,"signals":[{"index":0,"name":"top.clk"},{"index":4,"name":"top.valid"},{"index":5,"name":"top.rst_n"}],"start":4,"end":10,"max_events":1000,"initial":[{"index":0,"signal":"top.clk","value":"0"},{"index":4,"signal":"top.valid","value":"1"},{"index":5,"signal":"top.rst_n","value":"1"}],"events":[{"at":4,"index":4,"signal":"top.valid","value":"1"},{"at":4,"index":5,"signal":"top.rst_n","value":"1"},{"at":5,"index":0,"signal":"top.clk","value":"1"},{"at":10,"index":0,"signal":"top.clk","value":"0"}],"truncated":false}

    wq slice tran.raw --signals 'v(in),v(out)' --start 5e-7 --end 2e-6 --max-events 3
    {"format":"raw",...,"signals":[{"index":1,"name":"v(in)"},{"index":2,"name":"v(out)"}],"start":5e-7,"end":2e-6,"max_events":3,"initial":[{"index":1,"signal":"v(in)","value":0.4309675302776312},{"index":2,"signal":"v(out)","value":0.00009285308587540261}],"events":[{"at":5.509675302776312e-7,"index":1,"signal":"v(in)","value":0.5509675302776312},{"at":5.509675302776312e-7,"index":2,"signal":"v(out)","value":0.0001517545130527826},{"at":6.709675302776312e-7,"index":1,"signal":"v(in)","value":0.6709675302776312}],"truncated":true}

`transitions` lists the changes of one VCD or FST signal. `--start` defaults to 0
and `--end` to the last timestamp in the file.

    wq transitions counter.vcd --signal top.clk
    {"format":"vcd",...,"signal":"top.clk","start":0,"end":20,"max_events":1000,"events":[{"at":0,"value":"x"},{"at":2,"value":"0"},{"at":5,"value":"1"},{"at":10,"value":"0"},{"at":15,"value":"1"},{"at":20,"value":"0"}],"truncated":false}

`sample` lists, for each edge of a clock in the closed window, the value of
each selected signal. It reads VCD and FST files, including FST string data.
`--start` defaults to 0 and `--end` to the last timestamp. `--max-events`
caps the rows.

    wq sample counter.vcd --clock top.clk --signals 'top.count[7:0],top.ready' --end 15
    {"format":"vcd",...,"clock":{"index":0,"name":"top.clk"},"signals":[{"index":2,"name":"top.count[7:0]"},{"index":1,"name":"top.ready"}],"edge":"rising","reading":"before","start":0,"end":15,"max_events":1000,"rows":[{"at":5,"edge":"rising","clean":true,"values":["00000000","1"]},{"at":15,"edge":"rising","clean":true,"values":["00000001","0"]}],"truncated":false}

- **Edges.** An edge is a change of the clock between the final values of
  successive ticks: to `1` is `rising`, to `0` is `falling`. Several writes at
  one tick are one edge at most, and the first tick the clock is written is not
  an edge. The clock's value from before `--start` decides whether there is an
  edge at `--start`. `--edge` is `rising` (the default), `falling` or `either`.
- **`x` and `z`.** A change from `0` to `1` or from `1` to `0` has
  `"clean":true`. A change to `0` or `1` from `x` or `z` is listed with
  `"clean":false`, so that it is neither hidden nor mistaken for a clean edge.
  A change to `x` or `z` is not listed. This is narrower than a Verilog
  `posedge` or `negedge`, which also fires on a change from `0` to `x` or `z`,
  or from `1` to `x` or `z`.
- **Readings.** `--reading before` (the default) gives the value in force just
  before the tick of the edge. That is what a register captures when its data
  changes on the same tick as the clock, as in a zero-delay RTL simulation.
  `--reading after` gives the value once every write at that tick has been
  applied. A signal with no value yet is `null`.
- **Signals.** `values` follows the order of `signals`, which lists a signal
  named twice, or through an alias, once.
- **Clock.** It must be one bit wide and not `real`.
- Values written only inside `$dumpoff` or `$dumpall` blocks are not read.
- **Assertion manifests.** The clock of an `equals` check in
  `wavequery::assert` follows the same edge rule, including changes from `x`
  and `z`, but does not mark them. It always reads the `after` value, while
  `sample` reads `before` unless told otherwise.

`crossings` returns the times at which a real signal passes `--threshold`,
in time order. A signal is linear between adjacent samples and a crossing is
interpolated on its segment; a level equal to a sample belongs to the side
above it. `--edge` is `rising`, `falling` or `either`. `--hysteresis` ignores
crossings within a deadband of `± band` around the threshold. A rawfile
variable is sampled against the plot's scale; a VCD `real` variable is
sampled at the ticks of its changes. `--start` and `--end` select which
crossings are returned and default to the sampled range. The window includes
both endpoints. Membership is checked on the original segment before the
timestamp is rounded or counted against the limit. VCD bounds retain their
decimal value and rawfile bounds use the plot's native floating-point scale.
The search starts at the first sample to preserve hysteresis history and
ends at the first crossing past `--end`.

    wq crossings tran.raw --signal 'v(out)' --threshold 0.001 --edge rising
    {"format":"raw",...,"signal":"v(out)","threshold":0.001,"edge":"rising","hysteresis":0.0,"start":0.0,"end":5.999999999999999e-6,"limit":1000,"crossings":[1.5005443635555807e-6],"truncated":false}

`measure` returns the statistics of a real signal over the closed window:
`min`, `max`, `peak_to_peak`, the time-weighted `mean` and `rms`, with the
window edges interpolated. The window must lie inside the sampled range and
defaults to all of it; a zero-length window holds one value. With
`--settling-target` and `--settling-tol` together, `settling_time` is the
earliest time from which the signal stays within the tolerance of the target
until the end of the window, `null` when it never does; without them the key
is absent.

    wq measure dc.raw --signal 'v(in)' --start 0.25 --end 0.75
    {"format":"raw",...,"signal":"v(in)","start":0.25,"end":0.75,"min":0.25,"max":0.75,"peak_to_peak":0.5,"mean":0.5,"rms":0.520416499866533}

With `--overshoot`, an `overshoot` object says how far the signal rings past
the two levels of its step. The levels are `--initial` and `--final`, which
go together and may fall, or else the values at the window ends, under the
`no_step` and `step_too_small` rules of `slew`. `overshoot` passes the final
level in the direction of the step and `undershoot` the initial level against
it; ringing back below the final level of a rising step is not undershoot.
The library form is [`Waveform::overshoot`](src/analog.rs).

    wq measure ring.raw --signal 'v(out)' --overshoot --initial 0 --final 1
    {"format":"raw",...,"rms":0.7071067811865475,"overshoot":{"initial_level":0.0,"final_level":1.0,"overshoot":{"amount":0.25,"fraction":0.25,"at":3.0},"undershoot":{"amount":0.5,"fraction":0.5,"at":2.0},"reason":null}}

| Field | Definition |
| ----- | ---------- |
| `initial_level`, `final_level` | the levels used: those given, or the values at the window ends |
| `overshoot` | `{amount, fraction, at}` beyond the final level, in the direction of the step |
| `undershoot` | `{amount, fraction, at}` beyond the initial level, against the direction of the step |
| `reason` | `null`, or why there is no step to measure against |

`amount` is in signal units and `fraction` the same divided by the distance
between the levels; both are never negative and are zero, with `at` `null`,
when the signal stays within its level. `at` is the first coordinate of the
window that holds the excursion; a peak on a window edge between samples is
reported at that edge. Whether a level is passed is decided on the exact
value, so an excursion smaller than an `f64` is reported rather than rounded
away; the amounts are rounded once from the exact ones. `overshoot` and
`undershoot` are `null`, and `reason` is `no_step` or `step_too_small` as for
`slew`, when the window ends give no step; equal given levels are `no_step`.
The key is absent without `--overshoot`.

### Energy, charge and average power

To measure the energy delivered by a supply and its average output power, multiply
the supply current by its voltage. SPICE counts current entering the supply's
positive terminal as positive. Use `--negate` to reverse the sign of `--signal`.
Omit `--times` to integrate the current alone for supply charge.

    wq integrate tran_ascii.raw --signal 'i(v1)' --times 'v(in)' --negate --end 5e-6

On the committed transient fixture this gives 4.3232231559444765e-9 J and
0.0008646446311888951 W. After the file and plot context, the fields are
`signal`, `times` (the other signal or `null`), `negate`, `start`, `end`,
`integral`, `integral_unit`, `average` and `average_unit`.

Each factor varies linearly between its own samples. The window defaults to
the range where every factor has samples. At each window edge and each
interior sample of either factor, `integrate` interpolates both values. The
product is quadratic on each resulting segment. For example, two signals
that both rise linearly from 0 to 1 in one second have product `t²` and
integral 1/3. The library integrates each segment exactly, sums the areas,
and divides by duration for the average. JSON rounds each result once. At
a point the integral is zero and the average is the signed instantaneous
value. The library entry point is [`Waveform::integrate`](src/analog/integral.rs).

On a rawfile `time` scale the declared variable kinds supply the units.
Voltage times current gives J and W in either order. A current alone gives
C and A, and a voltage gives V*s and V. Other recognized kinds are power,
time, frequency, charge, capacitance, resistance, impedance and inductance.
Products use `*` and squares use `^2`. An unknown kind, a different scale,
or a VCD or FST trace gives `null` for both units. The numbers use the
native scale in all cases, including ticks for VCD and FST.

### Transition time

`slew` times one edge of a real signal, from one threshold to another, inside
the closed window:

    wq slew tran.raw --signal 'v(in)'
    {"format":"raw",...,"signal":"v(in)","start":0.0,"end":5.999999999999999e-6,"low_level":0.0,"high_level":1.0,"low_fraction":0.1,"high_fraction":0.9,"direction":"rising","from_level":0.1,"to_level":0.9,"from_time":1e-7,"to_time":9e-7,"transition_time":8e-7,"average_slope":1000000.0000000001,"reason":null}

The library form is [`Waveform::transition`](src/analog.rs).

**Levels.** `--low` and `--high`, given together, are the two levels; they must
be finite and `low < high`. Without them the levels are the values of the
signal at the two ends of the window. `--low-fraction` (0.1) and
`--high-fraction` (0.9) place the thresholds between the levels, counted from
the low one in both directions, with `0 < low < high < 1`. Zero and one are
refused because a threshold on a level the signal rests at has no
well-defined crossing.

**Direction.** With levels from the window ends, the signal rises when it ends
above where it started and falls when it ends below. With explicit levels both
directions are searched and the edge that reaches its second threshold first
is reported.

**Repeated crossings.** A rising edge ends at the first rising crossing of the
high threshold that follows a rising crossing of the low one, and starts at
the last such crossing of the low threshold before that end. A falling edge is
the mirror image. Ringing after the signal first arrives, and excursions
across the first threshold before it finally leaves, do not lengthen the
transition. Crossings are those of `crossings` without hysteresis, so a level
equal to a sample belongs to the side above it.

`from_level` and `from_time` are where the edge leaves, `to_level` and
`to_time` where it arrives; `average_slope` is their quotient, negative when
falling. When the window holds no complete transition, `direction` through
`average_slope` are `null` and `reason` says why:

| `reason` | Meaning |
| -------- | ------- |
| `no_step` | levels from the window ends, and the two round to the same number |
| `step_too_small` | levels from the window ends, and they differ by less than 0.15 of the peak-to-peak value |
| `neither_threshold_crossed` | neither threshold is crossed in the window |
| `low_threshold_not_crossed` | the low threshold is not crossed |
| `high_threshold_not_crossed` | the high threshold is not crossed |

No limit is on the amplitude itself: a step of 1 nA is measured like a step of
1 V. The answer is a fixed set of fields, so it takes no `--limit`.

### Serial eye

    wq eye serial.raw --signal 'v(p)' --minus 'v(n)' --ui 1e-9 --phase 4e-10

This samples differential NRZ data 400 ps into each 1 ns bit. The result
describes the observed record in one JSON line. Time quantities use seconds
on a transient rawfile and ticks on a VCD or FST trace. Linear interpolation
applies between real samples, including the exact samples of a pair.

**Timing reference.** `--ui` is required, finite and positive. Its parsed
binary64 value is the fixed bit duration throughout. With `--clock`, the first clean
0-to-1 edge of a one-bit clock, or the first rising crossing halfway between
a real clock's minimum and maximum, starts the grid. Each subsequent bit
boundary is exactly one UI later. Later clock edges do not adjust it. Without
a clock, giving `--phase` sets phase zero at the first data sample. With
neither option, the first crossing of the full data record's midrange sets
the boundary phase, projected back in whole UIs toward the first sample.

`phase_origin` is the first boundary in the sampled data on or after the
chosen start. `bits_used` counts the complete UIs from there. Partial bits
at either end are discarded. At least two complete bits are required. The
UI must be at least the mean adjacent sample gap over the input, computed as
`(last_time - first_time) / (sample_count - 1)`. This uses the stored time
axis, including nonuniform transient steps or gaps between real VCD writes.
A pair uses the merged axis over its overlap. Integral tick origins are
written exactly. A fractional VCD origin at or beyond 2^52 ticks gives
`coordinate_precision`.

| Figure | Definition |
| --- | --- |
| `low_level`, `high_level` | Minimum and maximum of the data over the complete bits, including interpolated endpoints. Spikes affect these estimates. |
| `width_low_threshold`, `width_high_threshold` | The 20% and 80% levels between those extrema. |
| `width` | Longest contiguous phase interval within one UI where every inferred zero is at or below the low threshold and every inferred one is at or above the high threshold. |
| `best_phase` | Midpoint of that interval. The earliest interval wins a tie. Zero width gives `null`. |
| `sample_phase` | Time from each boundary for the height measurement. This is `--phase` in `[0, ui)` when given, otherwise `best_phase`, falling back to half a UI for zero width. |
| `height` | Lowest sampled one minus highest sampled zero. The sign is retained when the rails overlap. |
| `closed` | True when height is zero or negative at the sampling phase, or the 20/80 opening has zero width. |
| `crossing_threshold` | Midpoint between the two observed levels. Rising and falling crossings of it in the complete record both count for jitter. |
| `jitter_origin` | The first clock rise with `--clock`, the first data sample with `--phase` alone, or the recovered `phase_origin` with neither option. |
| `jitter_peak_to_peak`, `jitter_rms` | Range and population standard deviation of signed crossing offsets from the nearest `jitter_origin + k*ui` boundary. Offsets occupy `[-ui/2, ui/2)`. Offsets at −0.48 and +0.48 UI contribute a 0.96 UI range. Identical offsets give zero jitter. |

Bit decisions use the waveform at ¼ and ¾ UI, independently of the height
sample. Two probes in the same outer rail region identify that symbol.
Otherwise an increase identifies a one and a decrease a zero. Equal probes
use the crossing threshold, with equality high. This estimates the received
symbols from the trace. An early sample on a slow rising edge can thus
belong to a one even while it is below the sampled zeros.

For example, take a 100-tick UI with 20-tick linear ramps centered on its
boundaries, a low of 0 and a high of 1. Each ramp spends 12 ticks between
0.2 and 0.8. With both symbols and transitions present, the width is 88
ticks, the best phase is 50 ticks, the height is 1 and both jitter figures
are zero.

`reason` is null for a measured eye. An unavailable eye reports one of
`too_few_bits`, `ui_below_sample_step`, `no_transitions` (no data midrange
crossing), `one_symbol` (the complete bits give only one symbol class), or
`no_clock_edge`. Measurement fields are omitted in that case. The library
entry point is [`wavequery::eye::measure`](src/eye.rs).

In the transient fixture the input rises during the first UI and then stays
high. Every complete bit is classed as a one, so the trace supplies no
zero for the height measurement.

    wq eye tran.raw --signal 'v(in)' --ui 1e-6 --phase 5e-7
    {"format":"raw",...,"signal":"v(in)","clock":null,"ui":1e-6,"reason":"one_symbol"}

### Period, duty cycle and jitter

`period` reports the frequency, pulse widths and period jitter of one signal:

    wq period clk.vcd --signal top.clk
    {"format":"vcd","file":"clk.vcd","timescale":{"magnitude":1,"unit":"ns"},"signal":"top.clk","threshold":null,"hysteresis":null,"edge":"rising","start":0,"end":43,"periods":3,"unpaired_periods":0,"unknown_intervals":0,"period":{"min":10.0,"max":15.0,"mean":11.666666666666666},"high_time":{"min":3.0,"max":3.0,"mean":3.0},"low_time":{"min":7.0,"max":12.0,"mean":8.666666666666666},"frequency_hz":85714285.71428572,"duty_cycle":0.2571428571428571,"period_population_stddev":2.357022603955158,"max_adjacent_period_change":5.0,"shortest_period_start":5,"longest_period_start":15}

The answer is computed over the whole window and is a fixed set of fields, so
it takes no limit. The library form is [`wavequery::period`](src/period.rs).

**Edges.** For a one-bit VCD signal, an edge is a change from `0` to `1`
(rising) or from `1` to `0` (falling) between the final values of successive
ticks: writes overridden at the same tick do not count, and a repeated value
is no change. `--threshold` and `--hysteresis` are `unsupported` for it.
For a `real` VCD variable or a rawfile variable, the edges are exactly those
`wq crossings` reports for the same `--threshold` (required here),
`--hysteresis` and window, including the search from the first sample. A
multi-bit vector or an `event` is `unsupported`, a complex signal is
`complex_signal`, and a rawfile plot whose scale is not of kind `time` (a DC
or AC sweep) is `unsupported`.

**Periods.** `--edge` chooses the edge that delimits a period: `rising` (the
default) or `falling`. A period runs from one such edge to the next, with both
inside the closed window `[start, end]`; what lies before the first or after
the last does not count. The window defaults to the sampled range (a one-bit
signal: tick 0 to the last timestamp).

**High and low time.** The **last** edge of the other direction within a
period splits it. With rising delimiters, high time runs from the opening edge
to that falling edge and low time from there to the next rising edge; with
falling delimiters, low time comes first. With `--hysteresis`, rising and
falling crossings need not alternate. A dip that triggered a falling crossing
is then superseded by a later one, and a period with no opposite edge is
counted in the period figures but in none of the high, low or duty figures.

**Unknown values.** An `x` or `z` breaks the sequence. No period spans it, a
change into or out of it is no edge, and the periods on its two sides are not
adjacent.

| Field | Definition |
| ----- | ---------- |
| `signal`, `edge`, `start`, `end` | the signal, delimiting edge and window used |
| `threshold`, `hysteresis` | the crossing settings; `null` for a one-bit signal |
| `periods` | the number of complete periods |
| `unpaired_periods` | how many of them hold no edge of the other direction |
| `unknown_intervals` | the unbroken stretches of `x`/`z` that reach the window; a stretch ends where a `0` or `1` is written. Always 0 for a real signal |
| `period` | `{min, max, mean}` of the period lengths |
| `high_time`, `low_time` | `{min, max, mean}` over the paired (not unpaired) periods |
| `frequency_hz` | 1 / mean period, in hertz; `null` when the VCD has no timescale |
| `duty_cycle` | total high time / total duration of the paired periods, from 0 to 1 |
| `period_population_stddev` | period jitter: the population standard deviation of the period (divisor `periods`), so 0 for one period |
| `max_adjacent_period_change` | cycle-to-cycle jitter: the largest absolute difference between two periods that share an edge; `null` without two such periods |
| `shortest_period_start`, `longest_period_start` | where the first of the shortest and longest periods starts, to `slice` there |

Without a complete period, `periods` is 0 and every statistic, from `period`
to the end of the table, is `null`; the same holds for `high_time`, `low_time`
and `duty_cycle` when no period is paired. Times and durations are **ticks**
of the reported `timescale` for a VCD and the units of the time scale
(seconds) for a rawfile. Durations between interpolated edges of a single
signal are differences of the rounded crossing times (a pair subtracts the
unrounded ones), so an analog clock that is ideal can show
jitter at the level of floating-point rounding.

### Propagation delay

`delay` measures, for each edge of a trigger, the time to the next edge of a
response in the same file. The verbs of this section and the next read this
hand-made trace; save it as `hand.vcd`:

    $timescale 1 ns $end
    $scope module top $end
    $var wire 1 ! clk $end
    $var wire 1 " req $end
    $var wire 1 # ack $end
    $var wire 2 $ data [1:0] $end
    $upscope $end $enddefinitions $end
    $dumpvars 0! 0" 0# b00 $ $end
    #5 1" b01 $
    #10 1!
    #11 0!
    #13 1#
    #18 0"
    #20 1! b10 $
    #21 0!
    #23 0#
    #26 1"
    #30 b11 $
    #33 1#
    #40

    wq delay hand.vcd --trigger top.req --response top.ack
    {"format":"vcd","file":"hand.vcd","timescale":{"magnitude":1,"unit":"ns"},"trigger":{"index":1,"name":"top.req","edge":"rising","threshold":null},"response":{"index":2,"name":"top.ack","edge":"rising","threshold":null},"start":0,"end":40,"limit":1000,"unmatched":0,"delay":{"count":2,"min":7,"max":8,"mean":7.5,"min_at":26,"max_at":5},"delays":[{"trigger":5,"response":13,"delay":8},{"trigger":26,"response":33,"delay":7}],"unmatched_triggers":[],"truncated":false}

**Edges.** Each side is a one-bit VCD or FST signal, a `real` VCD variable or a
rawfile variable, in any pairing, and takes its own options.

- A one-bit signal takes `--trigger-edge` and `--response-edge`: `rising` (the
  default), `falling` or `either`. Its edges are those of `sample` and
  `period`: a change from `0` to `1` or from `1` to `0` between the final
  values of successive ticks. The first write is no edge, writes overridden at
  the same tick do not count, and a change into or out of `x` or `z` is no
  edge, so an unknown transition never passes for a clean one. A multi-bit
  vector and an `event` are `unsupported`.
- A real signal needs `--trigger-threshold` and `--response-threshold`, each
  read as `crossings` reads `--threshold`: its edges are the interpolated
  crossings on their segments, at the ticks of a VCD `real` variable or against
  the plot's scale, and the edge options select their direction. A complex
  signal is `complex_signal`, and a rawfile plot whose scale is not of kind
  `time` is `unsupported`.
- A threshold given for a one-bit signal is `unsupported`.

**Pairing.** Each trigger edge is paired with the first response edge at or
after it, whatever the order of the two signals' writes at a tick they share.
A response is the next one of every trigger it follows, so one response can be
paired with several triggers. (The `delay` check of `wavequery::assert`
instead pairs each trigger with the first unused response.) A trigger with no
response edge at or after it is **unmatched**: it has no delay, is counted in
`unmatched` and listed in `unmatched_triggers`.

**Window.** `--start` and `--end` select the trigger edges, both ends
included: whole ticks for a one-bit trigger, and for a real trigger the bounds
`crossings` takes. They default to the whole trace. A response is looked for
from its trigger to the end of the trace, not only inside the window.

| Field | Definition |
| ----- | ---------- |
| `trigger`, `response` | `index`, `name`, `edge` and `threshold` of each signal; `threshold` is `null` for a one-bit signal |
| `start`, `end` | the window of the trigger edges; `null` for a real trigger without samples |
| `unmatched` | the number of trigger edges with no response at or after them |
| `delay` | `{count, min, max, mean, min_at, max_at}` over every paired delay; `null` when nothing is paired |
| `delays` | `{trigger, response, delay}` per pair, in trigger order |
| `unmatched_triggers` | the times of the triggers without a response, in time order |

`min_at` and `max_at` are the trigger times of the least and the greatest
delay; of equal extremes the first in time order is kept. Times and durations
are **ticks** of the reported `timescale` for two one-bit signals: every
duration is the exact difference of two ticks, written as a JSON integer
however large, and a mean keeps its fraction of a tick when it has one (`2.5`).
With a real signal on either side they are floating-point times in the units
of the axis, and a one-bit edge from 2^53 ticks up, which has no exact
floating-point time, is `coordinate_precision`. `--limit` (1000) cuts
`delays` and `unmatched_triggers` each; `unmatched` and `delay` cover the
whole trace, and `truncated` is `true` when either list was cut.

### Pairs: the difference or the mean of two signals

`crossings`, `measure`, `slew`, `period` and `eye` measure a pair when `--minus <s>`
or `--mean <s>` names a second real signal next to `--signal`: the first
signal minus the second, or the mean of the two, `(a + b) / 2`. `delay` takes
a pair on either side with `--trigger-minus`, `--trigger-mean`,
`--response-minus` or `--response-mean`. The pair is one signal: every level,
window and answer is in its units, and the document names both signals with
`with` and says which combination was taken in `combine`. Neither key is
present for one signal.

    wq measure tran.raw --signal 'v(out)' --minus 'v(in)' --start 2e-6 --end 3e-6
    {"format":"raw",...,"signal":"v(out)","with":"v(in)","combine":"difference","start":2e-6,"end":3e-6,"min":-0.9985011678130131,"max":-0.9975031657281586,"peak_to_peak":0.0009980020848545702,"mean":-0.9980020837767337,"rms":0.9980021253601524}

    wq crossings tran.raw --signal 'v(out)' --minus 'v(in)' --threshold -0.999 --edge rising
    {"format":"raw",...,"signal":"v(out)","with":"v(in)","combine":"difference","threshold":-0.999,"edge":"rising","hysteresis":0.0,"start":0.0,"end":5.999999999999999e-6,"limit":1000,"crossings":[1.5005443635555816e-6],"truncated":false}

The input steps to 1 V at 1 µs, so the difference crosses -0.999 where
`v(out)` reaches 1 mV, the time `crossings --signal 'v(out)' --threshold 0.001`
reports above. The two differ by less than 1e-21 s, because -0.999 and 0.001
are each rounded to an `f64` and the rounded levels are not exactly 1 apart.

- **Exactness.** The difference of two stored samples is generally not an
  `f64`, so the pair is not built as a rounded slice. Each value of the pair
  is the exact difference or mean, and every decision is made on it: whether
  a sample is above a threshold or inside a band, where a crossing lies on
  its segment, which sample is the extreme, and whether a window holds a
  step. A result is rounded once, when it is reported, so a difference
  smaller than one `f64` step still crosses a threshold it passes through,
  at the right time. So are the time-weighted `mean` and `rms`,
  `peak_to_peak`, the levels `slew` takes from the window ends, a settling
  band, and the order of two `delay` events whose times round to the same
  `f64`. A paired assertion compares a `settling` deadline with the
  unrounded band entry, and the `period` durations of a pair (and the high and
  low times) are differences of unrounded crossing times. The library form is
  [`Waveform::pair`](src/analog.rs), whose samples are kept exact.
- **Range and change times.** A signal has no value outside its samples, so
  the pair is defined on the overlap of the two sampled ranges and changes
  wherever either signal does, the other interpolated on its own segment. A
  rawfile pair shares the plot's scale, so it has the scale as its time axis
  and each value combines the two stored samples. A VCD pair has a sample at
  every tick either variable changes, in whole ticks. The default window is
  the overlap; a window outside it is `invalid_window`, and two signals whose
  ranges do not overlap are `invalid_window` too, not an empty answer.
- **What is refused.** Both names must be real signals of the one selected
  plot: a one-bit signal, including in `period` and on either side of
  `delay`, is `not_a_real_signal`; a complex plot is `complex_signal`; a
  name no other plot or signal has is `unknown_signal`. `--minus` and `--mean`
  go alone: giving both is `invalid_arguments`. In an `assert` record, a
  `delay` with a pair on either side names the response in `to_signal`,
  `to_with` and `to_combine`.

### Setup and hold margin

`margin` measures, at each edge of a one-bit clock, how long a data signal had
held its value before the edge (**setup**) and holds it after (**hold**). It
reads VCD and FST files. If the FST reader skipped the clock or data values,
`margin` reports `unsupported` and names the signal and the skip reason.

    wq margin hand.vcd --clock top.clk --data 'top.data[1:0]'
    {"format":"vcd","file":"hand.vcd","timescale":{"magnitude":1,"unit":"ns"},"clock":{"index":0,"name":"top.clk"},"data":{"index":3,"name":"top.data[1:0]"},"edge":"rising","start":0,"end":40,"limit":1000,"edges":2,"setup":{"count":2,"min":0,"max":5,"mean":2.5,"min_at":20,"max_at":10},"hold":{"count":2,"min":0,"max":10,"mean":5,"min_at":20,"max_at":10},"rows":[{"at":10,"setup":5,"hold":10},{"at":20,"setup":0,"hold":0}],"truncated":false}

- **Clock.** `--clock` is a one-bit signal and `--edge` selects `rising` (the
  default), `falling` or `either`, by the edge rule of `delay`. `--start` and
  `--end` are whole ticks that select the edges, both included, and default to
  the whole file.
- **Data.** `--data` is a logic signal, one bit or a vector; `real` and
  `event` are `unsupported`. A **data change** is a tick whose final value
  opens a new interval of the data: its first write, then every tick whose
  final value differs from the one before it. Writes overridden at the same
  tick count by their final value only, and a repeated value is no change.
- **Setup** runs from the last data change at or before the edge to the edge;
  **hold** from the edge to the first data change at or after it. A change at
  the tick of the edge is both, so it gives a setup of `0` and a hold of `0`.
  An edge with no data change before it, or with none after it, has `null`
  for that measurement.

**Unknown data.** A value with an `x` or `z` bit is unknown. At an edge where
the data is unknown, or not written yet, both measurements are `null`: an
interval of unknown data is not stable time. A change into or out of an
unknown value is a data change, so known time still ends and starts there:
data that turns `x` 4 ticks after an edge has a hold of 4 there.

| Field | Definition |
| ----- | ---------- |
| `clock`, `data` | the `index` and `name` of each signal |
| `edge`, `start`, `end` | the selected clock edges and their window |
| `edges` | the number of selected clock edges, listed or not |
| `setup`, `hold` | `{count, min, max, mean, min_at, max_at}` over the measured values; `null` when there is none |
| `rows` | `{at, setup, hold}` per clock edge, in time order, with `null` where nothing was measured |

`min_at` and `max_at` are the clock ticks of the least and the greatest value;
of equal extremes the first in time order is kept. Times and durations are
whole **ticks** of the reported `timescale`. `--limit` (1000) cuts `rows`;
`edges`, `setup` and `hold` cover every selected edge, and `truncated` is
`true` when the rows were cut.

### Switching activity

`activity` summarises how much each selected logic signal switched over the
closed window `[t0, t1]`: per signal the number of value changes with the
first and the last of them, and per bit the rising and falling edges and the
ticks spent at `0`, `1`, `x` and `z`, with rates per second when the trace
has a timescale. From these a power analysis takes what it needs per net: a
toggle rate and a probability of `1`. It reads VCD and FST files.

    wq activity hand.vcd --signals 'top.clk,top.data[1:0]' --start 5 --end 30
    {"format":"vcd","file":"hand.vcd","timescale":{"magnitude":1,"unit":"ns"},"start":5,"end":30,"seconds":2.5e-8,"limit":1000,"max_distinct":1024,"skipped":0,"signals":[{"index":0,"name":"top.clk","width":1,"changes":4,"zero_width":0,"first_change":10,"last_change":21,"changes_per_second":160000000.0,"zero_width_per_second":0.0,"known_toggles":4,"toggles_per_second":160000000.0,"distinct_values":2,"distinct_values_lower_bound":false,"bits":[{"bit":0,"rising":2,"falling":2,"rising_per_second":80000000.0,"falling_per_second":80000000.0,"dwell_ticks":{"0":23,"1":2,"x":0,"z":0}}]},{"index":3,"name":"top.data[1:0]","width":2,"changes":3,"zero_width":0,"first_change":5,"last_change":30,"changes_per_second":120000000.0,"zero_width_per_second":0.0,"known_toggles":4,"toggles_per_second":160000000.0,"distinct_values":3,"distinct_values_lower_bound":false,"bits":[{"bit":0,"rising":2,"falling":1,"rising_per_second":80000000.0,"falling_per_second":40000000.0,"dwell_ticks":{"0":10,"1":15,"x":0,"z":0}},{"bit":1,"rising":1,"falling":0,"rising_per_second":40000000.0,"falling_per_second":0.0,"dwell_ticks":{"0":15,"1":10,"x":0,"z":0}}]}],"truncated":false}

`top.clk` changed four times in 25 ns, `160000000.0` times a second, and was
`1` for 2 of the 25 ticks. `top.data[1:0]` changed at 5, 20 and 30; the change
at the closed end gives no dwell, and the `00` it held before tick 5 is not
one of its three distinct values, because a write at `t0` replaced it.

- **Selection.** Exactly one of `--signals` and `--scope`. `--signals` names
  the signals, in the order given, each once however many of its names
  selected it; `#<n>` selects as everywhere else. `--scope` takes every
  signal whose scope path is the prefix or lies inside it, in file order,
  each once however many aliases it has. Each timeline is reported under
  its first selected declaration with readable logic values. Real variables
  (`real`, `real_parameter`, `realtime` or `shortreal`), variable-length
  strings, events and declarations whose values the reader skipped are ineligible.
  A timeline with no eligible declaration counts once in `skipped` and
  consumes none of the bit budget.
- **Window.** `--start` defaults to 0 and `--end` to the last timestamp, both
  included, and a change at either counts.
- **Changes.** The value in force just before `t0` is the baseline: a write
  at `t0` that differs from it is a change. A signal with no value before the
  window is initialised by its first write inside it, which is no change, and
  its time before that is `x`. A repeated value is inert, whether a VCD
  writes it again or an FST record repeats the value its frame holds. Writes
  at one tick count in file order: of `01`,
  `00` and `10` written at one tick all three are observed, and the first two
  are **zero-width**, replaced at the tick that wrote them. They count in
  `changes` and in `zero_width` and give no dwell. Only `0` to `1` is
  `rising` and `1` to `0` is `falling`; a change into or out of `x` or `z` is
  a change without an edge.
- **Dwell.** Elapsed time: the four `dwell_ticks` of a bit sum to `t1 - t0`,
  and a window without duration has none.
- **Distinct values.** The values held in the window and the values written
  inside it, counted up to `--max-distinct` (1024). Past that,
  `distinct_values` stays at the capacity with
  `"distinct_values_lower_bound":true`; every other measurement stays exact.
- **Rates.** `seconds` is the duration of the window and each `*_per_second`
  is its count divided by it. All of them are `null` when the window has no
  duration or the file no timescale.
- **Limit.** A signal costs its width: `--limit` (1000) bounds the bits the
  report describes. Signals are summarised whole, in selection order, while
  the budget lasts, and `truncated` is `true` when a selected signal was left
  out. Raise `--limit` to at least a wide signal's width to see it.

| Field | Definition |
| ----- | ---------- |
| `start`, `end` | the window, in whole ticks |
| `seconds` | its duration in seconds, or `null` |
| `limit`, `max_distinct` | the budgets in force |
| `skipped` | the selected signals that hold no logic value |
| `signals[i]` | `index` and `name` as `wq signals` spells them, and `width` |
| `changes`, `zero_width` | the value changes inside the window, and those of zero width |
| `first_change`, `last_change` | the ticks of the first and the last change; `null` without any |
| `known_toggles` | `rising` plus `falling` over every bit |
| `distinct_values`, `distinct_values_lower_bound` | the distinct values observed, and whether more occurred |
| `bits[j]` | one per bit, least significant first: `bit`, `rising`, `falling` and `dwell_ticks` as `{"0":..,"1":..,"x":..,"z":..}` |
| `*_per_second` | `changes`, `zero_width`, `known_toggles`, `rising` and `falling` per second, or `null` |

### Spectrum of a record

`spectrum` measures the harmonics of a fundamental over one period of a
signal, and the distortion, noise and spurious figures of the record. The
library form is [`Waveform::spectrum`](src/spectrum.rs). On the rectifier of
[tests/fixtures/spectrum.cir](tests/fixtures/spectrum.cir), two periods of it:

    wq spectrum tests/fixtures/spectrum_ascii.raw --signal 'v(out)' --fundamental 100000 --limit 2
    {"format":"raw",...,"signal":{"index":2,"name":"v(out)"},"start":0.0,"end":0.00002,"limit":2,"taper":"rectangular","points":2007,"interval":9.965122072745393e-9,"nyquist_hz":50174999.99999999,"fundamental_hz":100000.0,"fundamental_source":"supplied","cycles":2.0,"warning":null,"dc":0.07356044749639437,"harmonics":[{"n":1,"bin":2,"hz":100000.0,"amplitude":0.1340985099141888,"phase_rad":-1.5707967418252888},{"n":2,"bin":4,"hz":200000.0,"amplitude":0.10005634582260158,"phase_rad":3.1415921064401937}],"truncated":true,"harmonic_count":501,"signal_power":0.008991205180602896,"harmonic_power":0.006951851481441471,"noise_power":8.479187029793601e-13,"spur":{"bin":4,"hz":200000.0,"amplitude":0.10005634582260158,"harmonic":2},"thd_db":-1.1171742311912591,"snr_db":100.25463693613807,"sinad_db":1.1171742306615495,"sfdr_db":2.5435862833887715,"enob":-0.10678168925887882,"resample":{"method":"linear","interpolated":2006,"estimated_error":0.000017891638412006147}}

The spectrum is that of the half-wave rectified sine: a fundamental of
134 mV whose second harmonic is nearly as large, hence a SINAD of 1.1 dB and
a negative effective number of bits. A pure record with a given fundamental
at bin 1, as one period of it has, puts every bin on a harmonic: `noise_power`
is 0 and `snr_db` is `"Infinity"`.

- **Signal.** `--signal` names a real signal: a rawfile variable against the
  plot's time scale, or a VCD or FST `real` variable at its ticks. With
  `--clock`, it names a logic word read at each edge of the one-bit clock as
  `sample` reads it: at the edges `--edge` selects (`rising`, the default),
  under `--reading` (`before`, the default), as an unsigned number unless
  `--signed` reads it as a two's complement one, whatever the declared range
  (a signed one-bit high is −1). Words must have an exact, finite
  floating-point value. The magnitude can use up to 53 bits from its least
  significant set bit to its most significant set bit, at positions 0
  through 1023. Values outside that range give `invalid_waveform` at the
  tick.
  `--edge`, `--reading` and `--signed` go with `--clock`. A word with an `x`
  or `z` digit at a selected edge, or no value yet, is refused:
  `invalid_waveform` names the tick; there is no gap-filling. The file needs
  a timescale (a VCD or FST file) or a time scale (a rawfile) for hertz;
  `unsupported` otherwise. A logic signal without `--clock` is
  `not_a_real_signal`.
- **Window.** One period `[t0, t1)`: `--start` defaults to the first sample
  (with a clock: the first selected edge) and `--end` to the last sample
  (with a clock: one mean edge interval past the last edge, so that a uniform
  clock's last edge is the last point of the record). A clock edge at the
  capture's last tick is included by default. An explicit `--end` excludes
  the edge at that tick. The resampler can interpolate toward the nearest
  selected edges outside the window; where the grid needs one whose word has
  no exact number, the error names that edge. Interpolation is taken about
  the record's median sample, so a DC offset does not round the signal away.
  VCD bounds keep their decimal
  precision, else `coordinate_precision`. A clocked
  record computes its grid relative to the start. It reports
  `coordinate_precision` if the default end cannot be recovered from the
  reported time to the nearest fraction of a tick (one tick divided by
  the number of gaps between sampled edges). The
  window is divided into `N` equal intervals, where `N` counts samples from
  `t0` inclusive to `t1` exclusive. The record is the signal at `t0 + k (t1 − t0)/N` for
  `k < N`, `interval` that step in the units of `t0` and `t1`. A uniformly
  sampled signal whose window ends on a sample is resampled onto its own
  samples. Uneven timestamps, as ngspice's adaptive steps above, are
  interpolated linearly: `resample.interpolated` counts the grid points that
  fell between samples and `resample.estimated_error` is the largest error
  estimated for them, in signal units, from the error bound of linear
  interpolation with the second difference of the neighbouring samples for
  the second derivative. On this record the estimate is 18 µV, 0.01 % of the
  fundamental, and ngspice's `fourier` of the same period agrees with these
  amplitudes within 0.01 %. The first grid point must fall at or after the
  first sample and the last on or before the last; a record holds 16 to
  1048576 points, else `invalid_measurement`.
- **Fundamental.** `--fundamental <hz>` gives it. Automatic detection starts
  at the strongest nonzero-frequency bin, taking the lowest bin in a tie,
  and `fundamental_source` says `detected`. A sinusoid fitted to that bin and
  its neighbours estimates the offset within half a bin. A resolved fit
  supplies the frequencies for harmonic bin assignment, phase fitting and
  the Nyquist checks, including for harmonics beyond `--limit`. An estimate
  at the half-bin edge is compared with the fit at the next bin, and the
  better one stands. If the fit leaves more than 10⁻⁴ of the fitted bins'
  power unexplained, or an offset from the bin leaves more than a tenth of
  what the whole bin leaves, as with a neighbouring tone, detection uses the
  peak bin and sets `warning` to `unresolved_fundamental`. `fundamental_hz` is the
  frequency given or estimated, and `cycles` is that frequency times the window
  duration. For a supplied frequency or a resolved fit, `warning` is
  `fractional_cycles` when that is not within 10⁻⁶ of a whole number: the
  tones then do not lie on bins and each spreads into its neighbours. Widen
  the window or choose the fundamental so that the period is whole. Under
  `hann` a lone tone's amplitude then reads up to 0.17 dB low. Under
  `rectangular`, half a bin of scalloping reads it up to 3.92 dB low, and a
  tone of few cycles reads lower still, depending on phase, because its
  negative-frequency image across DC is not removed. Over 64 phases of a unit
  tone in 128 samples, the worst reading is −5.85 dB at 1.4999 cycles,
  −5.26 dB at 1.5, −4.75 dB at 2.5, −4.18 dB at 8.5 and −4.07 dB at 16.5
  (`cargo test -p wavequery --lib a_fractional_tone_of_few_cycles`).
  A fundamental at or above `nyquist_hz`, given
  or detected at that bin, is refused, as is one below 1 cycle of the record
  (3 under `hann`). On an even-length rectangular record a fundamental
  that rounds to the Nyquist bin is also refused. Its positive and negative
  frequencies overlap there, so its measured power depends on phase.
  Under `rectangular`, a fundamental or harmonic off a bin whose
  negative-frequency image would move its reading by more than about 0.8 %
  (near Nyquist) has that image solved for and removed: its `amplitude` and
  power are what its bin would hold from the tone alone. Such a tone within
  a quarter cycle of the record below `nyquist_hz`, or above it and rounding
  to the last bin, cannot be resolved, and the whole measurement is
  `invalid_measurement`, naming the harmonic. This treatment is for the
  fundamental and harmonics; a non-harmonic spur there is read from its bin
  and depends on phase.
- **Taper.** `--taper rectangular` (the default) leaves the record as it is:
  its kernel is one bin wide, so every harmonic is its own bin and DC is bin
  0. `--taper hann` multiplies the record, after its mean is removed, by
  `0.5 (1 − cos 2πn/N)`: the kernel is three bins wide, so each harmonic is
  its bin and the two beside it, DC is bins 0 and 1, and a tone within two
  bins of a harmonic merges with it; the fundamental must lie at bin 3 or
  above, and it and its harmonics two bins below the last: a tone higher than
  that overlaps its own negative frequency, so as a fundamental it is refused
  and as a harmonic it counts as noise. The hann taper leaks less on a
  fractional number of cycles.
- **Harmonics.** For each harmonic `k f0` up to the Nyquist frequency, the
  report gives `n`, the nearest `bin`, `hz`, peak `amplitude` and
  `phase_rad`. Amplitude comes from the assigned bin power and can be
  reduced by leakage for off-bin tones. Phase is the phase of the cosine at
  `t0` at the listed frequency. For an off-bin harmonic, it comes from
  fitting a sinusoid at that frequency to the nearest bin and its neighbours.
  An unidentifiable off-bin phase is `"NaN"`. The sine phase used by ngspice
  `fourier` is 90° more after converting to degrees. A rectangular harmonic
  at Nyquist has one bin, so its amplitude is the square root of its power.
  `--limit` (1000) bounds the list, and `truncated` is `true` when
  `harmonic_count`, the harmonics below Nyquist, is more; the figures cover
  them all. A rectangular harmonic exactly at Nyquist in an odd-length record
  has no bin of its own and is refused as `invalid_measurement`. A harmonic
  above Nyquist is not followed to its alias: it counts
  as noise.
- **Figures.** Every ratio is of powers, in decibels, and `enob` is
  `(sinad_db − 1.76) / 6.02`. A ratio whose denominator is zero is
  `"Infinity"` or `"-Infinity"`, and `"NaN"` when the signal has no power
  either. Amplitudes and powers are reported in signal units and squared
  signal units. The ratios use scaled powers, so they still work when a
  reported power is too large or too small for a floating-point number.
  A Hann spur must have a bin group free of DC and harmonics. Away from
  Nyquist, its central bin must be a local peak.
  At Nyquist this group is the endpoint and its one neighbour, and the
  spur's amplitude is the square root of their combined power. Other
  Hann spur peaks in the last two bins use a sinusoidal fit to account for
  overlap with their negative-frequency image. On an odd-length record a
  tone in the final bin can tie its neighbour. A fit that explains the bins
  can identify the tone even in this case. The fitted power determines the
  spur's rank, amplitude and SFDR. Where the images overlap, `noise_power`
  counts the fitted tone once plus the residual power in its bins. This
  keeps the SNR and SINAD of an isolated on-bin spur independent of phase.

| Field | Definition |
| ----- | ---------- |
| `dc` | the mean of the record |
| `signal_power` | the power of the fundamental's bins |
| `harmonic_power` | the power of every harmonic from the second up |
| `noise_power` | the power of every bin that is neither DC nor a harmonic: noise and tones that are no harmonic |
| `spur` | the largest isolated component other than DC and the fundamental: `bin`, `hz`, `amplitude`, and `harmonic`, the harmonic it is or `null`; `null` when no such component with nonzero power is isolated |
| `thd_db` | harmonic power over signal power |
| `snr_db` | signal power over noise power |
| `sinad_db` | signal power over harmonic and noise power |
| `sfdr_db` | signal power over the spur's power |
| `enob` | effective bits from `sinad_db` |

An ideal quantizer's 6.02 N + 1.76 dB is the ratio of its signal to all of
its quantization error, which is `sinad_db` here: coherent with the signal,
the error lies in the harmonics, and the part above Nyquist in the noise.
`tests/spectrum.rs` and the unit tests of [`spectrum.rs`](src/spectrum.rs)
check the amplitudes and phases of a sum of tones to 10⁻¹², the figures
against the component powers, the error estimate against the observed
interpolation error, SINAD of an ideally quantized full-scale sine within
0.2 dB of the formula for 8, 10 and 12 bits, the same clocked word in a VCD
and an FST, and the nine harmonics of the fixture against ngspice.

- **Platforms.** The transform is `rustfft`, which chooses its kernels by
  target: AVX with fused multiply-adds on x86_64, NEON on arm64, so sums are
  rounded in another order. The same query gives the same bytes on one
  platform; between x86_64 and arm64 the figures can differ in their last
  digits, at the level of 10⁻¹⁵ relative. Compare spectra with a tolerance.

### Gain, bandwidth and stability margins

`ac` measures a frequency response: a signal of an AC plot, divided by a
reference of the same plot when one is named, against the plot's frequency
scale. It reads a rawfile plot whose first variable is of kind
`frequency`; the imaginary part of that scale is ignored, as ngspice never
sets it. The library form is [`wavequery::ac`](src/ac.rs).

    wq ac tests/fixtures/ac_corner_ascii.raw --signal 'v(out)'
    {"format":"raw","file":"tests/fixtures/ac_corner_ascii.raw","plot":{"index":0,"plotname":"AC Analysis"},"scale":{"name":"frequency","kind":"frequency"},"signal":"v(out)","reference":null,"loop_gain":"inverted","limit":1000,"points":151,"start":1.0,"end":1000.000000000011,"gain":{"at":1.0,"db":-0.00017144920495022439,"phase_deg":-0.3599952627020995,"reason":null},"peak":{"at":1.0,"db":-0.00017144920495022439,"phase_deg":-0.3599952627020995,"reason":null},"bandwidth":{"level_db":-3.010471405844762,"lower":{"at":null,"edge":null,"reason":"below_sweep"},"upper":{"at":159.1474109161303,"edge":"falling","reason":null},"hz":null,"reason":"below_sweep"},"phase_margin":{"unity_hz":null,"deg":null,"reason":"no_unity_crossing"},"gain_margin":{"phase_crossover_hz":null,"db":null,"reason":"no_phase_crossover"},"unwrap":{"max_step_deg":1.3189336439649537,"half_turns":0},"edges":[{"at":159.1474109161303,"edge":"falling"}],"unity_crossings":[],"truncated":false}

The fixture is an RC low-pass with its corner at `1 / (2πRC)` = 159.155 Hz,
sampled at 50 points per decade. `wq ac` finds the corner at 159.147 Hz,
within the interpolation bound of the grid (below), as the upper half-power
edge; the sweep starts in the passband, so there is no lower edge to
measure and no bandwidth, and the response never reaches 0 dB, so there is
no phase margin. Each missing measurement says why.

**Reproducibility.** The same build on the same input prints the same
bytes, in the same order. Across CPU architectures the numbers are not
bit-for-bit: interpolated frequencies and what is read at them
(`edges[].at`, `bandwidth`, `unity_crossings`, `phase_margin`,
`gain_margin`, `gain` between samples), and every dB and phase value, come
from the platform math library, so their last digits can differ. Compare
them with a tolerance (the example above holds to `1e-12`, relative, or
absolute below 1). `start`, `end`, `peak.at`, and `gain.at` are taken from
the samples or the request and are exact.

**Units and quantities.** Frequencies are in Hz, gains in dB
(`20·log10|T|`), phases in degrees. The phase is that of the response
`T = signal / reference`, or of the signal alone, unwrapped across the
sweep from the first sample, as `atan2` gives it: a measured loop gain
starts near ±180°, a textbook one near 0°.

**Interpolation.** Between adjacent samples the gain in dB and the
unwrapped phase in degrees are linear in `ln f`: a level crossing, and the
other curve there, are interpolated on the same segment. A request at a
sample returns that sample. Nothing is extrapolated past the first or the
last sample: `gain` at a frequency outside `[start, end]` is `null` with
reason `outside_sweep`. With samples `h` apart in `ln f`, a curve is
interpolated within `h²/8` of its second derivative, and a crossing moves by
that over the slope there: for a one-pole corner, whose dB curve has both
equal to `10/ln 10`, within `h²/8` in `ln f`, which is 0.04 Hz here. Near a
sharp resonance the phase moves fast, and the phase at an interpolated
crossing is only as good as that bound.

**Ties and exact hits.** The peak is the sample with the greatest gain, the
first of equal ones in sweep order. A sample exactly at a level counts as
above it, as in `crossings`: a sweep that starts at 0 dB and falls has a
unity crossing at its first sample, and one that ends exactly at 0 dB has
none there. An unwrapped phase step of exactly half a turn has two equally
valid unwraps; it is taken as `+180°` and counted in `unwrap.half_turns`.

**Unwrapping.** The phase is unwrapped assuming the true phase changes by
less than half a turn between adjacent samples; `unwrap.max_step_deg` is
the largest step the samples show, so a value near 180° means the unwrap
rests on samples too far apart to be trusted. Samples alone cannot show a
full turn hidden between two of them: a sweep with fewer than about three
samples per turn of phase can unwrap onto the wrong branch, and nothing in
the data says so.

**Half-power edges and bandwidth.** The half-power level is the peak less
`10·log10 2` dB, 3.0103 dB. `edges` lists every crossing of it in frequency
order, `rising` or `falling`. The **passband** is the stretch around the
peak above the level: `bandwidth.lower` is the last edge below the peak and
`bandwidth.upper` the first edge above it. `bandwidth.hz` is
`upper.at − lower.at`; when an edge is outside the sweep, because the sweep
starts or ends above the level, that edge is `null` with reason
`below_sweep` or `above_sweep`, and `hz` is `null` naming the first missing
edge in frequency order. A low-pass swept from its passband therefore has
an upper edge and no bandwidth: read `upper.at` for its corner.

**Margins.** `unity_crossings` lists every crossing of 0 dB with the
unwrapped phase and the phase margin there; the first in frequency order
gives the scalar `phase_margin`, so `phase_margin.deg` equals
`unity_crossings[0].phase_margin_deg`. The **phase margin** is the
unwrapped phase at that crossing less the nearest multiple of 360° of the
critical phase, so it lies in `[-180°, 180°)`: positive while the loop is
stable, negative once the phase has passed the critical axis. The
**phase crossover** is the first frequency at which the phase reaches the
critical axis, and the **gain margin** there is the negative of the gain in
dB: positive while stable. Without a crossing the measurement is `null`
with reason `no_unity_crossing` or `no_phase_crossover`, and every other
measurement stands.

**Loop-gain sign convention.** `--loop-gain` names where the loop is
critical, which the samples cannot tell:

- `inverted` (the default): the response was measured around a break in a
  negative-feedback loop and comes back inverted. Its phase starts near
  ±180° and the loop is critical where it reaches 0°, modulo 360°: the
  phase margin is the phase at unity gain.
- `direct`: the response is the loop gain with the inversion removed, as a
  textbook loop gain or a Tian or Middlebrook probe gives it. Its phase
  starts near 0° and the loop is critical where it reaches −180°, modulo
  360°: the phase margin is 180° plus the phase at unity gain.

The wrong convention is loud: a textbook loop gain read as `inverted` has
a phase margin near −180° and a gain margin at its first sample.

**Limit.** `--limit` (1000) cuts `edges` and `unity_crossings` each;
`truncated` is `true` when either was cut. Every scalar, from `gain` to
`gain_margin`, covers the whole sweep whatever the cap.

| Field | Definition |
| ----- | ---------- |
| `signal`, `reference` | the response is `signal` divided by `reference`; `reference` is `null` when the signal is taken alone |
| `loop_gain` | the convention in force |
| `points`, `start`, `end` | the number of samples and the sampled frequency range in Hz |
| `gain` | `{at, db, phase_deg}` at `--at` Hz or the lowest sampled frequency; `db` and `phase_deg` are `null` with `reason` `outside_sweep` for a frequency the sweep does not hold |
| `peak` | `{at, db, phase_deg}` of the sample with the greatest gain |
| `bandwidth.level_db` | the half-power level: the peak less 3.0103 dB |
| `bandwidth.lower`, `bandwidth.upper` | `{at, edge}` of the bounding edges, or `null` fields with `reason` |
| `bandwidth.hz` | the width between the edges, or `null` with `reason` |
| `phase_margin` | `{unity_hz, deg}` at the first unity crossing, or `null` with `reason` |
| `gain_margin` | `{phase_crossover_hz, db}` at the first phase crossover, or `null` with `reason` |
| `unwrap` | `max_step_deg`, the largest phase step between adjacent samples, and `half_turns`, the adjacent pairs exactly half a turn apart |
| `edges[i]` | `{at, edge}` of a half-power crossing, in frequency order |
| `unity_crossings[i]` | `{at, edge, phase_deg, phase_margin_deg}` of a 0 dB crossing, in frequency order |

### Comparing two files

    wq diff <reference> <candidate> [--signals a,b | --map ref,cand ... | --map-file path]
            [--align-ref name,edge,n --align-cand name,edge,n] [--edge-tol fs | --time-tol fs]
            [--abs-tol v] [--rel-tol r] [--start t0] [--end t1] [--limit n]

The exit status is the verdict: **0** when the candidate matches, **3** when it
differs. The document is printed on stdout in both cases. `--format` and
`--plot` apply to both files, so `--plot` selects the same index or name in
each. Compare any pairing of VCD and FST traces, or two SPICE rawfiles.
The comparison rules are those of the
[`wavequery::diff`](src/diff.rs) library.

- **Tolerances** are 0 unless given. Two real or complex samples match when
  `|a - b| <= abs_tol + rel_tol * max(|a|, |b|)`. Simulator output written in
  ASCII and in binary need not agree to the last bit, so give a small
  `--rel-tol` such as `1e-9`.
- **VCD and FST:** by default every declaration of both files is compared
  at physical times. Each file needs a timescale, and they may differ. `--time-tol` is **in
  femtoseconds** (`2000000` is 2 ns) and drops any disagreement that lasts no
  longer than it, which includes an edge moved by that much and a short glitch.
  `--start` and `--end` do not apply.
- **Rawfiles:** every variable plotted against the scale is compared, linearly
  interpolated, at the sample coordinates of both plots. The scale (the first
  variable) is the axis, not a compared variable, and both plots must name it
  alike. `--start` and `--end` narrow the range, in the units of the scale.
  Alignment, signal maps and the digital timing tolerances require VCD or FST.
- A signal that only one side has is a difference, of kind `missing` (only in
  the reference) or `extra` (only in the candidate). A signal named by
  `--signals` that neither side has is `unknown_signal`. A name that two
  signals of one file share is `ambiguous_signal` when both files have it,
  never resolved to the first of them.
- Selecting a variable-length string or a port with skipped values on either side
  returns `unsupported`. Use `--signals` to compare bit or numeric signals.

**Only the shared range is compared**, and `range` states it. Data outside it
does not affect the verdict, so a candidate that ends early can pass: compare
`range` with the `end_fs`, or `start` and `end`, of each file. A VCD range is
half-open and ends at the earlier last timestamp, so a **VCD difference first
appearing at the last compared tick is not detected**.

**Names** are escaped so that `--signals`, a comma-separated list, takes any
name `diff` prints. A comma in a name is `\,`. A VCD name also escapes each
literal dot, bracket and backslash in a scope or reference name with a
backslash (`top.sub\.clk` is the signal `sub.clk` of `top`), unlike `wq
signals`; bit ranges are as usual (`top.bus[3:0]`). A rawfile name escapes a
backslash as `\\`. `#<n>` is not accepted, because an index need not mean the
same signal in both files.

`signals` holds a mismatch count for each compared name, in name order, and
`mismatches` the differences ordered by name, then time. `--limit` cuts each of
the two lists; `signal_count` and `total_mismatches` stay exact, and
`truncated` is true when either list is cut.

#### Comparing a capture with a simulation

For an analyzer that samples every 10 ns, align the first rising reset edges
and allow one sample period (10,000,000 fs) of uncertainty on each data change.

    wq diff simulation.vcd capture.vcd \
        --align-ref top.reset,rising,1 --align-cand cap.D0,rising,1 \
        --map top.ready,cap.D1 --map top.valid,cap.D2 --edge-tol 10000000

Each marker names a one-bit logic signal in its own file. Choose `rising`,
`falling` or `either` and a one-based occurrence. The final write at each tick
counts. A change into `1` is rising and a change into `0` is falling,
including changes from `x` or `z`. The first write and changes into `x` or
`z` do not count. If reset rises at 20 ns in the simulation and 60 ns in
the capture, the report gives `"shift_fs":-40000000`. Add that shift to each
capture time to read it on the simulation axis. Both `end_fs` fields, the
half-open overlap in `range`, and all mismatch windows use that axis. Values
already in force at the start of the overlap carry into the comparison.

A map selects exactly the listed pairs. Results use the reference names.
Each name must resolve in its own file and may occur only once on its side.
Markers can be outside the map. For a longer map, pass `--map-file channels.json`
with an array of pairs, for example
`[["top.ready","cap.D1"],["top.valid","cap.D2"]]`. Use the names as `diff`
prints them, with ordinary JSON string escaping in a file. Choose one of
`--signals`, repeated `--map`, or `--map-file`.

`--edge-tol` walks the changes in the overlap in order. An initial write at
the overlap start sets the starting value. A change there from an earlier
value can pair with a sampled edge. If the next two changes reach equal values
within the tolerance (inclusive), they count as one pair at the earlier
time. Otherwise the earlier change takes effect at its own time. Repeated
writes of the same value do not introduce changes. Each change pairs at
most once, so a pulse present on one side only is reported even if it lasts
less than one sample. `--time-tol` can suppress that pulse by discarding the
whole disagreement interval. Choose one tolerance mode.

With `--edge-tol`, each listed signal has a `max_edge_offset_fs`. This is
the aligned candidate time minus the reference time for the pair farthest
apart. A positive value means the capture lagged. Ties keep the first pair,
and a signal with no pairs reports `null`. A growing clock offset is
measured after the fixed marker shift.

#### Example diff report

    wq diff good.vcd bad.vcd
    {"format":"vcd","reference":{"format":"vcd","file":"good.vcd","timescale":{"magnitude":1,"unit":"ns"},"end_fs":40000000},"candidate":{"format":"vcd","file":"bad.vcd","timescale":{"magnitude":1,"unit":"ns"},"end_fs":40000000},"pass":false,"time_tol_fs":0,"abs_tol":0.0,"rel_tol":0.0,"range":{"start_fs":0,"end_fs":40000000},"limit":1000,"signal_count":1,"total_mismatches":1,"signals":[{"name":"top.clk","mismatches":1}],"mismatches":[{"signal":"top.clk","kind":"value","start_fs":10000000,"end_fs":12000000}],"truncated":false}

A VCD interval is half-open. Its `kind` is `value`, `undefined` (only one side
has written the signal yet), `missing`, `extra`, `kind` (real against logic) or
`width`, which adds `expected_width` and `actual_width`; the last four have a
`null` interval.

A rawfile document gives each side its `plot` and `scale`. A rawfile interval
is inclusive, from the first to the last failing sample coordinate:

    wq diff tests/fixtures/ac_ascii.raw tests/fixtures/ac_binary.raw --rel-tol 1e-9
    {"format":"raw","reference":{...},"candidate":{...},"pass":true,"abs_tol":0.0,"rel_tol":1e-9,"range":{"start":1.0,"end":100.0},"limit":1000,"signal_count":3,"total_mismatches":0,"signals":[{"name":"i(v1)","mismatches":0},{"name":"v(in)","mismatches":0},{"name":"v(out)","mismatches":0}],"mismatches":[],"truncated":false}

### Errors

A failed query prints nothing on stdout and one diagnostic on stderr, then
exits nonzero:

    {"error":{"code":"unknown_signal","message":"no VCD signal named `top.nope` in `counter.vcd`"}}

| Exit | Code | When |
| ---- | ---- | ---- |
| 2 | `invalid_arguments` | the command line is not a valid request |
| 2 | `cannot_read_file` | the file cannot be opened or read |
| 2 | `undetectable_format` | the file does not open like any of the three formats |
| 2 | `invalid_vcd`, `invalid_fst`, `invalid_raw` | the reader rejects the file |
| 1 | `unknown_plot`, `ambiguous_plot` | no plot, or more than one, has that name |
| 1 | `unknown_signal`, `ambiguous_signal` | no signal, or more than one, has that name |
| 1 | `unsupported` | the verb or option does not apply to this format: `transitions` or `sample` on a rawfile, a multi-bit or `real` clock, `--plot` on a VCD or an FST file, `--scope` on a rawfile; `diff` on a VCD and a rawfile, on a VCD or an FST file without a timescale, on plots that differ in scale name or in real against complex, `--time-tol` on rawfiles, `--start` or `--end` on VCD and FST; `period` on a vector or `event`, on a plot without a time scale, or with `--threshold` or `--hysteresis` on a one-bit signal; `ac` on a VCD or an FST file, or on a plot whose scale is not of kind `frequency`; `spectrum` on a file without a time scale, or with `--clock` on a rawfile |
| 1 | `not_a_real_signal`, `complex_signal` | `crossings`, `measure`, `integrate` or `slew` on logic values; those or `period` on complex samples; `spectrum` on logic values without `--clock`, or on complex samples |
| 1 | `invalid_window` | `--start` is after `--end`, a `measure`, `integrate` or `slew` window leaves the sampled range, `diff` has no range to compare, a `spectrum` window starts before the first sample or ends more than an interval past the last, or holds no clock edge, or `ac` reads a plot without samples |
| 1 | `invalid_waveform` | the samples are not a function of time: not finite, or two at one coordinate; or `ac` reads a frequency that is not positive, a sample that is not finite, a zero reference, or a response that is zero or overflows; or a `spectrum` word sampled on a clock is unknown at an edge |
| 1 | `coordinate_precision` | a VCD sample, window bound, or large interpolated time loses precision in `crossings`, `measure`, `integrate`, `slew` or `period`, or a `spectrum` clock edge or window bound loses precision |
| 1 | `invalid_measurement` | a level or width of a measurement is not finite, a width is negative, or the levels or fractions of `slew` are out of range or order; or a `spectrum` record is constant, holds fewer than 16 or more than 1048576 points, or its given fundamental is not positive, at or above Nyquist, or too low for the taper, or its fundamental is too close to Nyquist for the chosen taper. For `diff`, the marker must be a one-bit logic signal with the requested edge occurrence |
| 2 | `cannot_write_output` | stdout cannot take the document |

Exit status 0 means the document on stdout answers the query. `diff` exits 3,
with its document on stdout and nothing on stderr, when the traces differ.

### Checking traces against assertions: `assert`

    wq assert <manifest> [--limit <n>] [--max-events <n>]

`wq assert` runs an assertion manifest: a JSON file that names the traces to
check and the ordered checks to run on each, for a regression script. The
manifest, the checks and the report are those of the library's
[`wavequery::assert`](src/assert.rs); this page summarises them.

- **Targets** are files, or directories swept for `.vcd`, `.fst` and `.raw`
  files directly inside them. The contents decide the reader, and a rawfile
  contributes one trace per plot.
- **A relative path in a manifest is taken from the manifest's own directory**,
  whichever directory `wq` runs from; an absolute path is taken as it is.
  `trace_path` spells each path as it was resolved, so it carries the
  directory prefix of the manifest's own path on the command line.
- **Digital checks** (`equals`, `no_x_z`, `activity`) read a VCD or an FST
  trace and name signals as `wq signals` spells them. **Analog checks** (`bounds`,
  `overshoot`, `settling`, `crossings`, `delay`, `mean`, `rms`) measure a
  real rawfile plot, and a pair when `with` names a second variable of the
  plot: `signal` minus `with`, or their mean with `"combine": "mean"`, as
  exact as the `--minus` and `--mean` of the verbs. A `delay` check pairs
  each side with `from_with` and `to_with`, each with its own `from_combine`
  or `to_combine`; a `combine` without its `with` is invalid. A failure
  record repeats `with` and `combine`, and its samples list both variables.
  **Frequency-response checks** (`gain`, `bandwidth`,
  `phase_margin`, `gain_margin`, `unity_frequency`) measure an AC plot with
  `wq ac`'s arithmetic, below.
  **Timing checks** (`period`, `eye`, `slew`, `margin`) and the **`activity`** check
  are described below.
  **`diff`** compares with a reference file, whose `reference` path
  resolves like a target path. An unknown key, an unknown check kind or a
  value that makes no sense makes the manifest invalid.
- **The report** counts the checks, then lists one record per failed check
  and per error, in trace path, plot and manifest order. A failure carries
  the counterexample: `at`, `expected`, `actual` and the `window` it was
  found in, with up to `max_events` samples around it. An error carries a
  `reason` and a `message`. If a check selects a variable-length string or a
  signal with skipped values, `diff`, `no_x_z`, `equals` and `activity` record
  an `unsupported` error. This also applies to the clock of an `equals`
  check. `pass` is `true` only when
  nothing failed, no check went unevaluated and at least one trace was found.
  The report includes `"nine_value":true` when any target or diff reference
  contains mapped `std_logic` values, even when all checks pass.

`tests/fixtures/assert.json` checks the pulse of `tran_ascii.raw` and its RC
output from 3 µs on:

    {
      "targets": [{ "source": "files", "paths": ["tran_ascii.raw"] }],
      "assertions": [
        { "id": "vin_drives_high", "kind": "bounds", "signal": "v(in)", "min": 0.99, "start": 3e-6 },
        { "id": "vout_follows", "kind": "bounds", "signal": "v(out)", "min": 0.9, "start": 3e-6 }
      ]
    }

    wq assert tests/fixtures/assert.json
    {"pass":false,"total_traces":1,"total_assertions":2,"passed":1,"failed":1,"errored":0,"total_records":1,"truncated":false,"records":[{"status":"failed","trace_path":"tests/fixtures/tran_ascii.raw","plot_index":0,"assertion":"vout_follows","signal":"v(out)","reason":"below_min","at":3e-6,"expected":0.9,"actual":0.0024968342718414854,"window":{"start":3e-6,"end":3.100000000000002e-6},"samples":[{"at":3e-6,"signal":"v(out)","value":0.0024968342718414854},{"at":3.100000000000002e-6,"signal":"v(out)","value":0.002596580598561234}],"truncated":false}]}

The input is high by then, but with a 1 ms time constant the output has
reached only 2.5 mV: `vout_follows` fails at the first sample of its window,
and the record shows that sample and the next one.

**Integral checks** use the same signed integral and average as `wq integrate`
on a real rawfile plot or a real VCD or FST signal. Set `quantity` to
`integral` (the default) or `average`. The optional `times`, `negate`,
`start` and `end` match the command-line options. Supply at least one
inclusive limit, `min` or `max`. A delivered energy budget of 5 nJ over
the first 5 µs of the transient fixture is written as

    {"id":"supply_budget","kind":"integral","signal":"i(v1)","times":"v(in)","negate":true,"end":5e-6,"max":5e-9}

The check compares the exact result to each bound. A failure reports the
rounded `actual`, the full measurement window, the `integration` options and a
bounded sample of the original operands. A rounded `actual` can equal the
limit it just crossed.

**Frequency-response checks** read a plot whose scale is of kind
`frequency`, as `wq ac` does: `signal` divided by `reference` when one is
named, interpolated in the logarithm of frequency, with the phase
unwrapped. Each names at least one of `min` and `max`, and the measured
value outside them is a failure whose record carries the frequency it was
taken at and the complex samples either side of it:

- `gain` is the gain in dB at `at` Hz, the lowest sampled frequency when
  `at` is absent. `at` must be above zero.
- `bandwidth` is the width in Hz between the half-power edges around the
  peak of the sweep, `upper.at − lower.at` as `wq ac` reports them. A sweep
  that starts or ends above the half-power level holds only one of its
  edges, and the width cannot be evaluated from it: the check **errors**
  with reason `unavailable` rather than passing on a partial band. A
  low-pass swept from its passband is such a sweep; check its corner with
  `gain` at a known frequency instead.
- `phase_margin` is the phase margin in degrees at the first crossing of
  0 dB, under `loop_gain`: `inverted` (the default) for a response
  measured around a loop break, `direct` for one with the inversion
  removed, as [`wq ac` names them](#gain-bandwidth-and-stability-margins).
- `gain_margin` is the gain margin in dB at the first phase crossover,
  where the phase reaches the critical axis, under `loop_gain` as
  `phase_margin` takes it: `gain_margin.db` as `wq ac` reports it.
- `unity_frequency` is the frequency in Hz of the first crossing of 0 dB,
  `phase_margin.unity_hz` as `wq ac` reports it. It takes `loop_gain` for
  parity with `phase_margin`; the crossing does not depend on it.

A measurement the sweep does not hold is an **error** with reason
`unavailable` and exit status 1, never a pass: a `gain` frequency outside
the sweep, a `bandwidth` without both edges, a `phase_margin` or a
`unity_frequency` without a unity-gain crossing, or a `gain_margin` without
a phase crossover. A plot whose scale is not a frequency makes them
`unsupported`, and a zero reference sample or a non-positive frequency
`invalid_waveform`.

    { "id": "corner", "kind": "gain", "signal": "v(out)", "at": 159.15494309189535, "min": -3.2, "max": -2.8 }
    { "id": "band", "kind": "bandwidth", "signal": "v(out)", "reference": "v(in)", "min": 9e4, "max": 1.1e5 }
    { "id": "stable", "kind": "phase_margin", "signal": "v(fb)", "reference": "v(inj)", "min": 45 }
    { "id": "damped", "kind": "gain_margin", "signal": "v(fb)", "reference": "v(inj)", "min": 10 }
    { "id": "fast", "kind": "unity_frequency", "signal": "v(fb)", "reference": "v(inj)", "min": 1e6 }

**Timing checks** gate on the numbers of `wq period`, `wq eye`, `wq slew` and
`wq margin`, measured by the same code.

    { "id": "clock", "kind": "period", "signal": "top.clk", "min_freq_hz": 9e7, "max_cycle_to_cycle_jitter": 1 }
    { "id": "edges", "kind": "slew", "signal": "v(out)", "low": 0.0, "high": 1.0, "max": 2e-9 }
    { "id": "receiver", "kind": "eye", "signal": "v(p)", "with": "v(n)", "ui": 1e-9, "min_height": 0.3, "min_width": 5e-10 }
    { "id": "captured", "kind": "margin", "signal": "top.d", "clock": "top.clk", "min_setup": 2, "min_hold": 1 }

| Kind | Reads | Options | Bounds (at least one) |
| ---- | ----- | ------- | --------------------- |
| `period` | one-bit and real VCD/FST signals, transient `.raw` | `signal`, `with`, `combine`, `edge` (`rising` default, `falling`), `threshold` and `hysteresis` (real only), `start`, `end` | `min_period`, `max_period`, `min_freq_hz`, `max_freq_hz`, `min_duty_cycle`, `max_duty_cycle`, `max_jitter_stddev`, `max_cycle_to_cycle_jitter`, `min_periods` |
| `eye` | real VCD/FST data, transient `.raw` | `signal`, `ui`, `phase`, `clock`, `with`, `combine` | `min_height`, `min_width` |
| `slew` | real VCD/FST variables, `.raw` | `signal`, `with`, `combine`, `edge` (`either` default), `low` and `high` (together), `low_fraction` 0.1, `high_fraction` 0.9, `start`, `end` | `min`, `max`, `min_count` |
| `margin` | VCD/FST | `signal` (data), one-bit `clock`, `edge` (`rising` default), `start`, `end` (ticks) | `min_setup`, `min_hold` (ticks) |

A value equal to its bound passes.

- `eye` uses the [serial eye measurement](#serial-eye). A closed eye fails
  with `eye_closed` even for zero minima. An open eye below a bound fails
  with `eye_too_low` or `eye_too_narrow`. The height evidence spans the two
  limiting samples and the width evidence spans the complete bits. Bounds
  are compared before rounding the reported openings. An unmeasurable eye
  errors with `unavailable` and the measurement reason.
- `period`: `min_period` and `max_period` apply to every period, in ticks of a
  VCD or FST trace and scale units of a rawfile. The frequency bounds apply to
  1 / the mean period and need a time scale, the duty cycle bounds to the high
  time over all paired periods, and `max_cycle_to_cycle_jitter` to each pair
  of adjacent periods. No period spans an `x` or `z` stretch.
- `slew`: every complete transition is checked. One pairs a crossing of the
  far threshold with the latest crossing of the near one since the previous
  far crossing in that direction, so ringing that does not return past the
  near threshold starts no new transition. The first is the one `wq slew`
  prints. Without `low` and `high` the levels are the values at the window
  ends; if those give no step (a periodic signal that ends where it began),
  the check errors with `unavailable`.
- `margin`: every clean clock edge is checked (a change from `x` or `z` is not
  one). Where `wq margin` prints `null`:

  | `wq margin` | The check |
  | ----------- | --------- |
  | data `x`, `z` or not yet written at the edge | fails, `unknown_at_edge` |
  | no data change after the edge, trace reaches `min_hold` past it | hold holds |
  | no data change after the edge, trace ends sooner | fails, `hold_unobserved` |

  A change to `x` or `z` is a data change, so one inside a required setup or
  hold interval fails.

Timing checks require observations. Fewer periods than `min_periods` or
transitions than `min_count` (both one when absent) is a failure. A duty cycle
bound without a paired period, a cycle-to-cycle bound without two adjacent
periods (when nothing else failed) and a `margin` window without a clean clock
edge are errors. `margin` on a rawfile, frequency bounds without a time scale
and `threshold` on a one-bit signal are `unsupported`.

**The `activity` check** gates on the numbers of
[`wq activity`](#switching-activity), measured by the same code, on a scalar or
vector logic signal of a VCD or an FST trace. `start` and `end` are ticks,
defaulting to the whole trace.

    { "id": "gated", "kind": "activity", "signal": "top.gated_clk", "start": 100, "max_changes": 0 }
    { "id": "exercised", "kind": "activity", "signal": "top.bus[7:0]", "min_bit_rising": 1, "min_bit_falling": 1, "max_x_dwell": 0 }

It names at least one bound, and a value equal to its bound passes. A
`min_changes` above `max_changes`, or `min_known_toggles` above
`max_known_toggles`, makes the manifest invalid.

| Bound | Holds | Reason when it does not |
| ----- | ----- | ----------------------- |
| `min_changes`, `max_changes` | value changes, zero-width ones included | `too_few_changes`, `too_many_changes` |
| `max_zero_width` | changes replaced at their own tick | `too_many_zero_width` |
| `min_known_toggles`, `max_known_toggles` | rising plus falling edges over every bit | `too_few_toggles`, `too_many_toggles` |
| `min_distinct_values` | distinct values, counted as far as the bound, past 1024 too | `too_few_distinct_values` |
| `min_bit_rising`, `min_bit_falling` | edges of each bit | `too_few_bit_rises`, `too_few_bit_falls` |
| `max_x_dwell`, `max_z_dwell` | ticks each bit spends at `x`, at `z` | `x_dwell_too_long`, `z_dwell_too_long` |

A failure carries `expected` and `actual`, and for a per-bit bound the `bit`,
the least significant being 0. Records list the signal's bounds in the order
of the table, then each bit's. The samples are writes of the signal, after the
value held before them, including those replaced at their own tick: from the
first change to the last for a maximum on changes or toggles, at the first
zero-width change for `max_zero_width`, over the stretch that takes the bit's
cumulative dwell above its bound, and over the window for a minimum. For a
dwell failure, `at` is the start of that stretch and `actual` counts all ticks
in the state across the requested window.

`max_zero_width` sees only glitches without duration: a pulse one tick or more
wide is two ordinary changes. A signal without a value is `x`, so `max_x_dwell`
counts the time before its first write; a window without duration has no dwell.
A `real` variable, an `event`, a variable-length string, a variable with skipped
values and a rawfile plot are `unsupported`. The check supports up to 65,536 bits per
signal. Wider declarations produce an `unsupported` record. A reversed window
or one past the last timestamp is an `invalid_window` error of the check.

- **Limits.** The manifest bounds the report with `max_records` (1000),
  `max_counterexamples` per failing check on a trace (16) and `max_events`
  samples per window (16). `--limit` and `--max-events` replace the first and
  the last of these from the command line. Every count stays exact: a record
  list that was cut says `"truncated":true`, and so does a window that was
  cut, on its record.
- **Exit status.** A script keeps the three outcomes apart:

  | Status | Outcome |
  | ------- | ------- |
  | 0 | **Passed.** Every check held on every trace, and at least one trace was found. |
  | 1 | **Could not be checked.** A check could not be evaluated (a signal no trace has, a check that does not apply to the trace), a trace or a directory could not be read, or the targets name no trace. The report on stdout says which. A run with both a failure and an error has this status too: its failures are not a complete verdict. |
  | 2 | The command line is at fault, or the manifest cannot be read or is not valid. One JSON diagnostic on stderr, `cannot_read_file` or `invalid_manifest`; nothing on stdout. |
  | 3 | **At least one check failed** and nothing went wrong. The counterexamples are on stdout. |

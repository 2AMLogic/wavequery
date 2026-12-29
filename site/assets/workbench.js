/* wavequery.2amlogic.com interactive workbench controller & SVG oscilloscope.
 * Zero external JS libraries. All parsing, analog math, and trace diffing execute
 * inside wavequery_wasm.wasm (compiled from pure-std Rust).
 */
(function () {
  "use strict";

  const SVG_NS = "http://www.w3.org/2000/svg";
  const WASM_URL = new URL("./assets/wasm/wavequery_wasm.wasm", window.location.href).href;

  // --- Deterministic Synthetic Hardware Waveform Presets ---

  function buildSpiGlitchVcd() {
    const lines = [
      "$date 2026-12-24T02:00:00Z $end",
      "$version wavequery synthetic SPI peripheral capture $end",
      "$comment 3-byte burst (0xA5, 0x3C, 0x7E) with 200ps combinational hazard on byte-0 boundary $end",
      "$timescale 100ps $end",
      "$scope module tb $end",
      "$scope module spi_phy $end",
      "$var wire 1 ! cs_n $end",
      "$var wire 1 \" sclk $end",
      "$var wire 1 # mosi $end",
      "$var tri 1 $ miso $end",
      "$var logic 5 % bit_cnt [4:0] $end",
      "$var reg 8 * shift_reg [7:0] $end",
      "$var reg 8 & rx_byte [7:0] $end",
      "$var wire 1 ' fault_glitch $end",
      "$upscope $end",
      "$upscope $end",
      "$enddefinitions $end",
      "$dumpvars",
      "1! 0\" 0# z$ b00000 % b00000000 * bx & 0'",
      "$end",
      "#14 b00000000 &",
      "#20 0!"
    ];

    const txBytes = [0xa5, 0x3c, 0x7e];
    const misoBytes = [0x5a, 0xc3, 0x81];
    let shiftVal = 0;

    for (let i = 0; i < 24; i++) {
      const byteIdx = i >> 3;
      const bitInByte = 7 - (i & 7);
      const mosiBit = (txBytes[byteIdx] >> bitInByte) & 1;
      const misoBit = (misoBytes[byteIdx] >> bitInByte) & 1;
      const tSetup = 28 + i * 16;
      const tRise = 32 + i * 16;
      const tFall = 40 + i * 16;
      const cntBits = i.toString(2).padStart(5, "0");

      lines.push(`#${tSetup} ${mosiBit}# ${misoBit}$ b${cntBits} %`);
      shiftVal = ((shiftVal << 1) | mosiBit) & 0xff;
      lines.push(`#${tRise} 1" b${shiftVal.toString(2).padStart(8, "0")} *`);

      if ((i & 7) === 7) {
        const latchedBits = txBytes[byteIdx].toString(2).padStart(8, "0");
        lines.push(`#${tRise + 4} b${latchedBits} &`);
      }
      lines.push(`#${tFall} 0"`);

      if (i === 7) {
        // Narrow 200 ps combinational decode glitch between byte 0 and byte 1 (#153..#155)
        // accompanied by a brief setup hazard on rx_byte (precedes next setup at #156).
        lines.push("#153 1' bx1010101 &");
        lines.push("#155 0' b10100101 &");
      }
    }

    lines.push("#416 1! 0# z$ b00000 %");
    lines.push("#440");
    return lines.join("\n") + "\n";
  }

  function buildLdoTransientRaw() {
    const n = 241;
    const dt = 20e-9; // 0 to 4.80 us
    const rows = [];
    for (let i = 0; i < n; i++) {
      const t = i * dt;
      let vout = 1.800;
      let vgate = 1.180;
      let iload = 0.005;

      if (t >= 0.40e-6) {
        const u = t - 0.40e-6;
        const ramp = Math.min(1.0, u / 40e-9);
        iload = 0.005 + 0.145 * ramp;
        // Underdamped LDO loop recovery with -175 mV droop and damped 1.15 MHz ring
        const dcDrop = 0.004 * (1.0 - Math.exp(-u / 0.08e-6));
        const ring = 0.235 * Math.exp(-u / 0.68e-6) * Math.sin(2.0 * Math.PI * 1.15e6 * u);
        vout = 1.800 - dcDrop - ring;
        vgate = 1.180 - 0.440 * (1.0 - Math.exp(-u / 0.14e-6)) + 0.11 * Math.exp(-u / 0.62e-6) * Math.sin(2.0 * Math.PI * 1.15e6 * u);
      }

      rows.push(
        `${i}\t${t.toExponential(7)}\n` +
        `\t${vout.toExponential(7)}\n` +
        `\t${vgate.toExponential(7)}\n` +
        `\t${iload.toExponential(7)}`
      );
    }

    return [
      "Title: 1.8V CMOS LDO 5mA to 150mA load-step transient",
      "Date: Thu Dec 24 02:00:00 2026",
      "Plotname: Transient Analysis",
      "Flags: real",
      "No. Variables: 4",
      `No. Points: ${n}`,
      "Variables:",
      "\t0\ttime\ttime",
      "\t1\tv(vout)\tvoltage",
      "\t2\tv(vgate_pmos)\tvoltage",
      "\t3\ti(iload)\tcurrent",
      "Values:",
      rows.join("\n"),
      ""
    ].join("\n");
  }

  function buildRcInterconnectRaw() {
    const n = 201;
    const dt = 8e-12; // 0 to 1.60 ns
    const rows = [];
    for (let i = 0; i < n; i++) {
      const t = i * dt;
      let vdrv = 0.0;
      let vmid = 0.0;
      let vfar = 0.0;

      if (t >= 0.12e-9) {
        const u = t - 0.12e-9;
        vdrv = Math.min(1.0, u / 36e-12);
        // Two-pole distributed RC ladder responses
        const midRaw = 1.0 - 1.22 * Math.exp(-u / 95e-12) + 0.22 * Math.exp(-u / 24e-12);
        const farRaw = 1.0 - 1.34 * Math.exp(-u / 210e-12) + 0.34 * Math.exp(-u / 62e-12);
        vmid = Math.max(0.0, Math.min(1.0, midRaw));
        vfar = Math.max(0.0, Math.min(1.0, farRaw));
      }

      rows.push(
        `${i}\t${t.toExponential(7)}\n` +
        `\t${vdrv.toExponential(7)}\n` +
        `\t${vmid.toExponential(7)}\n` +
        `\t${vfar.toExponential(7)}`
      );
    }

    return [
      "Title: 3-segment M4 RC interconnect 1.0V step response",
      "Date: Thu Dec 24 02:00:00 2026",
      "Plotname: Transient Analysis",
      "Flags: real",
      "No. Variables: 4",
      `No. Points: ${n}`,
      "Variables:",
      "\t0\ttime\ttime",
      "\t1\tv(drv_in)\tvoltage",
      "\t2\tv(mid_tap)\tvoltage",
      "\t3\tv(far_rx)\tvoltage",
      "Values:",
      rows.join("\n"),
      ""
    ].join("\n");
  }

  function buildGoldenDiffTraces() {
    const header = [
      "$date 2026-12-24T02:00:00Z $end",
      "$version wavequery AXI-Stream regression harness $end",
      "$timescale 100ps $end",
      "$scope module top $end",
      "$scope module pkt_pipe $end",
      "$var wire 1 ! aclk $end",
      "$var reg 1 \" tvalid $end",
      "$var wire 1 # tready $end",
      "$var reg 16 $ tdata [15:0] $end",
      "$var reg 8 & cyc_cnt [7:0] $end",
      "$var reg 16 * crc_accum [15:0] $end",
      "$var wire 1 % parity_err $end",
      "$upscope $end",
      "$upscope $end",
      "$enddefinitions $end",
      "$dumpvars",
      "0! 0\" 0# b0000000000000000 $ b00000000 & b1111111111111111 * 0%",
      "$end"
    ];

    const clkLines = [];
    let crc = 0xffff;
    for (let k = 1; k <= 36; k++) {
      const tick = k * 10;
      const level = k % 2;
      if (level === 1) {
        const cyc = (k >> 1) & 0xff;
        crc = ((crc << 1) ^ (0x1021 * (cyc & 1))) & 0xffff;
        clkLines.push(
          `#${tick} 1! b${cyc.toString(2).padStart(8, "0")} & b${crc.toString(2).padStart(16, "0")} *`
        );
      } else {
        clkLines.push(`#${tick} 0!`);
      }
    }

    const goldenBody = [
      "#20 1#",
      "#30 1\" b0001000001000000 $",
      "#90 b0010000010000000 $",
      "#150 b0011000011000000 $",
      "#210 b0100000100000000 $",
      "#270 b0101000101000000 $",
      "#330 0\" b0000000000000000 $",
      "#350 0#",
      "#370"
    ];

    const revisedBody = [
      "#20 1#",
      // 1) tvalid asserts 2.0 ns (20 ticks) late at #50 instead of #30
      "#30 b0001000001000000 $",
      "#50 1\"",
      "#90 b0010000010000000 $",
      // 2) 300 ps combinational glitch on parity_err (#122..#125)
      "#122 1%",
      "#125 0%",
      // 3) Bit-0 payload corruption 0x30C1 vs 0x30C0 during #150..#210
      "#150 b0011000011000001 $",
      "#210 b0100000100000000 $",
      "#270 b0101000101000000 $",
      "#330 0\" b0000000000000000 $",
      "#350 0#",
      "#370"
    ];

    const mergeTimeline = (events) => {
      const map = new Map();
      for (const line of [...clkLines, ...events]) {
        const parts = line.split(" ");
        const tick = Number(parts[0].slice(1));
        const rest = parts.slice(1).join(" ");
        if (!map.has(tick)) map.set(tick, []);
        if (rest) map.get(tick).push(rest);
      }
      const sortedTicks = Array.from(map.keys()).sort((a, b) => a - b);
      return sortedTicks
        .map((t) => {
          const cmds = map.get(t);
          return cmds.length ? `#${t} ${cmds.join(" ")}` : `#${t}`;
        })
        .join("\n");
    };

    return {
      golden: header.join("\n") + "\n" + mergeTimeline(goldenBody) + "\n",
      revised: header.join("\n") + "\n" + mergeTimeline(revisedBody) + "\n"
    };
  }

  const PRESETS = {
    "spi-glitch": {
      label: "SPI 3-byte burst (44.0 ns, 100ps)",
      format: "vcd",
      focusWindow: [120, 200],
      build: () => ({ dataText: buildSpiGlitchVcd(), refDataText: null })
    },
    "ldo-load-step": {
      label: "1.8V LDO 5->150mA step (.raw)",
      format: "spice_raw",
      signal: "v(vout)",
      threshold: 1.72,
      sliderRange: [1.60, 1.90, 0.005],
      settlePct: 2.0,
      focusWindow: [0.30e-6, 2.75e-6],
      build: () => ({ dataText: buildLdoTransientRaw(), refDataText: null })
    },
    "rc-interconnect": {
      label: "M4 RC interconnect step (.raw)",
      format: "spice_raw",
      signal: "v(far_rx)",
      threshold: 0.50,
      sliderRange: [0.05, 0.95, 0.01],
      settlePct: 2.0,
      focusWindow: [0.08e-9, 1.05e-9],
      build: () => ({ dataText: buildRcInterconnectRaw(), refDataText: null })
    },
    "golden-diff": {
      label: "Golden vs Revised RTL diff (37.0 ns)",
      format: "vcd",
      diffTimeTolPs: 0,
      focusWindow: [20, 230],
      build: () => {
        const pair = buildGoldenDiffTraces();
        return { dataText: pair.revised, refDataText: pair.golden };
      }
    }
  };

  // --- Application State ---

  const state = {
    presetId: "spi-glitch",
    format: "vcd",
    dataText: null,
    dataBytes: null,
    refDataText: null,
    refDataBytes: null,
    signal: null,
    windowMode: "full",
    focusWindow: null,
    threshold: null,
    settlePct: 2.0,
    diffTimeTolPs: 0,
    maxEvents: 512,
    jsonTab: "summary",
    lastResponse: null,
    lastWallMs: 0,
    wasmBytes: 0,
    plotGeometry: null
  };

  // --- DOM Elements ---

  const el = {
    statusDot: document.getElementById("wasm-status-dot"),
    statusText: document.getElementById("wasm-status-text"),
    presetStrip: document.getElementById("preset-strip"),
    loadedLabel: document.getElementById("loaded-file-label"),
    fileInput: document.getElementById("file-input"),
    refFileInput: document.getElementById("ref-file-input"),
    openFileBtn: document.getElementById("open-file-btn"),
    openRefBtn: document.getElementById("open-ref-btn"),
    errorBanner: document.getElementById("error-banner"),
    windowPills: document.getElementById("window-pills"),
    analogSignalCluster: document.getElementById("analog-signal-cluster"),
    signalPills: document.getElementById("signal-pills"),
    analogThresholdCluster: document.getElementById("analog-threshold-cluster"),
    thresholdSlider: document.getElementById("threshold-slider"),
    thresholdReadout: document.getElementById("threshold-readout"),
    analogSettleCluster: document.getElementById("analog-settle-cluster"),
    settlePills: document.getElementById("settle-pills"),
    diffTolCluster: document.getElementById("diff-tol-cluster"),
    diffTolSlider: document.getElementById("diff-tol-slider"),
    diffTolReadout: document.getElementById("diff-tol-readout"),
    maxEventsSelect: document.getElementById("max-events-select"),
    scopeModeTitle: document.getElementById("scope-mode-title"),
    scopeMetaBadge: document.getElementById("scope-meta-badge"),
    scopeTimingLabel: document.getElementById("scope-timing-label"),
    cursorTime: document.getElementById("cursor-time"),
    cursorValues: document.getElementById("cursor-values"),
    scopeStage: document.getElementById("scope-stage"),
    scopeSvg: document.getElementById("scope-svg"),
    legendItems: document.getElementById("legend-items"),
    scopeWindowSummary: document.getElementById("scope-window-summary"),
    tokenRatioText: document.getElementById("token-ratio-text"),
    metricsGrid: document.getElementById("metrics-grid"),
    jsonTabPills: document.getElementById("json-tab-pills"),
    copyJsonBtn: document.getElementById("copy-json-btn"),
    jsonOutput: document.getElementById("json-output")
  };

  // --- Web Worker RPC ---

  const worker = new Worker("./assets/workbench-worker.js");
  let nextReqId = 1;
  let activeQueryId = 0;

  worker.onmessage = (ev) => {
    const msg = ev.data || {};
    if (msg.wasmBytes) {
      state.wasmBytes = msg.wasmBytes;
    }
    if (msg.type === "ready") {
      setWasmStatus("ready", `WASM · READY (${formatBytes(state.wasmBytes)})`);
      return;
    }
    if (msg.id !== activeQueryId) {
      return;
    }
    if (msg.type === "error") {
      setWasmStatus("err", "WASM · ERROR");
      showError(msg.error || "Unknown WebAssembly execution failure");
      return;
    }
    if (msg.type === "result") {
      state.lastWallMs = msg.wallMs || 0;
      const resp = msg.response;
      if (!resp || !resp.ok) {
        setWasmStatus("err", "WASM · PARSE ERROR");
        showError((resp && resp.error) || "Failed to parse trace");
        return;
      }
      hideError();
      if (resp.diff && resp.diff.error) {
        showError(`diff could not run: ${resp.diff.error}`);
      }
      setWasmStatus(
        "ready",
        `WASM · READY (${formatBytes(state.wasmBytes)})`
      );
      state.lastResponse = resp;
      renderAll(resp);
    }
  };

  worker.onerror = (err) => {
    setWasmStatus("err", "WORKER FAULT");
    showError(err && err.message ? err.message : "Failed to initialize WASI Web Worker");
  };

  function setWasmStatus(kind, text) {
    el.statusDot.className = "status-dot" + (kind === "busy" ? " busy" : kind === "err" ? " err" : "");
    el.statusText.textContent = text;
  }

  function showError(msg) {
    el.errorBanner.textContent = `wavequery error: ${msg}`;
    el.errorBanner.classList.remove("hidden");
  }

  function hideError() {
    el.errorBanner.classList.add("hidden");
  }

  function dispatchQuery() {
    const id = nextReqId++;
    activeQueryId = id;
    setWasmStatus("busy", "WASM EXECUTING");

    let tStart = null;
    let tEnd = null;
    if (state.windowMode === "focus" && Array.isArray(state.focusWindow)) {
      tStart = state.focusWindow[0];
      tEnd = state.focusWindow[1];
    }

    const request = {
      format: state.format || "auto",
      signal: state.signal,
      tStart,
      tEnd,
      maxEvents: state.maxEvents,
      threshold: state.threshold,
      settlePct: state.settlePct,
      diffTimeTolFs: Math.round((state.diffTimeTolPs || 0) * 1000),
      diffAbsTol: 0.015,
      diffRelTol: 0.01,
      dataText: state.dataText,
      dataBytes: state.dataBytes,
      refDataText: state.refDataText,
      refDataBytes: state.refDataBytes
    };

    worker.postMessage({ id, type: "query", wasmUrl: WASM_URL, request });
  }

  // --- Formatting Helpers ---

  function formatBytes(bytes) {
    if (!bytes || bytes < 1024) return `${bytes || 0} B`;
    if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
    return `${(bytes / (1024 * 1024)).toFixed(2)} MB`;
  }

  function formatPhysicalSeconds(sec, digits) {
    if (sec === null || sec === undefined || !Number.isFinite(sec)) return "--";
    const abs = Math.abs(sec);
    const d = digits !== undefined ? digits : 2;
    if (abs === 0) return "0 s";
    if (abs < 1e-12) return `${(sec * 1e15).toFixed(d)} fs`;
    if (abs < 1e-9) return `${(sec * 1e12).toFixed(d)} ps`;
    if (abs < 1e-6) return `${(sec * 1e9).toFixed(d)} ns`;
    if (abs < 1e-3) return `${(sec * 1e6).toFixed(d)} us`;
    if (abs < 1.0) return `${(sec * 1e3).toFixed(d)} ms`;
    return `${sec.toFixed(d)} s`;
  }

  function formatVcdTick(ticks, timescale) {
    if (!timescale || !timescale.tickFs) {
      return `${Math.round(ticks)} ticks`;
    }
    const sec = (ticks * Number(timescale.tickFs)) / 1e15;
    return formatPhysicalSeconds(sec, 2);
  }

  function unitForKind(kind) {
    const k = String(kind || "").toLowerCase();
    if (k.includes("volt")) return "V";
    if (k.includes("curr")) return "A";
    if (k.includes("freq")) return "Hz";
    if (k.includes("time")) return "s";
    return "";
  }

  function formatEngValue(val, unit, digits) {
    if (val === null || val === undefined || !Number.isFinite(val)) return "--";
    const d = digits !== undefined ? digits : 3;
    const abs = Math.abs(val);
    if (unit === "s") return formatPhysicalSeconds(val, 2);
    if (abs === 0) return unit ? `0.00 ${unit}` : "0.00";
    if (abs >= 1e6) return `${(val / 1e6).toFixed(2)} M${unit}`;
    if (abs >= 1e3) return `${(val / 1e3).toFixed(2)} k${unit}`;
    if (abs >= 1.0) return `${val.toFixed(d)}${unit ? " " + unit : ""}`;
    if (abs >= 1e-3) return `${(val * 1e3).toFixed(1)} m${unit}`;
    if (abs >= 1e-6) return `${(val * 1e6).toFixed(1)} u${unit}`;
    if (abs >= 1e-9) return `${(val * 1e9).toFixed(1)} n${unit}`;
    return `${val.toExponential(2)}${unit ? " " + unit : ""}`;
  }

  function svgEl(tag, attrs, text) {
    const node = document.createElementNS(SVG_NS, tag);
    if (attrs) {
      for (const [k, v] of Object.entries(attrs)) {
        if (v !== undefined && v !== null) {
          node.setAttribute(k, String(v));
        }
      }
    }
    if (text !== undefined && text !== null) {
      node.textContent = String(text);
    }
    return node;
  }

  // --- Preset & Control Handlers ---

  function loadPreset(presetId) {
    const preset = PRESETS[presetId];
    if (!preset) return;

    state.presetId = presetId;
    state.format = preset.format;
    state.dataBytes = null;
    state.refDataBytes = null;
    const built = preset.build();
    state.dataText = built.dataText;
    state.refDataText = built.refDataText;
    state.signal = preset.signal || null;
    state.windowMode = "full";
    state.focusWindow = preset.focusWindow || null;
    state.threshold = preset.threshold !== undefined ? preset.threshold : null;
    state.settlePct = preset.settlePct || 2.0;
    state.diffTimeTolPs = preset.diffTimeTolPs || 0;

    if (preset.sliderRange) {
      el.thresholdSlider.min = String(preset.sliderRange[0]);
      el.thresholdSlider.max = String(preset.sliderRange[1]);
      el.thresholdSlider.step = String(preset.sliderRange[2]);
      el.thresholdSlider.value = String(state.threshold);
    }
    el.diffTolSlider.value = String(state.diffTimeTolPs);
    el.diffTolReadout.textContent = `${state.diffTimeTolPs} ps`;
    el.loadedLabel.textContent = preset.label;

    for (const btn of el.presetStrip.querySelectorAll(".preset-btn")) {
      btn.classList.toggle("active", btn.dataset.preset === presetId);
    }
    syncWindowPills();
    syncSettlePills();
    dispatchQuery();
  }

  function handleUserFile(file, isReference) {
    if (!file) return;
    const reader = new FileReader();
    reader.onload = () => {
      const bytes = new Uint8Array(reader.result);
      if (isReference) {
        state.refDataBytes = bytes;
        state.refDataText = null;
        el.loadedLabel.textContent += ` [diff vs ${file.name}]`;
      } else {
        state.presetId = null;
        state.format = "auto";
        state.dataBytes = bytes;
        state.dataText = null;
        state.refDataBytes = null;
        state.refDataText = null;
        state.signal = null;
        state.threshold = null;
        state.windowMode = "full";
        state.focusWindow = null;
        for (const btn of el.presetStrip.querySelectorAll(".preset-btn")) {
          btn.classList.remove("active");
        }
        syncWindowPills();
        el.loadedLabel.textContent = `Loaded local file: ${file.name} (${formatBytes(bytes.byteLength)})`;
      }
      dispatchQuery();
    };
    reader.readAsArrayBuffer(file);
  }

  function syncWindowPills() {
    for (const btn of el.windowPills.querySelectorAll(".pill-btn")) {
      btn.classList.toggle("active", btn.dataset.win === state.windowMode);
    }
  }

  function syncSettlePills() {
    for (const btn of el.settlePills.querySelectorAll(".pill-btn")) {
      btn.classList.toggle("active", Math.abs(Number(btn.dataset.pct) - state.settlePct) < 1e-6);
    }
  }

  // --- Rendering Top-Level ---

  function renderAll(resp) {
    const isRaw = resp.format === "spice_raw";
    const hasDiff = Boolean(resp.diff && !resp.diff.error);

    // Toggle contextual control clusters
    el.analogSignalCluster.classList.toggle("hidden", !isRaw || resp.isComplex);
    el.analogThresholdCluster.classList.toggle("hidden", !isRaw || resp.isComplex);
    el.analogSettleCluster.classList.toggle("hidden", !isRaw || resp.isComplex);
    el.diffTolCluster.classList.toggle("hidden", !((resp.format === "vcd" || resp.format === "fst") && hasDiff));

    el.scopeTimingLabel.textContent = `WASM: ${state.lastWallMs.toFixed(2)} ms`;

    if (isRaw) {
      syncAnalogControls(resp);
      renderRawViewport(resp);
      renderRawMetrics(resp);
    } else {
      if (!state.focusWindow) {
        const span = resp.endTime || 100;
        state.focusWindow = [Math.round(span * 0.25), Math.round(span * 0.75)];
      }
      renderVcdViewport(resp);
      renderVcdMetrics(resp);
    }

    renderTokenMetrics(resp);
    renderJsonPanel(resp);
  }

  function syncAnalogControls(resp) {
    if (!state.focusWindow && resp.scale) {
      const span = resp.scale.max - resp.scale.min;
      state.focusWindow = [resp.scale.min + span * 0.1, resp.scale.min + span * 0.65];
    }

    // Populate signal selector pills
    el.signalPills.innerHTML = "";
    for (const sig of resp.signals || []) {
      const btn = document.createElement("button");
      btn.type = "button";
      btn.className = "pill-btn" + (sig.isFocus ? " active" : "");
      btn.textContent = sig.name;
      btn.addEventListener("click", () => {
        state.signal = sig.name;
        state.threshold = null;
        dispatchQuery();
      });
      el.signalPills.appendChild(btn);
    }

    if (resp.measurements && resp.measurements.crossings) {
      const focusSig = (resp.signals || []).find((s) => s.isFocus) || resp.signals[0];
      const unit = unitForKind(focusSig && focusSig.kind);
      const thr = resp.measurements.crossings.threshold;
      if (state.threshold === null && resp.measurements.stats) {
        const st = resp.measurements.stats;
        const pad = Math.max(1e-6, 0.04 * (st.max - st.min));
        const lo = st.min + pad;
        const hi = st.max - pad;
        if (hi > lo) {
          el.thresholdSlider.min = String(lo);
          el.thresholdSlider.max = String(hi);
          el.thresholdSlider.step = String((hi - lo) / 100);
          el.thresholdSlider.value = String(thr);
        }
      }
      el.thresholdReadout.textContent = formatEngValue(thr, unit, 3);
    }
  }

  // --- Token Metrics & JSON Panel ---

  function renderTokenMetrics(resp) {
    const tm = resp.tokenMetrics || {
      rawBytes: 0,
      summaryJsonBytes: 0,
      compressionRatio: 1
    };

    const ratio = tm.compressionRatio || 1;
    if (ratio >= 1.05) {
      el.tokenRatioText.textContent = `${ratio.toFixed(1)}x · ${formatBytes(tm.summaryJsonBytes)} / ${formatBytes(tm.rawBytes)}`;
    } else {
      el.tokenRatioText.textContent = `${formatBytes(tm.summaryJsonBytes)} / ${formatBytes(tm.rawBytes)}`;
    }
  }

  function renderJsonPanel(resp) {
    if (state.jsonTab === "summary" && resp.agentSummary) {
      el.jsonOutput.textContent = JSON.stringify(resp.agentSummary, null, 2);
    } else {
      const clone = Object.assign({}, resp);
      delete clone.agentSummary;
      el.jsonOutput.textContent = JSON.stringify(clone, null, 2);
    }
  }

  function setMetricsCells(cells) {
    el.metricsGrid.innerHTML = "";
    for (const cell of cells) {
      const div = document.createElement("div");
      div.className = "metric-cell";
      const k = document.createElement("div");
      k.className = "metric-k";
      k.textContent = cell.k;
      const v = document.createElement("div");
      v.className = "metric-v" + (cell.tone ? ` ${cell.tone}` : "");
      v.textContent = cell.v;
      div.appendChild(k);
      div.appendChild(v);
      el.metricsGrid.appendChild(div);
    }
  }

  function renderVcdMetrics(resp) {
    const ts = resp.timescale;
    if (resp.diff && !resp.diff.error) {
      const d = resp.diff;
      const timed = (d.mismatches || [])
        .filter((m) => m.startTicks !== null)
        .slice()
        .sort((a, b) => a.startTicks - b.startTicks);
      const firstMis = timed[0] || (d.mismatches && d.mismatches[0]);
      const firstLabel = firstMis && firstMis.startTicks !== null
        ? `${firstMis.signal.split(".").pop()} @ ${formatVcdTick(firstMis.startTicks, ts)}`
        : "None";
      setMetricsCells([
        {
          k: "Diff Verdict",
          v: d.pass ? "PASS (0 mismatches)" : `FAIL (${d.totalMismatches} windows)`,
          tone: d.pass ? "cyan" : "red"
        },
        {
          k: "Skew / Glitch Tol",
          v: `${(d.timeTolFs / 1000).toFixed(0)} ps (${d.timeTolFs} fs)`,
          tone: "orange"
        },
        {
          k: "First Divergence",
          v: firstLabel,
          tone: d.pass ? "" : "red"
        },
        {
          k: "Signals Compared",
          v: `${(d.perSignal || []).length} paths`
        },
        {
          k: "Timescale",
          v: ts ? `${ts.label} (${formatVcdTick(resp.windowEnd - resp.windowStart, ts)} span)` : "ticks"
        },
        {
          k: "Window Events",
          v: `${resp.windowEvents.count}${resp.windowEvents.truncated ? " (truncated)" : ""}`
        }
      ]);
      return;
    }

    let shortest = null;
    let shortestSig = null;
    let totalHazards = 0;
    for (const s of resp.signals || []) {
      totalHazards += (s.edgeCounts && s.edgeCounts.hazards) || 0;
      if (s.minPulse && (!shortest || s.minPulse.durationTicks < shortest.durationTicks)) {
        shortest = s.minPulse;
        shortestSig = s;
      }
    }

    const pulseText = shortest
      ? `${formatVcdTick(shortest.durationTicks, ts)} on ${shortestSig.name}`
      : "None in window";
    const isGlitch = shortest && shortest.durationTicks <= 4;

    const notCompared = resp.diff && resp.diff.error
      ? [{ k: "Diff Verdict", v: "NOT COMPARED", tone: "red" }]
      : [];

    setMetricsCells([
      ...notCompared,
      {
        k: "Hierarchy",
        v: `${resp.scopeCount} scopes // ${(resp.signals || []).length} signals`,
        tone: "cyan"
      },
      {
        k: "Window Transitions",
        v: `${resp.windowEvents.count}${resp.windowEvents.truncated ? " [TRUNCATED]" : ""}`
      },
      {
        k: "Shortest Pulse",
        v: pulseText,
        tone: isGlitch ? "red" : "orange"
      },
      {
        k: "4-State X/Z Events",
        v: `${totalHazards} transitions`,
        tone: totalHazards > 0 ? "orange" : ""
      },
      {
        k: "Timescale",
        v: ts ? `${ts.label} per tick` : "unscaled ticks"
      },
      {
        k: "Window Span",
        v: `${formatVcdTick(resp.windowStart, ts)} -> ${formatVcdTick(resp.windowEnd, ts)}`
      }
    ]);
  }

  function renderRawMetrics(resp) {
    const focusSig = (resp.signals || []).find((s) => s.isFocus) || (resp.signals || [])[0];
    const unit = unitForKind(focusSig && focusSig.kind);
    const m = resp.measurements;

    if (!m) {
      setMetricsCells([
        { k: "Plot", v: resp.plotname, tone: "cyan" },
        { k: "Variables", v: `${(resp.signals || []).length} complex signals` },
        { k: "Sweep Points", v: `${resp.numPoints} points` },
        { k: "Focus Signal", v: resp.focusSignal, tone: "orange" }
      ]);
      return;
    }

    const st = m.stats;
    const cr = m.crossings;
    const sl = m.slew;
    const se = m.settling;

    const firstCross = cr.events && cr.events.length > 0
      ? `${cr.totalCount} (${cr.events[0].edge} @ ${formatPhysicalSeconds(cr.events[0].t, 2)})`
      : "0 crossings";

    const settleVal = se.settledAt !== null && se.settledAt !== undefined
      ? formatPhysicalSeconds(se.settledAt, 2)
      : "Not settled in window";

    const slewOrExtremaCell = sl && sl.transitionTime !== null
      ? {
          k: `${sl.direction === "rising" ? "10%-90% Rise" : "90%-10% Fall"} / 50%`,
          v: `${formatPhysicalSeconds(sl.transitionTime, 2)} (t50 ${formatPhysicalSeconds(sl.t50, 2)})`,
          tone: "cyan"
        }
      : {
          k: "Peak Droop / Overshoot",
          v: `-${formatEngValue(m.extrema.droopFromInitial, unit, 3)} / +${formatEngValue(m.extrema.overshootAboveFinal, unit, 3)}`,
          tone: m.extrema.droopFromInitial > se.tolerance ? "red" : "orange"
        };

    setMetricsCells([
      {
        k: `Min / Max (${focusSig ? focusSig.name : ""})`,
        v: `${formatEngValue(st.min, unit, 3)} .. ${formatEngValue(st.max, unit, 3)}`
      },
      {
        k: "Time-Weighted Mean / RMS",
        v: `${formatEngValue(st.mean, unit, 3)} / ${formatEngValue(st.rms, unit, 3)}`
      },
      {
        k: `Crossings @ ${formatEngValue(cr.threshold, unit, 3)}`,
        v: firstCross,
        tone: "orange"
      },
      {
        k: `Settling (+-${se.pct.toFixed(1)}% of ${formatEngValue(se.target, unit, 3)})`,
        v: settleVal,
        tone: se.settledAt !== null ? "cyan" : "red"
      },
      slewOrExtremaCell,
      {
        k: "+-1% / +-2% Settle Compare",
        v: `${formatPhysicalSeconds(se.settledAt1Pct, 2)} / ${formatPhysicalSeconds(se.settledAt2Pct, 2)}`
      }
    ]);
  }

  // --- SVG Oscilloscope: VCD Digital & Diff Renderer ---

  function renderVcdViewport(resp) {
    const hasDiff = Boolean(resp.diff && !resp.diff.error);
    const ts = resp.timescale;
    const signals = resp.signals || [];
    const wStart = resp.windowStart;
    const wEnd = Math.max(wStart + 1, resp.windowEnd);

    el.scopeModeTitle.textContent = hasDiff
      ? "DIFFERENTIAL TRACE VIEWPORT (GOLDEN VS REVISED)"
      : "4-STATE LOGIC ANALYZER VIEWPORT";
    el.scopeMetaBadge.textContent = ts ? `${ts.label} tick // ${signals.length} lanes` : `${signals.length} lanes`;
    el.scopeWindowSummary.textContent = `Window: [${formatVcdTick(wStart, ts)}, ${formatVcdTick(wEnd, ts)}]`;

    el.legendItems.innerHTML = hasDiff
      ? `<span class="legend-item"><span class="swatch swatch-fog"></span>Golden ref</span>` +
        `<span class="legend-item"><span class="swatch swatch-cyan"></span>Revised trace</span>` +
        `<span class="legend-item"><span class="swatch swatch-orange"></span>Bus hex</span>` +
        `<span class="legend-item"><span class="swatch swatch-red"></span>wavequery::diff mismatch</span>`
      : `<span class="legend-item"><span class="swatch swatch-cyan"></span>Logic 1 / step</span>` +
        `<span class="legend-item"><span class="swatch swatch-orange"></span>Multi-bit bus / High-Z</span>` +
        `<span class="legend-item"><span class="swatch swatch-red"></span>X hazard / narrow glitch</span>`;

    const W = 920;
    const x0 = 178;
    const x1 = 898;
    const plotW = x1 - x0;
    const rulerH = 28;
    const laneH = hasDiff ? 76 : 64;
    const H = rulerH + Math.max(1, signals.length) * laneH + 12;

    const svg = el.scopeSvg;
    svg.innerHTML = "";
    svg.setAttribute("viewBox", `0 0 ${W} ${H}`);

    const xOf = (t) => x0 + ((t - wStart) / (wEnd - wStart)) * plotW;

    // Background + gutter separator
    svg.appendChild(svgEl("rect", { x: 0, y: 0, width: W, height: H, fill: "#0b0e13" }));
    svg.appendChild(svgEl("rect", { x: 0, y: 0, width: x0, height: H, fill: "#10141b" }));
    svg.appendChild(svgEl("line", { x1: x0, y1: 0, x2: x0, y2: H, stroke: "#232a36", "stroke-width": 1 }));

    // Vertical time graticule
    const gridTicks = 7;
    for (let g = 0; g <= gridTicks; g++) {
      const frac = g / gridTicks;
      const gx = x0 + frac * plotW;
      const gt = wStart + frac * (wEnd - wStart);
      svg.appendChild(
        svgEl("line", {
          x1: gx,
          y1: rulerH,
          x2: gx,
          y2: H,
          stroke: "#232a36",
          "stroke-width": 1,
          "stroke-dasharray": g === 0 || g === gridTicks ? null : "2 4"
        })
      );
      const anchor = g === 0 ? "start" : g === gridTicks ? "end" : "middle";
      const labelX = g === 0 ? gx + 5 : g === gridTicks ? gx - 2 : gx;
      svg.appendChild(
        svgEl(
          "text",
          {
            x: labelX,
            y: 18,
            fill: "#8d97a5",
            "font-family": "ui-monospace, monospace",
            "font-size": "10.5",
            "text-anchor": anchor
          },
          formatVcdTick(gt, ts)
        )
      );
    }
    svg.appendChild(svgEl("line", { x1: 0, y1: rulerH, x2: W, y2: rulerH, stroke: "#232a36", "stroke-width": 1 }));

    // Group diff mismatches by diffPath
    const mismatchesBySig = new Map();
    if (hasDiff && Array.isArray(resp.diff.mismatches)) {
      for (const m of resp.diff.mismatches) {
        if (!mismatchesBySig.has(m.signal)) mismatchesBySig.set(m.signal, []);
        mismatchesBySig.get(m.signal).push(m);
      }
    }

    signals.forEach((sig, idx) => {
      const yTop = rulerH + idx * laneH;
      const yBot = yTop + laneH;
      svg.appendChild(svgEl("line", { x1: 0, y1: yBot, x2: W, y2: yBot, stroke: "#232a36", "stroke-width": 1 }));

      // Highlight mismatch windows behind the lane
      const sigMismatches = mismatchesBySig.get(sig.diffPath) || [];
      for (const mis of sigMismatches) {
        if (mis.startTicks !== null && mis.endTicks !== null) {
          const ms = Math.max(wStart, mis.startTicks);
          const me = Math.min(wEnd, mis.endTicks);
          if (me >= ms) {
            const mx = xOf(ms);
            const mw = Math.max(3, xOf(me) - mx);
            svg.appendChild(
              svgEl("rect", {
                x: mx,
                y: yTop + 1,
                width: mw,
                height: laneH - 2,
                fill: "rgba(255, 77, 77, 0.16)"
              })
            );
            svg.appendChild(
              svgEl("rect", {
                x: mx,
                y: yTop + 1,
                width: mw,
                height: 2.5,
                fill: "#ff4d4d"
              })
            );
          }
        }
      }

      // Left gutter label
      svg.appendChild(
        svgEl(
          "text",
          {
            x: 12,
            y: yTop + 20,
            fill: "#c6cdd6",
            "font-family": "ui-monospace, monospace",
            "font-size": "11.5",
            "font-weight": "600"
          },
          sig.name
        )
      );
      const hasBadge =
        sigMismatches.length > 0 || (sig.minPulse && sig.minPulse.durationTicks <= 4);
      const subMeta = hasBadge
        ? `${sig.kind} ${sig.width}b`
        : `${sig.scope ? sig.scope + " // " : ""}${sig.kind} ${sig.width}b`;
      svg.appendChild(
        svgEl(
          "text",
          {
            x: 12,
            y: yTop + 36,
            fill: "#8d97a5",
            "font-family": "ui-monospace, monospace",
            "font-size": "9.5"
          },
          subMeta.length > 25 ? subMeta.slice(subMeta.length - 25) : subMeta
        )
      );

      // Alert pill in gutter for narrow glitch or diff mismatch (on second row, zero collision)
      if (sigMismatches.length > 0) {
        svg.appendChild(
          svgEl(
            "text",
            {
              x: x0 - 8,
              y: yTop + 36,
              fill: "#ff4d4d",
              "font-family": "ui-monospace, monospace",
              "font-size": "9.5",
              "font-weight": "700",
              "text-anchor": "end"
            },
            `DIFF x${sigMismatches.length}`
          )
        );
      } else if (sig.minPulse && sig.minPulse.durationTicks <= 4) {
        const psText = formatVcdTick(sig.minPulse.durationTicks, ts).replace(".00 ", "");
        svg.appendChild(
          svgEl(
            "text",
            {
              x: x0 - 8,
              y: yTop + 36,
              fill: "#ff4d4d",
              "font-family": "ui-monospace, monospace",
              "font-size": "9.5",
              "font-weight": "700",
              "text-anchor": "end"
            },
            `GLITCH ${psText}`
          )
        );
      }

      if (hasDiff && sig.reference) {
        // Two stacked sub-tracks: GOLDEN (top) & REVISED (bottom)
        svg.appendChild(
          svgEl(
            "text",
            { x: 12, y: yTop + 53, fill: "#3ee0e8", "font-family": "ui-monospace, monospace", "font-size": "9" },
            "TOP: GOLD // BOT: REV"
          )
        );
        drawDigitalTrack(svg, sig, sig.reference.initialValue, sig.reference.transitions, wStart, wEnd, xOf, yTop + 6, yTop + 31, true);
        drawDigitalTrack(svg, sig, sig.initialValue, sig.transitions, wStart, wEnd, xOf, yTop + 38, yTop + 63, false);
      } else {
        drawDigitalTrack(svg, sig, sig.initialValue, sig.transitions, wStart, wEnd, xOf, yTop + 10, yBot - 10, false);

        // Callout flag on narrow glitch pulse
        if (sig.minPulse && sig.minPulse.durationTicks <= 4) {
          const gp = sig.minPulse;
          if (gp.endTick >= wStart && gp.startTick <= wEnd) {
            const gx = xOf(0.5 * (gp.startTick + gp.endTick));
            svg.appendChild(
              svgEl("circle", { cx: gx, cy: yTop + 10, r: 3.5, fill: "#ff4d4d" })
            );
            const labelX = Math.min(x1 - 88, Math.max(x0 + 6, gx + 7));
            svg.appendChild(
              svgEl(
                "text",
                {
                  x: labelX,
                  y: yTop + 13,
                  fill: "#ff4d4d",
                  "font-family": "ui-monospace, monospace",
                  "font-size": "9.5",
                  "font-weight": "700",
                  "paint-order": "stroke",
                  stroke: "#0b0e13",
                  "stroke-width": "3.5px",
                  "stroke-linejoin": "round"
                },
                `! ${formatVcdTick(gp.durationTicks, ts)} pulse`
              )
            );
          }
        }
      }
    });

    const cursorLayer = svgEl("g", { id: "svg-cursor-layer" });
    svg.appendChild(cursorLayer);

    state.plotGeometry = {
      mode: "vcd",
      W,
      H,
      x0,
      x1,
      rulerH,
      wStart,
      wEnd,
      resp,
      cursorLayer
    };
    resetCursorPrompt(resp);
  }

  function buildDigitalSegments(initialValue, transitions, wStart, wEnd) {
    // Collapse multiple writes at identical timestamps to final effective write
    const effective = [];
    for (const tr of transitions || []) {
      if (effective.length > 0 && effective[effective.length - 1].t === tr.t) {
        effective[effective.length - 1] = tr;
      } else {
        effective.push(tr);
      }
    }

    const segments = [];
    let current = initialValue || null;
    let cursor = wStart;

    for (const tr of effective) {
      const t = Math.max(wStart, Math.min(wEnd, tr.t));
      if (t > cursor) {
        segments.push({ t0: cursor, t1: t, val: current });
        cursor = t;
      }
      current = tr;
    }
    if (wEnd > cursor) {
      segments.push({ t0: cursor, t1: wEnd, val: current });
    }
    return segments;
  }

  function drawDigitalTrack(svg, sig, initialValue, transitions, wStart, wEnd, xOf, yHi, yLo, isReference) {
    const segments = buildDigitalSegments(initialValue, transitions, wStart, wEnd);
    const yMid = 0.5 * (yHi + yLo);

    if (sig.isReal) {
      const pts = [];
      let minR = Infinity;
      let maxR = -Infinity;
      for (const seg of segments) {
        if (seg.val && typeof seg.val.real === "number") {
          minR = Math.min(minR, seg.val.real);
          maxR = Math.max(maxR, seg.val.real);
        }
      }
      if (!Number.isFinite(minR)) return;
      const spanR = Math.max(1e-9, maxR - minR);
      const yReal = (v) => yLo - ((v - minR) / spanR) * (yLo - yHi);
      for (const seg of segments) {
        if (seg.val && typeof seg.val.real === "number") {
          const y = yReal(seg.val.real);
          pts.push(`${xOf(seg.t0).toFixed(1)},${y.toFixed(1)}`, `${xOf(seg.t1).toFixed(1)},${y.toFixed(1)}`);
        }
      }
      if (pts.length) {
        svg.appendChild(
          svgEl("polyline", {
            points: pts.join(" "),
            fill: "none",
            stroke: isReference ? "#8d97a5" : "#ffa028",
            "stroke-width": 1.6
          })
        );
      }
      return;
    }

    if (sig.width !== 1) {
      // Multi-bit and string values share labeled ribbons.
      for (const seg of segments) {
        const sx0 = xOf(seg.t0);
        const sx1 = xOf(seg.t1);
        const sw = sx1 - sx0;
        if (sw < 0.6) continue;
        if (!seg.val) {
          svg.appendChild(
            svgEl("line", { x1: sx0, y1: yMid, x2: sx1, y2: yMid, stroke: "#8d97a5", "stroke-dasharray": "2 2" })
          );
          continue;
        }
        const bevel = Math.min(4.5, sw * 0.25);
        const pts = [
          `${sx0.toFixed(1)},${yMid.toFixed(1)}`,
          `${(sx0 + bevel).toFixed(1)},${yHi.toFixed(1)}`,
          `${(sx1 - bevel).toFixed(1)},${yHi.toFixed(1)}`,
          `${sx1.toFixed(1)},${yMid.toFixed(1)}`,
          `${(sx1 - bevel).toFixed(1)},${yLo.toFixed(1)}`,
          `${(sx0 + bevel).toFixed(1)},${yLo.toFixed(1)}`
        ].join(" ");

        const isXz = Boolean(seg.val.hasXz);
        const stroke = isReference
          ? "#8d97a5"
          : isXz
          ? "#ff4d4d"
          : "#ffa028";
        const fill = isReference
          ? "rgba(141, 151, 165, 0.08)"
          : isXz
          ? "rgba(255, 77, 77, 0.16)"
          : "rgba(255, 160, 40, 0.10)";

        svg.appendChild(
          svgEl("polygon", { points: pts, fill, stroke, "stroke-width": 1.3 })
        );

        const label = seg.val.kind === "string" ? stringLabel(seg.val) : seg.val.hex || "";
        const minLabelPx = Math.max(28, label.length * 6.5 + 10);
        if (sw >= minLabelPx) {
          svg.appendChild(
            svgEl(
              "text",
              {
                x: 0.5 * (sx0 + sx1),
                y: yMid + 3.5,
                fill: isReference ? "#8d97a5" : isXz ? "#ff4d4d" : "#c6cdd6",
                "font-family": "ui-monospace, monospace",
                "font-size": "10",
                "text-anchor": "middle",
                "paint-order": "stroke",
                stroke: "#0b0e13",
                "stroke-width": "3.5px",
                "stroke-linejoin": "round"
              },
              label
            )
          );
        }
      }
      return;
    }

    // 1-bit four-state scalar trace (0, 1, X, Z)
    let prevY = null;
    let prevState = null;
    for (const seg of segments) {
      const sx0 = xOf(seg.t0);
      const sx1 = xOf(seg.t1);
      const st = seg.val ? seg.val.state : "z";

      if (st === "x") {
        svg.appendChild(
          svgEl("rect", {
            x: sx0,
            y: yHi,
            width: Math.max(1.5, sx1 - sx0),
            height: yLo - yHi,
            fill: "rgba(255, 77, 77, 0.24)",
            stroke: "#ff4d4d",
            "stroke-width": 1.1
          })
        );
        prevY = null;
        prevState = "x";
        continue;
      }

      if (st === "z") {
        svg.appendChild(
          svgEl("line", {
            x1: sx0,
            y1: yMid,
            x2: sx1,
            y2: yMid,
            stroke: isReference ? "#8d97a5" : "#cc7d1a",
            "stroke-width": 1.3,
            "stroke-dasharray": "4 3"
          })
        );
        prevY = yMid;
        prevState = "z";
        continue;
      }

      const y = st === "1" ? yHi : yLo;
      const strokeColor = isReference
        ? "#8d97a5"
        : st === "1"
        ? "#3ee0e8"
        : "#2aa8b0";

      if (st === "1" && !isReference) {
        svg.appendChild(
          svgEl("rect", {
            x: sx0,
            y: yHi,
            width: Math.max(1, sx1 - sx0),
            height: yLo - yHi,
            fill: "rgba(62, 224, 232, 0.08)"
          })
        );
      }

      if (prevY !== null && prevState !== st) {
        svg.appendChild(
          svgEl("line", {
            x1: sx0,
            y1: prevY,
            x2: sx0,
            y2: y,
            stroke: isReference ? "#8d97a5" : "#3ee0e8",
            "stroke-width": 1.6
          })
        );
      }

      svg.appendChild(
        svgEl("line", {
          x1: sx0,
          y1: y,
          x2: sx1,
          y2: y,
          stroke: strokeColor,
          "stroke-width": st === "1" ? 1.8 : 1.4
        })
      );
      prevY = y;
      prevState = st;
    }
  }

  // --- SVG Oscilloscope: Analog SPICE .raw Renderer ---

  function renderRawViewport(resp) {
    const signals = resp.signals || [];
    const focusSig = signals.find((s) => s.isFocus) || signals[0];
    const companions = signals.filter((s) => s !== focusSig);
    const scaleUnit = unitForKind(resp.scale && resp.scale.kind);
    const focusUnit = unitForKind(focusSig && focusSig.kind);
    const wStart = resp.windowStart;
    const wEnd = Math.max(wStart + 1e-18, resp.windowEnd);

    el.scopeModeTitle.textContent = resp.isComplex
      ? `SPICE AC MAGNITUDE SCOPE // ${resp.plotname.toUpperCase()}`
      : `ANALOG SPICE OSCILLOSCOPE // ${resp.plotname.toUpperCase()}`;
    el.scopeMetaBadge.textContent = `${resp.numPoints} pts // focus: ${focusSig ? focusSig.name : "--"}`;
    el.scopeWindowSummary.textContent = `Window: [${formatEngValue(wStart, scaleUnit, 2)}, ${formatEngValue(wEnd, scaleUnit, 2)}]`;

    el.legendItems.innerHTML =
      `<span class="legend-item"><span class="swatch swatch-orange"></span>Focus waveform</span>` +
      `<span class="legend-item"><span class="swatch swatch-cyan"></span>Settling band &amp; marker</span>` +
      `<span class="legend-item"><span class="swatch swatch-red"></span>Peak droop / diff mismatch</span>`;

    const W = 920;
    const x0 = 178;
    const x1 = 898;
    const plotW = x1 - x0;
    const rulerH = 28;
    const mainH = 300;
    const compH = 74;
    const H = rulerH + mainH + companions.length * compH + 12;

    const svg = el.scopeSvg;
    svg.innerHTML = "";
    svg.setAttribute("viewBox", `0 0 ${W} ${H}`);

    const xOf = (t) => x0 + ((t - wStart) / (wEnd - wStart)) * plotW;

    svg.appendChild(svgEl("rect", { x: 0, y: 0, width: W, height: H, fill: "#0b0e13" }));
    svg.appendChild(svgEl("rect", { x: 0, y: 0, width: x0, height: H, fill: "#10141b" }));
    svg.appendChild(svgEl("line", { x1: x0, y1: 0, x2: x0, y2: H, stroke: "#232a36", "stroke-width": 1 }));

    // Vertical X-axis graticule
    const gridTicks = 6;
    for (let g = 0; g <= gridTicks; g++) {
      const frac = g / gridTicks;
      const gx = x0 + frac * plotW;
      const gt = wStart + frac * (wEnd - wStart);
      svg.appendChild(
        svgEl("line", {
          x1: gx,
          y1: rulerH,
          x2: gx,
          y2: H,
          stroke: "#232a36",
          "stroke-width": 1,
          "stroke-dasharray": g === 0 || g === gridTicks ? null : "2 4"
        })
      );
      const anchor = g === 0 ? "start" : g === gridTicks ? "end" : "middle";
      const labelX = g === 0 ? gx + 5 : g === gridTicks ? gx - 2 : gx;
      svg.appendChild(
        svgEl(
          "text",
          {
            x: labelX,
            y: 18,
            fill: "#8d97a5",
            "font-family": "ui-monospace, monospace",
            "font-size": "10.5",
            "text-anchor": anchor
          },
          formatEngValue(gt, scaleUnit, 2)
        )
      );
    }
    svg.appendChild(svgEl("line", { x1: 0, y1: rulerH, x2: W, y2: rulerH, stroke: "#232a36", "stroke-width": 1 }));

    if (focusSig) {
      const yTop = rulerH + 16;
      const yBot = rulerH + mainH - 16;
      const m = resp.measurements;
      let vMin = focusSig.stats.min;
      let vMax = focusSig.stats.max;
      if (m && m.settling) {
        vMin = Math.min(vMin, m.settling.bandLow);
        vMax = Math.max(vMax, m.settling.bandHigh);
      }
      if (m && m.crossings) {
        vMin = Math.min(vMin, m.crossings.threshold);
        vMax = Math.max(vMax, m.crossings.threshold);
      }
      const pad = Math.max(1e-9, 0.1 * (vMax - vMin || Math.abs(vMax) || 1));
      const domLo = vMin - pad;
      const domHi = vMax + pad;
      const yOf = (v) => yBot - ((v - domLo) / (domHi - domLo)) * (yBot - yTop);

      // Horizontal Y-axis graticule + voltage/current ticks
      const ySteps = 4;
      for (let k = 0; k <= ySteps; k++) {
        const frac = k / ySteps;
        const val = domHi - frac * (domHi - domLo);
        const gy = yTop + frac * (yBot - yTop);
        svg.appendChild(
          svgEl("line", {
            x1: x0,
            y1: gy,
            x2: x1,
            y2: gy,
            stroke: "#232a36",
            "stroke-width": 1,
            "stroke-dasharray": "2 4"
          })
        );
        svg.appendChild(
          svgEl(
            "text",
            {
              x: x0 - 8,
              y: gy + 3.5,
              fill: "#8d97a5",
              "font-family": "ui-monospace, monospace",
              "font-size": "10",
              "text-anchor": "end"
            },
            formatEngValue(val, focusUnit, 3)
          )
        );
      }

      // Focus gutter title
      svg.appendChild(
        svgEl(
          "text",
          {
            x: 12,
            y: rulerH + 24,
            fill: "#ffa028",
            "font-family": "ui-monospace, monospace",
            "font-size": "12",
            "font-weight": "700"
          },
          focusSig.name
        )
      );
      svg.appendChild(
        svgEl(
          "text",
          {
            x: 12,
            y: rulerH + 40,
            fill: "#8d97a5",
            "font-family": "ui-monospace, monospace",
            "font-size": "9.5"
          },
          `${focusSig.kind} // focus`
        )
      );

      // Analog diff mismatch bands + reference curve if present
      if (resp.diff && Array.isArray(resp.diff.mismatches)) {
        for (const interval of resp.diff.mismatches) {
          const sx = xOf(Math.max(wStart, interval.start));
          const ex = xOf(Math.min(wEnd, interval.end));
          svg.appendChild(
            svgEl("rect", {
              x: sx,
              y: rulerH + 1,
              width: Math.max(3, ex - sx),
              height: mainH - 2,
              fill: "rgba(255, 77, 77, 0.16)"
            })
          );
        }
      }

      const CALLOUT_HALO = {
        "paint-order": "stroke",
        stroke: "#0b0e13",
        "stroke-width": "3.5px",
        "stroke-linejoin": "round"
      };
      let settledX = null;

      if (m && m.settling) {
        const se = m.settling;
        const yBandHi = yOf(se.bandHigh);
        const yBandLo = yOf(se.bandLow);
        svg.appendChild(
          svgEl("rect", {
            x: x0,
            y: Math.min(yBandHi, yBandLo),
            width: plotW,
            height: Math.max(1, Math.abs(yBandLo - yBandHi)),
            fill: "rgba(62, 224, 232, 0.07)"
          })
        );
        for (const by of [yBandHi, yBandLo]) {
          svg.appendChild(
            svgEl("line", {
              x1: x0,
              y1: by,
              x2: x1,
              y2: by,
              stroke: "#2aa8b0",
              "stroke-width": 1,
              "stroke-dasharray": "4 4"
            })
          );
        }

        if (se.settledAt !== null && se.settledAt >= wStart && se.settledAt <= wEnd) {
          const sx = xOf(se.settledAt);
          settledX = sx;
          svg.appendChild(
            svgEl("line", {
              x1: sx,
              y1: rulerH + 4,
              x2: sx,
              y2: rulerH + mainH - 4,
              stroke: "#3ee0e8",
              "stroke-width": 1.4,
              "stroke-dasharray": "5 3"
            })
          );
          const tagText = `SETTLED +-${se.pct.toFixed(0)}% @ ${formatPhysicalSeconds(se.settledAt, 2)}`;
          const alignEnd = sx > x0 + plotW * 0.68;
          svg.appendChild(
            svgEl(
              "text",
              {
                x: alignEnd ? sx - 7 : sx + 7,
                y: rulerH + 17,
                fill: "#3ee0e8",
                "font-family": "ui-monospace, monospace",
                "font-size": "10",
                "font-weight": "700",
                "text-anchor": alignEnd ? "end" : "start",
                ...CALLOUT_HALO
              },
              tagText
            )
          );
        }
      }

      if (m && m.crossings) {
        const cr = m.crossings;
        const ty = yOf(cr.threshold);
        svg.appendChild(
          svgEl("line", {
            x1: x0,
            y1: ty,
            x2: x1,
            y2: ty,
            stroke: "#cc7d1a",
            "stroke-width": 1.1,
            "stroke-dasharray": "6 3"
          })
        );
        svg.appendChild(
          svgEl(
            "text",
            {
              x: x1 - 4,
              y: ty - 5,
              fill: "#ffa028",
              "font-family": "ui-monospace, monospace",
              "font-size": "9.5",
              "text-anchor": "end",
              ...CALLOUT_HALO
            },
            `THR ${formatEngValue(cr.threshold, focusUnit, 3)}`
          )
        );

        // Draw reference curve before main curve if diffing
        if (Array.isArray(focusSig.referenceSamples) && focusSig.referenceSamples.length > 0) {
          const rpts = focusSig.referenceSamples
            .map((p) => `${xOf(p[0]).toFixed(1)},${yOf(p[1]).toFixed(1)}`)
            .join(" ");
          svg.appendChild(
            svgEl("polyline", {
              points: rpts,
              fill: "none",
              stroke: "#8d97a5",
              "stroke-width": 1.5,
              "stroke-dasharray": "4 3"
            })
          );
        }

        // Main continuous analog trace polyline
        const pts = (focusSig.samples || [])
          .map((p) => `${xOf(p[0]).toFixed(1)},${yOf(p[1]).toFixed(1)}`)
          .join(" ");
        if (pts) {
          svg.appendChild(
            svgEl("polyline", {
              points: pts,
              fill: "none",
              stroke: "#ffa028",
              "stroke-width": 2.1
            })
          );
        }

        // Threshold crossing crosshairs
        (cr.events || []).slice(0, 12).forEach((ev, cIdx) => {
          const cx = xOf(ev.t);
          svg.appendChild(
            svgEl("circle", {
              cx,
              cy: ty,
              r: 4.5,
              fill: "#0b0e13",
              stroke: "#3ee0e8",
              "stroke-width": 1.8
            })
          );
          if (cIdx < 2) {
            const edgeWord = ev.edge === "rising" ? "RISE" : "FALL";
            const timeStr = formatPhysicalSeconds(ev.t, 2);
            const fullText = `${edgeWord} ${timeStr}`;
            const estW = fullText.length * 6.0;

            if (cIdx === 0) {
              if (ev.edge === "rising") {
                const placeLeft = cx - 10 - estW >= x0 + 4;
                svg.appendChild(
                  svgEl(
                    "text",
                    {
                      x: placeLeft ? cx - 10 : cx + 10,
                      y: placeLeft ? ty - 6 : ty + 14,
                      fill: "#3ee0e8",
                      "font-family": "ui-monospace, monospace",
                      "font-size": "9.5",
                      "text-anchor": placeLeft ? "end" : "start",
                      ...CALLOUT_HALO
                    },
                    fullText
                  )
                );
              } else if (cx - 9 - estW < x0 + 4 && cx - 9 - timeStr.length * 6.0 >= x0 + 2) {
                const tEl = svgEl("text", {
                  x: cx - 9,
                  y: ty + 13,
                  fill: "#3ee0e8",
                  "font-family": "ui-monospace, monospace",
                  "font-size": "9.5",
                  "text-anchor": "end",
                  ...CALLOUT_HALO
                });
                tEl.appendChild(svgEl("tspan", { x: cx - 9, dy: "0" }, edgeWord));
                tEl.appendChild(svgEl("tspan", { x: cx - 9, dy: "11" }, timeStr));
                svg.appendChild(tEl);
              } else {
                svg.appendChild(
                  svgEl(
                    "text",
                    {
                      x: cx - 9,
                      y: ty + 15,
                      fill: "#3ee0e8",
                      "font-family": "ui-monospace, monospace",
                      "font-size": "9.5",
                      "text-anchor": "end",
                      ...CALLOUT_HALO
                    },
                    fullText
                  )
                );
              }
            } else {
              const placeRightClear =
                cx + 9 + estW <= x1 - 4 &&
                (settledX === null || cx > settledX + 4 || cx + 9 + estW <= settledX - 6);
              svg.appendChild(
                svgEl(
                  "text",
                  {
                    x: placeRightClear ? cx + 9 : cx - 10,
                    y: ev.edge === "rising" ? (placeRightClear ? ty - 8 : ty - 6) : ty + 14,
                    fill: "#3ee0e8",
                    "font-family": "ui-monospace, monospace",
                    "font-size": "9.5",
                    "text-anchor": placeRightClear ? "start" : "end",
                    ...CALLOUT_HALO
                  },
                  fullText
                )
              );
            }
          }
        });

        // Slew 10%-90% markers or Droop/Overshoot extrema marker
        if (m.slew && m.slew.t10 !== null && m.slew.t90 !== null) {
          const x10 = xOf(m.slew.t10);
          const y10 = yOf(m.slew.v10);
          const x90 = xOf(m.slew.t90);
          const y90 = yOf(m.slew.v90);
          const isFalling = m.slew.direction === "falling";
          svg.appendChild(svgEl("circle", { cx: x10, cy: y10, r: 3.5, fill: "#3ee0e8" }));
          svg.appendChild(svgEl("circle", { cx: x90, cy: y90, r: 3.5, fill: "#3ee0e8" }));

          const txt10 = `10% @ ${formatPhysicalSeconds(m.slew.t10, 2)}`;
          const w10 = txt10.length * 6.0;
          const hitSettled10 =
            settledX !== null && x10 <= settledX + 4 && x10 + 9 + w10 > settledX - 6;
          const left10 = (x10 + 9 + w10 > x1 - 6 || hitSettled10) && x10 - 9 - w10 >= x0 + 6;
          svg.appendChild(
            svgEl(
              "text",
              {
                x: left10 ? x10 - 9 : x10 + 9,
                y: left10 ? (isFalling ? y10 + 13 : y10 - 6) : y10 + 4,
                fill: "#c6cdd6",
                "font-family": "ui-monospace, monospace",
                "font-size": "9.5",
                "text-anchor": left10 ? "end" : "start",
                ...CALLOUT_HALO
              },
              txt10
            )
          );

          const txt90 = `90% @ ${formatPhysicalSeconds(m.slew.t90, 2)} (dt=${formatPhysicalSeconds(m.slew.transitionTime, 2)})`;
          const w90 = txt90.length * 6.0;
          const hitSettled90 =
            settledX !== null && x90 <= settledX + 4 && x90 + 9 + w90 > settledX - 6;
          const left90 = (x90 + 9 + w90 > x1 - 6 || hitSettled90) && x90 - 10 - w90 >= x0 + 6;
          svg.appendChild(
            svgEl(
              "text",
              {
                x: left90 ? x90 - 10 : x90 + 9,
                y: left90 ? (isFalling ? y90 + 14 : y90 - 6) : y90 + 13,
                fill: "#c6cdd6",
                "font-family": "ui-monospace, monospace",
                "font-size": "9.5",
                "text-anchor": left90 ? "end" : "start",
                ...CALLOUT_HALO
              },
              txt90
            )
          );
        } else if (m.extrema && m.settling && m.extrema.droopFromInitial > m.settling.tolerance) {
          const mx = xOf(m.extrema.minAt);
          const my = yOf(m.stats.min);
          const minTxt = `MIN ${formatEngValue(m.stats.min, focusUnit, 3)} (-${formatEngValue(m.extrema.droopFromInitial, focusUnit, 1)} droop)`;
          const minW = minTxt.length * 6.2;
          const crossSettled =
            settledX !== null && mx <= settledX + 4 && mx + 8 + minW > settledX - 6;
          let minX = mx + 8;
          let minY = my + 4;
          if (crossSettled && settledX - 8 - minW >= x0 + 6 && my + 16 <= rulerH + mainH - 8) {
            minX = Math.max(x0 + 8, Math.min(mx - 24, settledX - 8 - minW));
            minY = my + 16;
          }
          svg.appendChild(svgEl("circle", { cx: mx, cy: my, r: 4, fill: "#ff4d4d" }));
          svg.appendChild(
            svgEl(
              "text",
              {
                x: minX,
                y: minY,
                fill: "#ff4d4d",
                "font-family": "ui-monospace, monospace",
                "font-size": "10",
                "font-weight": "700",
                ...CALLOUT_HALO
              },
              minTxt
            )
          );
        }
      } else {
        // Complex AC plot polyline
        const pts = (focusSig.samples || [])
          .map((p) => `${xOf(p[0]).toFixed(1)},${yOf(p[1]).toFixed(1)}`)
          .join(" ");
        if (pts) {
          svg.appendChild(
            svgEl("polyline", { points: pts, fill: "none", stroke: "#ffa028", "stroke-width": 2.0 })
          );
        }
      }

      svg.appendChild(
        svgEl("line", {
          x1: 0,
          y1: rulerH + mainH,
          x2: W,
          y2: rulerH + mainH,
          stroke: "#232a36",
          "stroke-width": 1
        })
      );
    }

    // Companion analog lanes
    companions.forEach((sig, cIdx) => {
      const yLaneTop = rulerH + mainH + cIdx * compH;
      const yLaneBot = yLaneTop + compH;
      const yPadTop = yLaneTop + 10;
      const yPadBot = yLaneBot - 10;
      const cUnit = unitForKind(sig.kind);
      const lo = sig.stats.min;
      const hi = sig.stats.max;
      const span = Math.max(1e-12, hi - lo);
      const cyOf = (v) => yPadBot - ((v - lo) / span) * (yPadBot - yPadTop);

      svg.appendChild(
        svgEl(
          "text",
          {
            x: 12,
            y: yLaneTop + 23,
            fill: "#c6cdd6",
            "font-family": "ui-monospace, monospace",
            "font-size": "11",
            "font-weight": "600"
          },
          sig.name
        )
      );
      svg.appendChild(
        svgEl(
          "text",
          {
            x: 12,
            y: yLaneTop + 39,
            fill: "#8d97a5",
            "font-family": "ui-monospace, monospace",
            "font-size": "9.5"
          },
          `${formatEngValue(lo, cUnit, 2)}..${formatEngValue(hi, cUnit, 2)}`
        )
      );

      const pts = (sig.samples || [])
        .map((p) => `${xOf(p[0]).toFixed(1)},${cyOf(p[1]).toFixed(1)}`)
        .join(" ");
      if (pts) {
        svg.appendChild(
          svgEl("polyline", {
            points: pts,
            fill: "none",
            stroke: cIdx % 2 === 0 ? "#3ee0e8" : "#2aa8b0",
            "stroke-width": 1.5
          })
        );
      }

      svg.appendChild(
        svgEl("line", { x1: 0, y1: yLaneBot, x2: W, y2: yLaneBot, stroke: "#232a36", "stroke-width": 1 })
      );
    });

    const cursorLayer = svgEl("g", { id: "svg-cursor-layer" });
    svg.appendChild(cursorLayer);

    state.plotGeometry = {
      mode: "raw",
      W,
      H,
      x0,
      x1,
      rulerH,
      wStart,
      wEnd,
      resp,
      cursorLayer
    };
    resetCursorPrompt(resp);
  }

  // --- Interactive Hover Cursor Readout ---

  function resetCursorPrompt(resp) {
    el.cursorValues.innerHTML = "";
    if (resp.format === "spice_raw") {
      el.cursorTime.textContent = `CURSOR: hover oscilloscope to sample values (drop .vcd/.fst/.raw on scope)`;
    } else {
      el.cursorTime.textContent = `CURSOR: hover lanes to inspect 4-state logic & bus hex (drop .vcd/.fst/.raw on scope)`;
    }
  }

  function stringLabel(value) {
    const text = JSON.stringify(value.text ?? value.bytes);
    return value.truncated ? text + "…" : text;
  }

  function sampleDigitalAt(sig, t) {
    let cur = sig.initialValue || null;
    for (const tr of sig.transitions || []) {
      if (tr.t <= t) {
        cur = tr;
      } else {
        break;
      }
    }
    if (!cur) return "--";
    if (cur.kind === "string") return stringLabel(cur);
    if (cur.kind === "vector" || cur.hex) return cur.hex;
    if (cur.kind === "real" || typeof cur.real === "number") return cur.real.toFixed(3);
    return String(cur.state || "?").toUpperCase();
  }

  function sampleAnalogAt(samples, t) {
    if (!samples || samples.length === 0) return null;
    if (t <= samples[0][0]) return samples[0][1];
    const last = samples[samples.length - 1];
    if (t >= last[0]) return last[1];
    let lo = 0;
    let hi = samples.length - 1;
    while (lo + 1 < hi) {
      const mid = (lo + hi) >> 1;
      if (samples[mid][0] <= t) lo = mid;
      else hi = mid;
    }
    const [t0, v0] = samples[lo];
    const [t1, v1] = samples[hi];
    if (t1 === t0) return v0;
    return v0 + ((t - t0) / (t1 - t0)) * (v1 - v0);
  }

  el.scopeSvg.addEventListener("pointermove", (ev) => {
    const geom = state.plotGeometry;
    if (!geom) return;
    const rect = el.scopeSvg.getBoundingClientRect();
    if (!rect.width) return;
    const svgX = ((ev.clientX - rect.left) / rect.width) * geom.W;
    if (svgX < geom.x0 || svgX > geom.x1) {
      geom.cursorLayer.innerHTML = "";
      return;
    }
    const frac = (svgX - geom.x0) / (geom.x1 - geom.x0);
    let t = geom.wStart + frac * (geom.wEnd - geom.wStart);
    if (geom.mode === "vcd") {
      t = Math.round(t);
    }
    const snappedX = geom.x0 + ((t - geom.wStart) / (geom.wEnd - geom.wStart)) * (geom.x1 - geom.x0);

    geom.cursorLayer.innerHTML = "";
    geom.cursorLayer.appendChild(
      svgEl("line", {
        x1: snappedX,
        y1: geom.rulerH,
        x2: snappedX,
        y2: geom.H,
        stroke: "#ffa028",
        "stroke-width": 1
      })
    );

    el.cursorValues.innerHTML = "";
    if (geom.mode === "vcd") {
      el.cursorTime.textContent = `CURSOR t = ${formatVcdTick(t, geom.resp.timescale)} (#${t})`;
      for (const sig of (geom.resp.signals || []).slice(0, 6)) {
        const span = document.createElement("span");
        span.className = "cursor-kv";
        const val = sampleDigitalAt(sig, t);
        span.innerHTML = `${escapeHtml(sig.name)}=<strong>${escapeHtml(val)}</strong>`;
        el.cursorValues.appendChild(span);
      }
    } else {
      const scaleUnit = unitForKind(geom.resp.scale && geom.resp.scale.kind);
      el.cursorTime.textContent = `CURSOR ${geom.resp.scale.name} = ${formatEngValue(t, scaleUnit, 3)}`;
      for (const sig of (geom.resp.signals || []).slice(0, 4)) {
        const val = sampleAnalogAt(sig.samples, t);
        const unit = unitForKind(sig.kind);
        const span = document.createElement("span");
        span.className = "cursor-kv";
        span.innerHTML = `${escapeHtml(sig.name)}=<strong>${escapeHtml(formatEngValue(val, unit, 3))}</strong>`;
        el.cursorValues.appendChild(span);
      }
    }
  });

  el.scopeSvg.addEventListener("pointerleave", () => {
    if (state.plotGeometry && state.plotGeometry.cursorLayer) {
      state.plotGeometry.cursorLayer.innerHTML = "";
    }
    if (state.lastResponse) {
      resetCursorPrompt(state.lastResponse);
    }
  });

  function escapeHtml(s) {
    return String(s)
      .replace(/&/g, "&amp;")
      .replace(/</g, "&lt;")
      .replace(/>/g, "&gt;")
      .replace(/"/g, "&quot;");
  }

  // --- Wire UI Events ---

  el.presetStrip.addEventListener("click", (ev) => {
    const btn = ev.target.closest(".preset-btn");
    if (btn && btn.dataset.preset) {
      loadPreset(btn.dataset.preset);
    }
  });

  el.openFileBtn.addEventListener("click", () => el.fileInput.click());
  el.openRefBtn.addEventListener("click", () => el.refFileInput.click());

  el.fileInput.addEventListener("change", () => {
    if (el.fileInput.files && el.fileInput.files[0]) {
      handleUserFile(el.fileInput.files[0], false);
      el.fileInput.value = "";
    }
  });

  el.refFileInput.addEventListener("change", () => {
    if (el.refFileInput.files && el.refFileInput.files[0]) {
      handleUserFile(el.refFileInput.files[0], true);
      el.refFileInput.value = "";
    }
  });

  ["dragenter", "dragover"].forEach((evtName) => {
    el.scopeStage.addEventListener(evtName, (ev) => {
      ev.preventDefault();
      el.scopeStage.classList.add("dragover");
    });
  });

  ["dragleave", "drop"].forEach((evtName) => {
    el.scopeStage.addEventListener(evtName, (ev) => {
      ev.preventDefault();
      el.scopeStage.classList.remove("dragover");
    });
  });

  el.scopeStage.addEventListener("drop", (ev) => {
    const files = ev.dataTransfer && ev.dataTransfer.files;
    if (files && files.length > 0) {
      handleUserFile(files[0], false);
      if (files.length > 1) {
        handleUserFile(files[1], true);
      }
    }
  });

  el.windowPills.addEventListener("click", (ev) => {
    const btn = ev.target.closest(".pill-btn");
    if (!btn || !btn.dataset.win) return;
    state.windowMode = btn.dataset.win;
    syncWindowPills();
    dispatchQuery();
  });

  el.thresholdSlider.addEventListener("input", () => {
    state.threshold = Number(el.thresholdSlider.value);
    const focusSig =
      state.lastResponse &&
      (state.lastResponse.signals || []).find((s) => s.isFocus);
    const unit = unitForKind(focusSig && focusSig.kind);
    el.thresholdReadout.textContent = formatEngValue(state.threshold, unit, 3);
    dispatchQuery();
  });

  el.settlePills.addEventListener("click", (ev) => {
    const btn = ev.target.closest(".pill-btn");
    if (!btn || !btn.dataset.pct) return;
    state.settlePct = Number(btn.dataset.pct);
    syncSettlePills();
    dispatchQuery();
  });

  el.diffTolSlider.addEventListener("input", () => {
    state.diffTimeTolPs = Number(el.diffTolSlider.value);
    el.diffTolReadout.textContent = `${state.diffTimeTolPs} ps`;
    dispatchQuery();
  });

  el.maxEventsSelect.addEventListener("change", () => {
    state.maxEvents = Number(el.maxEventsSelect.value) || 512;
    dispatchQuery();
  });

  el.jsonTabPills.addEventListener("click", (ev) => {
    const btn = ev.target.closest(".pill-btn");
    if (!btn || !btn.dataset.tab) return;
    state.jsonTab = btn.dataset.tab;
    for (const p of el.jsonTabPills.querySelectorAll(".pill-btn")) {
      p.classList.toggle("active", p.dataset.tab === state.jsonTab);
    }
    if (state.lastResponse) {
      renderJsonPanel(state.lastResponse);
    }
  });

  el.copyJsonBtn.addEventListener("click", async () => {
    try {
      await navigator.clipboard.writeText(el.jsonOutput.textContent || "");
      el.copyJsonBtn.textContent = "Copied";
      setTimeout(() => {
        el.copyJsonBtn.textContent = "Copy JSON";
      }, 1200);
    } catch (_) {
      el.copyJsonBtn.textContent = "Select & copy";
    }
  });

  // Boot initial preset (supports ?preset=ldo-load-step|rc-interconnect|golden-diff|spi-glitch)
  const initialParams = new URLSearchParams(window.location.search);
  const requestedPreset = initialParams.get("preset");
  const bootPreset = requestedPreset && PRESETS[requestedPreset] ? requestedPreset : "spi-glitch";
  worker.postMessage({ id: 0, type: "init", wasmUrl: WASM_URL });
  loadPreset(bootPreset);
})();

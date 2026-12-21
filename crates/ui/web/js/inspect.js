/* VaultZip Inspection & Telemetry drawer. Class prefix in-.
   Owns #drawer, the status-bar "Inspect" toggle and V.inspect = { open(tab?, opts?), close(), toggle(), refresh() }.
   Tabs: map (binary map), chunks, header, telemetry. */
(() => {
  'use strict';
  const V = window.V;
  if (!V) return;
  const TAURI = window.__TAURI__;
  const $ = (s, r = document) => r.querySelector(s);
  const $$ = (s, r = document) => Array.from(r.querySelectorAll(s));
  const esc = (s) => V.esc(s);
  const num = (n) => V.fmt.num(n);
  const clamp = (v, a, b) => Math.max(a, Math.min(b, v));
  const hex8 = (n) => '0x' + Number(n).toString(16).toUpperCase().padStart(8, '0');
  const plural = (n, one, many) => `${num(n)} ${n === 1 ? one : many}`;
  const micros = (us) => (us < 1000 ? `${Math.round(us)} µs` : us < 1e6 ? `${(us / 1000).toFixed(us < 1e4 ? 2 : 1)} ms` : `${(us / 1e6).toFixed(2)} s`);
  const shortHash = (h) => (h.length > 24 ? `${h.slice(0, 20)}…` : h);
  const raf = (fn) => requestAnimationFrame(fn);

  const cssCache = {};
  const cssVar = (n) => cssCache[n] ?? (cssCache[n] = getComputedStyle(document.documentElement).getPropertyValue(n).trim());
  const FONT = '"Segoe UI Variable Text","Segoe UI",system-ui,sans-serif';

  const ICO = {
    refresh: '<path d="M13 8a5 5 0 1 1-1.7-3.8M13 2.6v3.2h-3.2"/>',
    pause: '<path d="M5.5 3.5v9M10.5 3.5v9"/>',
    follow: '<path d="M8 2.5v8M4.8 7.5 8 10.7l3.2-3.2M3 13.5h10"/>',
    trash: '<path d="M2.8 4.2h10.4M6.2 4.2V2.6h3.6v1.6M4 4.2l.7 9.2c0 .3.3.6.6.6h5.4c.3 0 .6-.3.6-.6l.7-9.2"/>',
    inspect: '<rect x="2.2" y="2.5" width="11.6" height="11" rx="1.6"/><path d="M2.2 9.2h11.6M5.4 9.2v4.3M8.6 9.2v4.3M11.4 9.2v4.3"/><path d="M4.6 5.8h6.8"/>',
  };
  const ic = (name) => (ICO[name]
    ? `<svg viewBox="0 0 16 16" width="16" height="16" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">${ICO[name]}</svg>`
    : V.icon(name));

  const TABS = [['map', 'Binary map'], ['chunks', 'Chunks'], ['header', 'Header'], ['telemetry', 'Telemetry']];
  const TAB_KEYS = TABS.map((t) => t[0]);
  const KEY = 'vaultzip.inspect';
  const MIN_H = 180;
  const prefs = (() => {
    try { return { h: 380, tab: 'map', ...JSON.parse(localStorage.getItem(KEY)) }; } catch { return { h: 380, tab: 'map' }; }
  })();
  if (!TAB_KEYS.includes(prefs.tab)) prefs.tab = 'map';
  const savePrefs = () => { try { localStorage.setItem(KEY, JSON.stringify({ h: prefs.h, tab: prefs.tab })); } catch { /* storage full */ } };

  /* ------------------------------------------------------------------ state */
  const S = {
    open: false, tab: prefs.tab,
    state: 'none', err: '', path: null, token: 0, stale: true,
    rep: null, chunks: [], locked: false, stats: null,
    sel: -1, hover: -1, bandHover: -1,
    q: '', entryFilter: null, sort: { key: 'index', dir: 1 }, view: [],
    tFocus: -1,
  };
  const el = {};
  let drawer = null;

  /* ------------------------------------------------------------------ report normalising */
  const camel = (k) => k.replace(/_([a-z])/g, (_, c) => c.toUpperCase());
  function fixKeys(o) {
    if (!o || typeof o !== 'object') return o;
    for (const k of Object.keys(o)) {
      if (k.includes('_')) { const c = camel(k); if (o[c] === undefined) o[c] = o[k]; }
    }
    return o;
  }

  function adopt(rep) {
    fixKeys(rep); fixKeys(rep.encryption); fixKeys(rep.totals);
    rep.regions = Array.isArray(rep.regions) ? rep.regions : [];
    rep.fields = Array.isArray(rep.fields) ? rep.fields : [];
    rep.warnings = Array.isArray(rep.warnings) ? rep.warnings : [];
    rep.chunks = Array.isArray(rep.chunks) ? rep.chunks : [];
    rep.regions.forEach(fixKeys);
    rep.fields.forEach(fixKeys);
    if (!rep.fileSize) rep.fileSize = rep.regions.reduce((a, r) => Math.max(a, (r.offset || 0) + (r.len || 0)), 0);
    const ch = rep.chunks;
    const snake = ch.length > 0 && Object.keys(ch[0]).some((k) => k.includes('_'));
    const codecs = new Map();
    let stored = 0, encrypted = 0, packed = 0, raw = 0;
    for (let i = 0; i < ch.length; i++) {
      const c = ch[i];
      if (snake) fixKeys(c);
      c._i = i;
      c.packed = +c.packed || 0;
      c.raw = +c.raw || 0;
      c.headerLen = +c.headerLen || 0;
      c.entry = c.entry ? String(c.entry).replace(/^\/+/, '') : null;
      c.codec = c.codec || 'unknown';
      c._st = c.codec === 'store' || (c.raw > 0 && c.packed >= c.raw);
      c._sv = c.raw > 0 && !c._st ? clamp(1 - c.packed / c.raw, 0, 1) : null;
      c._off = c.offset == null ? -1 : +c.offset;
      c._s = null;
      if (c._st) stored++;
      if (c.encrypted) encrypted++;
      packed += c.packed; raw += c.raw;
      codecs.set(c.codec, (codecs.get(c.codec) || 0) + 1);
    }
    S.rep = rep;
    S.chunks = ch;
    S.locked = !!(rep.encryption && !rep.encryption.unlocked);
    S.stats = { stored, encrypted, packed, raw, codecs: [...codecs.entries()].sort((a, b) => b[1] - a[1]) };
    S.sel = -1; S.hover = -1; S.bandHover = -1; S.tFocus = -1;
    S.state = 'ready';
    grid.key = '';
    buildStarts();
    rebuildView();
    renderAll();
  }

  /* ------------------------------------------------------------------ data loading */
  async function load() {
    const a = V.S.archive;
    if (!a) { clearData(); renderAll(); return; }
    const tok = ++S.token;
    S.stale = false;
    S.path = a.path;
    if (!S.rep) { S.state = 'loading'; renderAll(); }
    const ask = (pw) => V.call('inspect_archive', { path: a.path, password: pw });
    try {
      let rep;
      try {
        rep = await ask(V.S.password);
      } catch (err) {
        const m = String(err?.message ?? err);
        if ((m === 'PASSWORD_NEEDED' || m === 'WRONG_PASSWORD') && V.S.password) rep = await ask(null);
        else throw err;
      }
      if (tok !== S.token) return;
      if (!rep) throw 'The file could not be read.';
      adopt(rep);
    } catch (err) {
      if (tok !== S.token) return;
      const m = String(err?.message ?? err);
      S.rep = null; S.chunks = []; S.view = [];
      if (m === 'PASSWORD_NEEDED' || m === 'WRONG_PASSWORD') { S.state = 'locked'; S.err = ''; }
      else { S.state = 'error'; S.err = m; }
      S.locked = S.state === 'locked';
      renderAll();
    }
  }

  function clearData() {
    S.token++;
    S.rep = null; S.chunks = []; S.view = []; S.locked = false; S.stats = null;
    S.sel = -1; S.hover = -1; S.state = V.S.archive ? 'loading' : 'none'; S.err = '';
    S.entryFilter = null; S.q = ''; S.path = null; S.stale = true;
    if (el.filter) el.filter.value = '';
    grid.key = '';
    buildStarts();
  }

  function ensureData() {
    if (!V.S.archive) { if (S.state !== 'none') { clearData(); renderAll(); } return; }
    if (S.stale || S.state === 'idle') load();
  }

  async function unlock() {
    const a = V.S.archive;
    if (!a) return;
    const rep = await V.runJob('Unlocking', async () => {
      const r = await V.call('inspect_archive', { path: a.path, password: V.S.password });
      if (r && r.encryption && r.encryption.unlocked === false) {
        throw V.S.password ? 'WRONG_PASSWORD' : 'PASSWORD_NEEDED';
      }
      return r;
    }, { quietProgress: true });
    if (rep) { S.token++; S.stale = false; adopt(rep); }
  }

  /* ------------------------------------------------------------------ mock (browser preview only) */
  if (!TAURI) {
    const orig = V.call;
    V.call = (cmd, args = {}) => {
      if (cmd === 'inspect_archive') return new Promise((r) => setTimeout(() => r(mockReport(args)), 350));
      if (cmd === 'telemetry_recent') return Promise.resolve(mockHistory());
      return orig(cmd, args);
    };
  }
  function seeded(seed) { let s = seed; return () => ((s = (s * 16807) % 2147483647) / 2147483647); }
  function mockReport(args) {
    const rnd = seeded(11);
    const m = /chunks=(\d+)/.exec(location.hash);
    const n = clamp(m ? +m[1] : 2400, 1, 100000);
    const unlocked = !!args.password;
    const names = ['src/engine/pipeline.rs', 'src/app/main.ts', 'assets/images/photo_1.jpg', 'assets/video/clip_3.mp4', 'docs/manual.pdf', 'build/release/core.dll', 'tools/data/sample.bin', 'assets/audio/track_9.wav', 'docs/readme.md', 'vendor/libs/lib_7.zip'];
    const chunks = [];
    const MAGIC = 8, HEADER = 256, KDF = 160, DICT = 16384;
    let off = MAGIC + HEADER + KDF + DICT;
    const dataStart = off;
    let rawT = 0, packT = 0;
    for (let i = 0; i < n; i++) {
      const name = names[Math.floor(rnd() * names.length)];
      const media = /jpg|mp4|zip/.test(name);
      const raw = Math.round(64e3 + rnd() * 960e3);
      const ratio = media ? 0.97 + rnd() * 0.04 : name.endsWith('wav') ? 0.55 + rnd() * 0.15 : 0.12 + rnd() * 0.45;
      const stored = media && rnd() > 0.5;
      const packed = stored ? raw : Math.round(raw * Math.min(1, ratio));
      let h = '';
      for (let k = 0; k < 64; k++) h += Math.floor(rnd() * 16).toString(16);
      chunks.push({
        index: i, entry: unlocked ? name : null, offset: off, headerLen: 28, packed, raw,
        codec: stored ? 'store' : rnd() > 0.85 ? 'lz4' : 'zstd', level: stored ? null : 3, dictId: !stored && /rs|ts|md/.test(name) ? 2 : null,
        hash: unlocked ? `blake3:${h}` : null, encrypted: true,
      });
      off += 28 + packed; rawT += raw; packT += packed;
    }
    const dataLen = off - dataStart;
    const index = Math.round(n * 52) + 4096;
    const fileSize = off + index + 64;
    return {
      format: 'vzip', path: args.path, fileSize, magicHex: '56 5A 49 50 00 01 00 00 02 00 00 00 00 00 00 00', magicAscii: 'VZIP............', version: '1.0',
      fields: [
        { group: 'Header', label: 'Format version', value: '1.0', offset: 4 },
        { group: 'Header', label: 'Flags', value: 'Encrypted names, dictionary', offset: 6 },
        { group: 'Header', label: 'Created', value: '2026-12-20 09:14', offset: 16 },
        { group: 'Index', label: 'Entries', value: num(n / 3 | 0), offset: fileSize - 64 },
        { group: 'Index', label: 'Index offset', value: hex8(off), offset: fileSize - 56 },
        { group: 'Defaults', label: 'Codec', value: 'zstd, level 3', offset: 24 },
        { group: 'Defaults', label: 'Chunk size', value: '1 MB', offset: 32 },
        { group: 'Defaults', label: 'Dictionary', value: 'Dictionary 2, 16 KB', offset: MAGIC + HEADER + KDF },
      ],
      encryption: { kdf: 'Argon2id (v19)', mCostKib: 65536, tCost: 3, pCost: 4, saltHex: 'A41F9C0B7E22D6851C3AF0447B98E6D2', aead: 'XChaCha20-Poly1305', nonceHex: '0C5E91A7B4D2F63810AA27C9E4B1D05F6A3C7E92', keyCheckHex: '9B22E4F0A71C8D35', namesEncrypted: true, unlocked },
      regions: [
        { kind: 'magic', offset: 0, len: MAGIC, label: 'Magic' },
        { kind: 'header', offset: MAGIC, len: HEADER, label: 'Header' },
        { kind: 'kdf', offset: MAGIC + HEADER, len: KDF, label: 'Key setup' },
        { kind: 'dictionary', offset: MAGIC + HEADER + KDF, len: DICT, label: 'Dictionary 2' },
        { kind: 'data', offset: dataStart, len: dataLen, label: `Data, ${num(n)} chunks` },
        { kind: 'index', offset: off, len: index, label: 'Index' },
        { kind: 'trailer', offset: off + index, len: 64, label: 'Trailer' },
      ],
      chunks, chunksTruncated: n >= 100000,
      totals: { entries: Math.round(n / 3), files: Math.round(n / 3), dirs: 0, raw: rawT, packed: packT, ratio: packT / rawT, overhead: fileSize - packT },
      warnings: unlocked ? ['Dictionary 2 is used by only 31% of the chunks. A per-folder dictionary might save more space.'] : [],
    };
  }
  function mockHistory() {
    const t0 = Date.now() - 60000;
    const out = [];
    out.push(JSON.stringify({ ev: 'job_start', job: 0, ts_ms: t0, threads: 8, chunk_size: 1048576, detail: 'Create, 1,204 files' }));
    out.push(JSON.stringify({ ev: 'kdf', job: 0, ts_ms: t0 + 40, algorithm: 'argon2id', m_cost_kib: 65536, t_cost: 3, p_cost: 4, millis: 412 }));
    for (let i = 0; i < 40; i++) {
      out.push(JSON.stringify({ ev: 'chunk', job: 0, ts_ms: t0 + 500 + i * 20, stream: 0, index: i, thread: i % 8, raw: 1048576, packed: 400000 + (i * 7919) % 90000, micros: 2400 + (i * 331) % 1800, codec: 'zstd', level: 3, queue: i % 5 }));
      if (i % 8 === 0) out.push(JSON.stringify({ ev: 'throughput', job: 0, ts_ms: t0 + 500 + i * 20, bytes: i * 1048576, mb_per_s: 380 + (i * 13) % 90, busy_threads: 6 + (i % 3), queue: 3 }));
    }
    out.push(JSON.stringify({ ev: 'note', job: 0, ts_ms: t0 + 1400, level: 'warn', msg: 'Skipped 2 files that are open in another program' }));
    out.push(JSON.stringify({ ev: 'job_end', job: 0, ts_ms: t0 + 1900, bytes_in: 41943040, bytes_out: 17400000, millis: 1900, ok: true }));
    return out;
  }
  let mockTimer = 0;
  function mockStart() {
    if (TAURI || mockTimer) return;
    let job = 1, tick = 0, active = false, idx = 0, bin = 0, bout = 0;
    const t0 = Date.now();
    const L = (o) => JSON.stringify({ ts_ms: Date.now() - t0 + 60000, ...o });
    mockTimer = setInterval(() => {
      const out = [];
      tick++;
      if (!active && tick % 40 === 0) {
        active = true; idx = 0; bin = 0; bout = 0; job++;
        out.push(L({ ev: 'job_start', job, threads: 8, chunk_size: 1048576, detail: 'Extract, 312 files' }));
        out.push(L({ ev: 'kdf', job, algorithm: 'argon2id', m_cost_kib: 65536, t_cost: 3, p_cost: 4, millis: 380 + (tick % 90) }));
      } else if (active) {
        const k = 8 + (tick % 23);
        for (let i = 0; i < k; i++) {
          const raw = 1048576, packed = Math.round(raw * (0.2 + ((idx * 37) % 50) / 100));
          bin += raw; bout += packed;
          out.push(L({ ev: 'chunk', job, stream: 0, index: idx++, thread: idx % 8, raw, packed, micros: 1500 + ((idx * 7919) % 6000), codec: 'zstd', level: 3, queue: idx % 6 }));
        }
        if (tick % 3 === 0) out.push(L({ ev: 'throughput', job, bytes: bin, mb_per_s: 300 + Math.sin(tick / 5) * 120 + (tick % 7) * 8, busy_threads: 5 + (tick % 4), queue: 2 }));
        if (tick % 11 === 0) out.push(L({ ev: 'file', job, path: `src/app/module_${idx}.ts`, raw: 48211, packed: 12044, micros: 940, thread: idx % 8 }));
        if (tick % 29 === 0) out.push(L({ ev: 'note', job, level: tick % 58 === 0 ? 'error' : 'info', msg: tick % 58 === 0 ? 'Chunk 14 needed a second read' : 'Dictionary 2 loaded' }));
        if (idx > 700) { active = false; out.push(L({ ev: 'job_end', job, bytes_in: bin, bytes_out: bout, millis: 4100, ok: tick % 5 !== 0 })); }
      }
      if (out.length) ingestLive(out);
    }, 90);
  }

  /* ------------------------------------------------------------------ canvas helpers */
  function prep(canvas, w, h) {
    const dpr = window.devicePixelRatio || 1;
    const pw = Math.max(1, Math.round(w * dpr)), ph = Math.max(1, Math.round(h * dpr));
    if (canvas.width !== pw) canvas.width = pw;
    if (canvas.height !== ph) canvas.height = ph;
    const ctx = canvas.getContext('2d');
    ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
    ctx.clearRect(0, 0, w, h);
    return ctx;
  }
  function rr(ctx, x, y, w, h, r) {
    ctx.beginPath();
    if (ctx.roundRect) ctx.roundRect(x, y, w, h, r); else ctx.rect(x, y, w, h);
  }

  /* ------------------------------------------------------------------ shell */
  const REGION_KINDS = [
    ['magic', 'Magic', '--t-image'],
    ['header', 'Header', '--t-program'],
    ['kdf', 'Key setup', '--t-doc'],
    ['dictionary', 'Dictionary', '--t-audio'],
    ['data', 'Data', '--t-code'],
    ['index', 'Index', '--t-video'],
    ['trailer', 'Trailer', '--t-folder'],
    ['padding', 'Padding', '--t-other'],
    ['gap', 'Unexplained', ''],
  ];
  const kindInfo = (k) => REGION_KINDS.find((r) => r[0] === k) || [k, k, '--t-other'];
  const kindColor = (k) => { const v = kindInfo(k)[2]; return v ? cssVar(v) : '#2c2f2c'; };

  function build() {
    drawer = $('#drawer');
    if (!drawer) return false;
    drawer.classList.add('panel', 'in-drawer');
    drawer.innerHTML = `
      <div class="in-grip" id="inGrip" role="separator" aria-orientation="horizontal" aria-label="Resize the inspector. Use the up and down arrow keys." tabindex="0"><i></i></div>
      <header class="in-head">
        <div class="in-tabs" role="tablist" aria-label="Inspector sections">
          ${TABS.map(([k, l]) => `<button type="button" role="tab" class="in-tab" id="inTab-${k}" data-tab="${k}" aria-controls="inPane-${k}" aria-selected="false" tabindex="-1">${l}</button>`).join('')}
        </div>
        <div class="in-head-r">
          <button type="button" class="btn small in-lockbtn" id="inLockBtn" hidden>${V.icon('lock')}<span>Unlock to see names and hashes</span></button>
          <span class="in-sum muted num" id="inSum"></span>
          <button type="button" class="icon-btn" id="inRefresh" aria-label="Read the file again" data-tip="Read the file again">${ic('refresh')}</button>
          <button type="button" class="icon-btn" id="inClose" aria-label="Close the inspector" data-tip="Close (Esc)">${V.icon('close')}</button>
        </div>
      </header>
      <div class="in-body" id="inBody">
        <div class="in-pane" id="inPane-map" role="tabpanel" aria-labelledby="inTab-map" hidden>
          <div class="in-state" data-state></div>
          <div class="in-map in-content">
            <div class="in-map-main">
              <div class="in-readout num muted" id="inReadout" aria-live="off">Move over the map to read a byte offset.</div>
              <canvas class="in-band" id="inBand" role="img" aria-label="The file laid out by region"></canvas>
              <ul class="in-legend" id="inRegLegend"></ul>
              <div class="in-grid-wrap" id="inGridWrap">
                <canvas class="in-grid" id="inGrid" tabindex="0" role="img" aria-label="Chunks in file order, sized by packed bytes and colored by how much they saved. Use the left and right arrow keys to move between chunks."></canvas>
                <p class="in-grid-empty muted" id="inGridEmpty" hidden>This format does not list separate chunks.</p>
              </div>
              <div class="in-chleg" id="inChLegend"></div>
            </div>
            <aside class="in-detail" id="inDetail" aria-live="polite" aria-label="Chunk details"></aside>
          </div>
        </div>
        <div class="in-pane" id="inPane-chunks" role="tabpanel" aria-labelledby="inTab-chunks" hidden>
          <div class="in-state" data-state></div>
          <div class="in-chunks in-content">
            <div class="in-ctools">
              <input class="input in-filter" id="inFilter" type="search" placeholder="Filter by file, codec, offset or hash" autocomplete="off" spellcheck="false" aria-label="Filter chunks">
              <button type="button" class="btn small in-fchip" id="inEntryChip" hidden></button>
              <span class="in-count num muted" id="inCount"></span>
              <span class="in-trunc" id="inTrunc" hidden></span>
            </div>
            <div class="in-tbl">
              <div class="in-tscroll" id="inTScroll" tabindex="0" role="grid" aria-label="Chunks" aria-rowcount="0">
                <div class="in-tinner">
                  <div class="in-thead" id="inTHead" role="row">${chunkHeader()}</div>
                  <div class="in-tbody" id="inTBody"><div class="in-trows" id="inTRows"></div></div>
                  <div class="in-tempty empty" id="inTEmpty" hidden></div>
                </div>
              </div>
            </div>
          </div>
        </div>
        <div class="in-pane" id="inPane-header" role="tabpanel" aria-labelledby="inTab-header" hidden>
          <div class="in-state" data-state></div>
          <div class="in-hdr in-content" id="inHdr"></div>
        </div>
        <div class="in-pane" id="inPane-telemetry" role="tabpanel" aria-labelledby="inTab-telemetry" hidden>
          ${teleMarkup()}
        </div>
      </div>`;
    for (const n of $$('[id]', drawer)) el[n.id.replace(/^in/, '').replace(/^./, (c) => c.toLowerCase())] = n;
    el.stateBoxes = $$('[data-state]', drawer);
    return true;
  }

  function chunkHeader() {
    const th = (k, label, right) => `<div class="in-hc${right ? ' right' : ''}" role="columnheader" data-k="${k}"><button type="button" class="in-th" data-k="${k}"><span>${label}</span><span class="in-sort"></span></button></div>`;
    return th('index', 'Index', true) + th('offset', 'Offset') + th('headerLen', 'Header', true) + th('packed', 'Packed', true) + th('raw', 'Raw', true)
      + th('saved', 'Saved') + th('codec', 'Codec') + th('level', 'Level', true) + th('dictId', 'Dictionary', true) + th('hash', 'Hash') + th('entry', 'File');
  }

  function teleMarkup() {
    const chips = TELE_EVS.map(([k, l]) => `<button type="button" class="in-evchip" data-ev="${k}" aria-pressed="true" style="--c:var(${EVC[k]})"><i></i><span>${l}</span><b class="num" data-count="${k}">0</b></button>`).join('');
    return `
      <div class="in-tele">
        <div class="in-metrics" id="inMetrics">
          <section class="in-tile in-tile-thr" aria-label="Throughput">
            <div class="in-tile-l">Throughput</div>
            <div class="in-big num" id="inMThr">0 MB/s</div>
            <canvas class="in-spark" id="inSpark" role="img" aria-label="Throughput over the last 60 seconds"></canvas>
            <div class="in-sub num" id="inMThrSub">Idle</div>
          </section>
          <section class="in-tile" aria-label="Busy threads">
            <div class="in-tile-l">Busy threads</div>
            <div class="in-big num" id="inMBusy">No job yet</div>
            <div class="progress in-meter" aria-hidden="true"><i id="inMBusyBar"></i></div>
            <div class="in-sub num" id="inMBusySub"></div>
          </section>
          <section class="in-tile" aria-label="Chunk latency">
            <div class="in-tile-l">Chunk latency</div>
            <div class="in-big num" id="inMLat">No data</div>
            <div class="in-sub num" id="inMLatSub">Median, with the 95th percentile</div>
          </section>
          <section class="in-tile in-tile-job" aria-label="Current job">
            <div class="in-tile-l"><span>Current job</span><span id="inMJobState"></span></div>
            <div class="in-big num" id="inMJob">No job yet</div>
            <div class="in-sub num" id="inMJobSub"></div>
          </section>
          <section class="in-tile" aria-label="Key derivation">
            <div class="in-tile-l">Key derivation</div>
            <div class="in-big num" id="inMKdf">None</div>
            <div class="in-sub num" id="inMKdfSub"></div>
          </section>
        </div>
        <div class="in-ttools">
          <div class="in-evchips" role="group" aria-label="Event types">${chips}</div>
          <select class="input in-sel" id="inLevel" aria-label="Note level">
            <option value="info">All notes</option><option value="warn">Warnings and errors</option><option value="error">Errors only</option>
          </select>
          <select class="input in-sel" id="inJob" aria-label="Job"><option value="">All jobs</option></select>
          <input class="input in-tfilter" id="inTFilter" type="search" placeholder="Filter lines" autocomplete="off" spellcheck="false" aria-label="Filter lines">
          <button type="button" class="btn small" id="inFollow" aria-pressed="true">${ic('follow')}<span>Following</span></button>
          <button type="button" class="btn small" id="inSave">${V.icon('install')}<span>Save .jsonl</span></button>
          <button type="button" class="btn small ghost" id="inClear">${ic('trash')}<span>Clear</span></button>
        </div>
        <div class="in-stream">
          <div class="in-sscroll" id="inSScroll" tabindex="0" role="log" aria-label="Telemetry stream" aria-live="off">
            <div class="in-sbody" id="inSBody"><div class="in-srows" id="inSRows"></div></div>
            <div class="in-sempty empty" id="inSEmpty" hidden></div>
          </div>
          <div class="in-sfoot num muted" id="inSFoot"></div>
        </div>
      </div>`;
  }

  /* ------------------------------------------------------------------ open / close / height */
  const work = () => $('#work');
  const maxH = () => Math.max(MIN_H, Math.floor((work()?.clientHeight || 600) * 0.7));
  function applyHeight() {
    if (!drawer) return;
    // The work area shrinks while the drawer is open, so measure against its total (main + drawer + gap).
    const total = (work()?.clientHeight || 600);
    const max = Math.max(MIN_H, Math.floor(total * 0.7));
    prefs.h = clamp(prefs.h, MIN_H, max);
    drawer.style.height = `${prefs.h}px`;
    el.grip?.setAttribute('aria-valuenow', String(Math.round(prefs.h)));
  }

  function setToggleState() {
    const b = $('#inspectBtn');
    if (!b) return;
    b.setAttribute('aria-expanded', String(S.open));
    b.setAttribute('aria-pressed', String(S.open));
    b.classList.toggle('on', S.open);
  }

  function open(tab, opts = {}) {
    if (!drawer) return;
    if (opts && opts.entry !== undefined) {
      S.entryFilter = opts.entry ? String(opts.entry).replace(/^\/+/, '') : null;
      if (S.entryFilter) { S.q = ''; if (el.filter) el.filter.value = ''; }
      rebuildView();
    }
    if (tab && TAB_KEYS.includes(tab)) { S.tab = tab; prefs.tab = tab; savePrefs(); }
    if (!S.open) {
      S.open = true;
      drawer.hidden = false;
      applyHeight();
      drawer.classList.add('in-enter');
      setTimeout(() => drawer.classList.remove('in-enter'), 260);
    }
    setToggleState();
    setTab(S.tab, false);
    ensureData();
    mockStart();
    raf(() => { applyHeight(); renderActive(true); });
  }
  function close(returnFocus) {
    if (!drawer || !S.open) return;
    S.open = false;
    drawer.hidden = true;
    V.hideTip?.();
    stopMetricsTimer();
    setToggleState();
    if (returnFocus) $('#inspectBtn')?.focus();
  }
  const toggle = () => (S.open ? close(false) : open());
  function refresh() {
    if (!V.S.archive) { S.stale = true; clearData(); renderAll(); return; }
    S.stale = true;
    load();
  }

  /* ------------------------------------------------------------------ tabs */
  let teleFetched = false;
  function setTab(tab, focus) {
    S.tab = tab; prefs.tab = tab; savePrefs();
    for (const b of $$('.in-tab', drawer)) {
      const on = b.dataset.tab === tab;
      b.setAttribute('aria-selected', String(on));
      b.tabIndex = on ? 0 : -1;
      if (on && focus) b.focus();
    }
    for (const k of TAB_KEYS) $(`#inPane-${k}`, drawer).hidden = k !== tab;
    el.lockBtn.hidden = !(S.locked && S.rep && tab !== 'telemetry');
    el.refresh.hidden = tab === 'telemetry';
    el.sum.hidden = tab === 'telemetry';
    V.hideTip?.();
    if (tab === 'telemetry') {
      if (!teleFetched) { teleFetched = true; fetchHistory(); }
      startMetricsTimer();
    } else stopMetricsTimer();
    if (S.open) raf(() => renderActive(true));
  }

  /* ------------------------------------------------------------------ rendering: states and dispatch */
  function renderAll() {
    renderStates();
    renderSummary();
    renderActive(true);
  }
  function renderSummary() {
    const has = S.rep && S.state === 'ready';
    el.lockBtn.hidden = !(S.locked && S.rep && S.tab !== 'telemetry');
    el.sum.textContent = has
      ? `${String(S.rep.format || '').toUpperCase()}, ${num(S.chunks.length)}${S.rep.chunksTruncated ? '+' : ''} chunks, ${V.fmt.bytes(S.rep.fileSize)}`
      : '';
  }
  function renderStates() {
    const ready = S.state === 'ready';
    for (const k of ['map', 'chunks', 'header']) {
      const pane = $(`#inPane-${k}`, drawer);
      const box = $('[data-state]', pane);
      const content = $('.in-content', pane);
      box.hidden = ready;
      content.hidden = !ready;
      if (ready) continue;
      let h = '';
      if (S.state === 'none') {
        h = `<h3>Open an archive to inspect it</h3><p>The binary map, chunk list and header show up here once a file is open. Telemetry works without one.</p><button type="button" class="btn primary" data-do="open">${V.icon('open')}<span>Open an archive</span></button>`;
      } else if (S.state === 'loading' || S.state === 'idle') {
        h = '<h3>Reading the file structure</h3><p>This takes a moment for large archives.</p><div class="progress in-wait" aria-hidden="true"><i></i></div>';
      } else if (S.state === 'locked') {
        h = `<h3>This archive is locked</h3><p>Unlock to see names and hashes.</p><button type="button" class="btn primary" data-do="unlock">${V.icon('unlock')}<span>Unlock</span></button>`;
      } else {
        h = `<h3>Couldn't read this file</h3><p>${esc(S.err || 'Something went wrong.')} Check that the file still exists, then try again.</p><button type="button" class="btn" data-do="retry"><span>Try again</span></button>`;
      }
      box.innerHTML = h;
    }
  }
  function renderActive(force) {
    if (!S.open) return;
    if (S.tab === 'map') { if (S.state === 'ready') { layoutAndDraw(force); renderLegends(); renderDetail(); } }
    else if (S.tab === 'chunks') { if (S.state === 'ready') { renderChunksTop(); renderTHeaderSort(); renderRows(true); } }
    else if (S.tab === 'header') { if (S.state === 'ready') renderHeader(); }
    else { renderTele(true); }
  }

  /* ------------------------------------------------------------------ chunk selection */
  function select(i, { reveal = false, scroll = false } = {}) {
    S.sel = i;
    const c = S.chunks[i];
    renderDetail();
    paintGrid();
    drawBand();
    if (S.tab === 'chunks' || scroll) { renderRows(true); }
    if (c && reveal && c.entry) V.files?.reveal?.(c.entry);
  }

  /* ------------------------------------------------------------------ binary map: grid of chunks */
  const grid = { key: '', W: 0, H: 0, R: 1, rowH: 10, ch: 9, rowLen: 1, starts: null, off: null, n: 0 };
  function buildStarts() {
    const n = S.chunks.length;
    const st = new Float64Array(n + 1);
    for (let i = 0; i < n; i++) st[i + 1] = st[i] + Math.max(1, S.chunks[i].packed);
    grid.starts = st; grid.n = n;
  }
  function layoutAndDraw(force) {
    if (!el.gridWrap || el.gridWrap.hidden) return;
    drawBand();
    const W = el.gridWrap.clientWidth, H = el.gridWrap.clientHeight;
    el.gridEmpty.hidden = S.chunks.length > 0;
    if (!W || !H) return;
    const key = `${W}x${H}:${grid.n}:${window.devicePixelRatio}`;
    if (!force && key === grid.key) { paintGrid(); return; }
    grid.key = key;
    drawGridBase(W, H);
    paintGrid();
  }
  const SEQ_STEPS = 24;
  let seqTable = null;
  function seqColors() {
    if (seqTable) return seqTable;
    seqTable = [];
    for (let k = 0; k < SEQ_STEPS; k++) seqTable.push(V.seqColor((k + 0.5) / SEQ_STEPS));
    return seqTable;
  }
  const STORED = '#5d625d';
  function drawGridBase(W, H) {
    const n = grid.n;
    grid.W = W; grid.H = H;
    if (!grid.off) grid.off = document.createElement('canvas');
    const ctx = prep(grid.off, W, H);
    if (!n) return;
    const R = clamp(Math.round(Math.sqrt(n / 3)), 1, Math.max(1, Math.floor(H / 12)));
    const rowH = Math.min(H / R, 40);
    const ch = rowH >= 8 ? rowH - 1 : rowH;
    const total = grid.starts[n];
    const rowLen = total / R;
    Object.assign(grid, { R, rowH, ch, rowLen });
    const tab = seqColors();
    const chunks = S.chunks, st = grid.starts;
    const strip = Math.max(1, Math.min(2, Math.floor(ch / 4)));
    const encFill = 'rgba(243,244,243,.6)';
    let aR = -1, aPx = -1, aW = 0, aS = 0, aStored = 0, aEnc = 0;
    const flush = () => {
      if (aR < 0) return;
      ctx.fillStyle = aStored * 2 > aW ? STORED : tab[clamp(Math.floor((aS / aW) * SEQ_STEPS), 0, SEQ_STEPS - 1)];
      ctx.fillRect(aPx, aR * rowH, 1, ch);
      if (aEnc * 2 > aW) { ctx.fillStyle = encFill; ctx.fillRect(aPx, aR * rowH, 1, strip); }
      aR = -1; aW = 0; aS = 0; aStored = 0; aEnc = 0;
    };
    for (let i = 0; i < n; i++) {
      const c = chunks[i];
      const a = st[i] / rowLen, b = st[i + 1] / rowLen;
      const r0 = Math.min(R - 1, Math.floor(a)), r1 = Math.min(R - 1, Math.floor(b - 1e-9));
      for (let r = r0; r <= r1; r++) {
        const x0 = (Math.max(a, r) - r) * W, x1 = (Math.min(b, r + 1) - r) * W;
        const w = x1 - x0;
        if (w <= 0) continue;
        if (w < 1) {
          const px = Math.floor(x0);
          if (aR !== r || aPx !== px) { flush(); aR = r; aPx = px; }
          aW += w; aS += (c._sv == null ? 0 : c._sv) * w;
          if (c._st) aStored += w;
          if (c.encrypted) aEnc += w;
        } else {
          flush();
          ctx.fillStyle = c._st ? STORED : c._sv == null ? cssVar('--seq-unknown') : tab[clamp(Math.floor(c._sv * SEQ_STEPS), 0, SEQ_STEPS - 1)];
          const cw = w >= 4 ? w - 1 : w;
          ctx.fillRect(x0, r * rowH, cw, ch);
          if (c.encrypted) { ctx.fillStyle = encFill; ctx.fillRect(x0, r * rowH, cw, strip); }
        }
      }
    }
    flush();
  }
  function segsOf(i) {
    const out = [];
    const { R, rowH, ch, rowLen, W } = grid;
    if (i < 0 || i >= grid.n) return out;
    const a = grid.starts[i] / rowLen, b = grid.starts[i + 1] / rowLen;
    const r0 = Math.min(R - 1, Math.floor(a)), r1 = Math.min(R - 1, Math.floor(b - 1e-9));
    for (let r = r0; r <= r1; r++) {
      const x0 = (Math.max(a, r) - r) * W, x1 = (Math.min(b, r + 1) - r) * W;
      out.push({ x: x0, y: r * rowH, w: Math.max(x1 - x0, 2), h: ch });
    }
    return out;
  }
  function paintGrid() {
    const c = el.grid;
    if (!c || !grid.W || !grid.off) return;
    const ctx = prep(c, grid.W, grid.H);
    ctx.drawImage(grid.off, 0, 0, grid.W, grid.H);
    const outline = (i, dark, light) => {
      for (const s of segsOf(i)) {
        ctx.lineWidth = dark; ctx.strokeStyle = 'rgba(15,16,15,.9)';
        ctx.strokeRect(s.x - 0.5, s.y - 0.5, s.w + 1, s.h + 1);
        ctx.lineWidth = light; ctx.strokeStyle = '#f3f4f3';
        ctx.strokeRect(s.x - 0.5, s.y - 0.5, s.w + 1, s.h + 1);
      }
    };
    if (S.sel >= 0) outline(S.sel, 4, 2);
    if (S.hover >= 0 && S.hover !== S.sel) outline(S.hover, 3, 1);
  }
  function hitGrid(x, y) {
    if (!grid.n || !grid.W) return -1;
    const r = Math.floor(y / grid.rowH);
    if (r < 0 || r >= grid.R || x < 0 || x >= grid.W) return -1;
    const pos = (r + x / grid.W) * grid.rowLen;
    const st = grid.starts;
    let lo = 0, hi = grid.n - 1, ans = -1;
    while (lo <= hi) {
      const mid = (lo + hi) >> 1;
      if (st[mid] <= pos) { ans = mid; lo = mid + 1; } else hi = mid - 1;
    }
    return ans;
  }
  function chunkTip(c) {
    const who = c.entry ? esc(c.entry) : S.locked ? 'File name hidden until unlocked' : 'Not tied to one file';
    const off = c._off >= 0 ? `${hex8(c._off)} (${num(c._off)})` : 'Not recorded';
    const saved = c._st ? 'Stored without compression' : c._sv == null ? 'Saving unknown' : `${V.fmt.pct(c._sv)} saved`;
    return `<b>Chunk ${num(c.index)}</b><br>${who}<br>Offset ${off}<br>Header ${V.fmt.bytes(c.headerLen)}, packed ${V.fmt.bytes(c.packed)}, raw ${V.fmt.bytes(c.raw)}<br>${saved}, ${esc(c.codec)}${c.level != null ? ` level ${c.level}` : ''}${c.dictId != null ? `, dictionary ${c.dictId}` : ''}${c.encrypted ? ', encrypted' : ''}<br>${c.hash ? esc(shortHash(c.hash)) : (S.locked ? 'Hash hidden until unlocked' : 'No hash')}`;
  }
  function onGridMove(e) {
    const r = el.grid.getBoundingClientRect();
    const i = hitGrid(e.clientX - r.left, e.clientY - r.top);
    if (i !== S.hover) { S.hover = i; paintGrid(); }
    if (i < 0) { V.hideTip(); el.readout.textContent = 'Move over the map to read a byte offset.'; return; }
    const c = S.chunks[i];
    V.showTip(chunkTip(c), e.clientX, e.clientY);
    el.readout.textContent = c._off >= 0 ? `Chunk ${num(c.index)} starts at byte ${hex8(c._off)} (${num(c._off)})` : `Chunk ${num(c.index)}, offset not recorded`;
  }
  function onGridLeave() {
    if (S.hover !== -1) { S.hover = -1; paintGrid(); }
    V.hideTip();
    el.readout.textContent = 'Move over the map to read a byte offset.';
  }
  function onGridKey(e) {
    const n = S.chunks.length;
    if (!n) return;
    const cur = S.sel < 0 ? 0 : S.sel;
    const perRow = Math.max(1, Math.round(n / grid.R));
    let next = null;
    switch (e.key) {
      case 'ArrowRight': next = S.sel < 0 ? 0 : cur + 1; break;
      case 'ArrowLeft': next = S.sel < 0 ? 0 : cur - 1; break;
      case 'ArrowDown': next = cur + perRow; break;
      case 'ArrowUp': next = cur - perRow; break;
      case 'Home': next = 0; break;
      case 'End': next = n - 1; break;
      case 'Enter': { const c = S.chunks[cur]; if (c && c.entry) V.files?.reveal?.(c.entry); e.preventDefault(); return; }
      default: return;
    }
    e.preventDefault();
    select(clamp(next, 0, n - 1));
  }

  /* ------------------------------------------------------------------ binary map: region band */
  function bandLayout(W) {
    const regs = S.rep ? S.rep.regions : [];
    const total = regs.reduce((a, r) => a + (r.len || 0), 0) || S.rep?.fileSize || 0;
    if (!regs.length || !total) return [];
    const widths = regs.map((r) => ((r.len || 0) / total) * W);
    let excess = 0;
    for (let i = 0; i < widths.length; i++) if (regs[i].len > 0 && widths[i] < 3) { excess += 3 - widths[i]; widths[i] = 3; }
    if (excess > 0) {
      let big = 0;
      for (let i = 1; i < widths.length; i++) if (widths[i] > widths[big]) big = i;
      widths[big] = Math.max(3, widths[big] - excess);
    }
    let x = 0;
    return regs.map((r, i) => { const s = { r, x0: x, x1: x + widths[i] }; x += widths[i]; return s; });
  }
  function bandSegAt(x) {
    const segs = el.band._segs || [];
    for (let i = 0; i < segs.length; i++) if (x >= segs[i].x0 && x < segs[i].x1) return i;
    return -1;
  }
  function drawBand() {
    const c = el.band;
    if (!c || !S.rep) return;
    const W = c.clientWidth, H = 34;
    if (!W) return;
    const ctx = prep(c, W, H);
    const segs = bandLayout(W);
    c._segs = segs;
    ctx.save();
    rr(ctx, 0, 0, W, H, 8);
    ctx.clip();
    ctx.fillStyle = cssVar('--panel-2');
    ctx.fillRect(0, 0, W, H);
    segs.forEach((s, i) => {
      const w = s.x1 - s.x0;
      const gap = w > 5 ? 2 : 0;
      ctx.fillStyle = kindColor(s.r.kind);
      ctx.fillRect(s.x0, 0, w - gap, H);
      if (s.r.kind === 'gap') {
        ctx.save();
        ctx.beginPath(); ctx.rect(s.x0, 0, w - gap, H); ctx.clip();
        ctx.strokeStyle = 'rgba(255,255,255,.28)'; ctx.lineWidth = 1.5;
        for (let k = s.x0 - H; k < s.x1; k += 7) { ctx.beginPath(); ctx.moveTo(k, H); ctx.lineTo(k + H, 0); ctx.stroke(); }
        ctx.restore();
      }
      if (w >= 64) {
        ctx.font = `600 12px ${FONT}`;
        ctx.fillStyle = s.r.kind === 'gap' ? '#f3f4f3' : '#0f100f';
        ctx.textBaseline = 'middle';
        let t = s.r.label || kindInfo(s.r.kind)[1];
        const max = w - 16;
        while (t.length > 1 && ctx.measureText(t).width > max) t = t.slice(0, -2);
        if (ctx.measureText(t).width <= max) ctx.fillText(t === (s.r.label || kindInfo(s.r.kind)[1]) ? t : `${t}…`, s.x0 + 8, H / 2 + 0.5);
      }
      if (i === S.bandHover) { ctx.fillStyle = 'rgba(255,255,255,.2)'; ctx.fillRect(s.x0, 0, w, H); }
    });
    // marker for the selected chunk
    const c0 = S.chunks[S.sel];
    if (c0 && c0._off >= 0) {
      const x = xOfOffset(c0._off, segs);
      if (x != null) {
        ctx.fillStyle = 'rgba(15,16,15,.9)'; ctx.fillRect(x - 2, 0, 5, H);
        ctx.fillStyle = '#f3f4f3'; ctx.fillRect(x - 1, 0, 3, H);
      }
    }
    ctx.restore();
  }
  function xOfOffset(off, segs) {
    for (const s of segs) {
      const r = s.r;
      if (off >= r.offset && off < r.offset + r.len) return s.x0 + ((off - r.offset) / Math.max(1, r.len)) * (s.x1 - s.x0);
    }
    return null;
  }
  function onBandMove(e) {
    const rect = el.band.getBoundingClientRect();
    const x = e.clientX - rect.left;
    const i = bandSegAt(x);
    if (i !== S.bandHover) { S.bandHover = i; drawBand(); }
    if (i < 0) { V.hideTip(); return; }
    const s = el.band._segs[i];
    const r = s.r;
    const off = Math.floor(r.offset + ((x - s.x0) / Math.max(1, s.x1 - s.x0)) * r.len);
    el.readout.textContent = `Byte ${hex8(off)} (${num(off)}) in ${(r.label || kindInfo(r.kind)[1]).toLowerCase()}`;
    const share = S.rep.fileSize ? V.fmt.pct(r.len / S.rep.fileSize) : '';
    V.showTip(`<b>${esc(r.label || kindInfo(r.kind)[1])}</b><br>Starts at ${hex8(r.offset)} (${num(r.offset)})<br>${V.fmt.bytes(r.len)} (${num(r.len)} bytes)${share ? `, ${share} of the file` : ''}`, e.clientX, e.clientY);
  }
  function onBandLeave() {
    if (S.bandHover !== -1) { S.bandHover = -1; drawBand(); }
    V.hideTip();
    el.readout.textContent = 'Move over the map to read a byte offset.';
  }

  function renderLegends() {
    const kinds = new Set((S.rep?.regions || []).map((r) => r.kind));
    el.regLegend.innerHTML = REGION_KINDS.filter((k) => kinds.has(k[0])).map((k) => {
      const total = S.rep.regions.filter((r) => r.kind === k[0]).reduce((a, r) => a + r.len, 0);
      return `<li><i class="in-sw${k[0] === 'gap' ? ' hatch' : ''}" style="background:${k[2] ? `var(${k[2]})` : '#2c2f2c'}"></i>${k[1]}<b class="num">${V.fmt.bytes(total)}</b></li>`;
    }).join('');
    const ramp = `linear-gradient(90deg, ${[0, 1, 2, 3, 4, 5].map((i) => `var(--seq-${i})`).join(',')})`;
    el.chLegend.innerHTML = `
      <span class="in-chleg-t">Each cell is a chunk, sized by packed bytes, in file order.</span>
      <span class="in-ramp"><span class="num">0% saved</span><i style="background:${ramp}"></i><span class="num">100% saved</span></span>
      <span class="in-key"><i class="in-sw" style="background:${STORED}"></i>Stored</span>
      <span class="in-key"><i class="in-sw in-enc" style="background:${cssVar('--seq-3')}"></i>Encrypted</span>`;
  }

  function renderDetail() {
    const c = S.chunks[S.sel];
    if (!c) {
      const st = S.stats;
      const codecs = st ? st.codecs.slice(0, 5).map(([k, v]) => `<dt>${esc(k)}</dt><dd class="num">${plural(v, 'chunk', 'chunks')}</dd>`).join('') : '';
      el.detail.innerHTML = `
        <h3 class="in-dt">Chunk details</h3>
        <p class="muted">${S.chunks.length ? 'Select a chunk on the map to see its offset, sizes, codec and hash.' : 'This format does not list separate chunks.'}</p>
        ${st && S.chunks.length ? `<dl class="kv in-kv"><dt>Chunks</dt><dd class="num">${num(S.chunks.length)}${S.rep.chunksTruncated ? ' (first ones only)' : ''}</dd><dt>Stored</dt><dd class="num">${num(st.stored)}</dd><dt>Encrypted</dt><dd class="num">${num(st.encrypted)}</dd>${codecs}</dl>` : ''}`;
      return;
    }
    const where = c.entry ? `<span class="in-path" data-tip="${esc(c.entry)}">${esc(c.entry)}</span>` : `<span class="faint">${S.locked ? 'Hidden until unlocked' : 'Not tied to one file'}</span>`;
    el.detail.innerHTML = `
      <h3 class="in-dt">Chunk ${num(c.index)}</h3>
      <dl class="kv in-kv">
        <dt>File</dt><dd>${where}</dd>
        <dt>Offset</dt><dd>${c._off >= 0 ? `<span class="mono">${hex8(c._off)}</span><span class="muted num"> (${num(c._off)})</span>` : '<span class="faint">Not recorded</span>'}</dd>
        <dt>Header</dt><dd class="num">${V.fmt.bytes(c.headerLen)}</dd>
        <dt>Packed</dt><dd class="num">${V.fmt.bytes(c.packed)}</dd>
        <dt>Raw</dt><dd class="num">${V.fmt.bytes(c.raw)}</dd>
        <dt>Saved</dt><dd class="num">${c._st ? 'Stored as is' : c._sv == null ? 'Unknown' : V.fmt.pct(c._sv)}</dd>
        <dt>Codec</dt><dd>${esc(c.codec)}${c.level != null ? `, level ${c.level}` : ''}</dd>
        <dt>Dictionary</dt><dd class="num">${c.dictId != null ? c.dictId : 'None'}</dd>
        <dt>Encrypted</dt><dd>${c.encrypted ? 'Yes' : 'No'}</dd>
        <dt>Hash</dt><dd>${c.hash ? `<span class="in-hashrow"><span class="mono in-hashfull">${esc(c.hash)}</span><button type="button" class="icon-btn in-cp" data-copy="${esc(c.hash)}" aria-label="Copy hash">${V.icon('copy')}</button></span>` : `<span class="faint">${S.locked ? 'Hidden until unlocked' : 'Not recorded'}</span>`}</dd>
      </dl>
      <div class="in-dact">
        <button type="button" class="btn small" data-do="reveal" ${c.entry ? '' : 'disabled'}>${V.icon('files')}<span>Show in Files</span></button>
        <button type="button" class="btn small ghost" data-do="intable">${V.icon('sort')}<span>Show in chunk list</span></button>
      </div>`;
  }

  /* ------------------------------------------------------------------ chunks table */
  const ROW_H = 36, OVERSCAN = 8;
  const SORTERS = {
    index: (c) => c.index, offset: (c) => c._off, headerLen: (c) => c.headerLen, packed: (c) => c.packed, raw: (c) => c.raw,
    saved: (c) => (c._sv == null ? (c._st ? 0 : -1) : c._sv), codec: (c) => c.codec, level: (c) => (c.level == null ? -1e9 : c.level),
    dictId: (c) => (c.dictId == null ? -1 : c.dictId), hash: (c) => c.hash || '', entry: (c) => c.entry || '',
  };
  let filterTimer = 0;
  function rebuildView() {
    let list = S.chunks;
    const ef = S.entryFilter;
    if (ef) {
      const pre = `${ef}/`;
      list = list.filter((c) => c.entry && (c.entry === ef || c.entry.startsWith(pre)));
    }
    const q = S.q.trim().toLowerCase();
    if (q) {
      list = list.filter((c) => {
        if (c._s == null) c._s = `${c.index} ${c._off >= 0 ? hex8(c._off).toLowerCase() : ''} ${c.codec} ${c.hash || ''} ${(c.entry || '').toLowerCase()}`.toLowerCase();
        return c._s.includes(q);
      });
    }
    const { key, dir } = S.sort;
    if (!(key === 'index' && dir === 1)) {
      const f = SORTERS[key];
      list = list.slice().sort((a, b) => {
        const x = f(a), y = f(b);
        const c = x < y ? -1 : x > y ? 1 : 0;
        return (c || a.index - b.index) * dir;
      });
    } else if (list === S.chunks) list = list.slice();
    S.view = list;
    if (el.tScroll) { el.tScroll.scrollTop = 0; tRange.s = tRange.e = -1; }
  }
  const tRange = { s: -1, e: -1 };
  function renderChunksTop() {
    const total = S.chunks.length;
    el.count.textContent = S.view.length === total ? `${num(total)} chunks` : `${num(S.view.length)} of ${num(total)} chunks`;
    el.entryChip.hidden = !S.entryFilter;
    if (S.entryFilter) {
      el.entryChip.innerHTML = `<span class="in-fchip-t">File: ${esc(S.entryFilter)}</span>${V.icon('close')}`;
      el.entryChip.setAttribute('aria-label', `Showing only ${S.entryFilter}. Clear this filter.`);
    }
    const tr = S.rep && S.rep.chunksTruncated;
    el.trunc.hidden = !tr;
    if (tr) el.trunc.innerHTML = `<span class="status warning">${V.icon('warn')}<span>This file has more chunks than the ${num(total)} listed. Only the first ${num(total)} are shown.</span></span>`;
    el.tScroll.setAttribute('aria-rowcount', String(S.view.length + 1));
    const empty = S.view.length === 0;
    el.tEmpty.hidden = !empty;
    if (empty) {
      el.tEmpty.innerHTML = S.entryFilter
        ? `<h3>No chunks match this file</h3><p>${S.locked ? 'File names are hidden until the archive is unlocked.' : 'This format may pack several files into one block.'} Clear the file filter to see every chunk.</p>`
        : S.chunks.length ? '<h3>No chunks match</h3><p>Check the spelling or clear the filter.</p>' : '<h3>No chunks to list</h3><p>This format does not expose separate chunks.</p>';
    }
  }
  function renderTHeaderSort() {
    for (const c of $$('.in-hc', el.tHead)) {
      const on = c.dataset.k === S.sort.key;
      c.setAttribute('aria-sort', on ? (S.sort.dir > 0 ? 'ascending' : 'descending') : 'none');
      const ind = $('.in-sort', c);
      ind.innerHTML = on ? V.icon('up') : '';
      ind.classList.toggle('desc', on && S.sort.dir < 0);
    }
  }
  function renderRows(force) {
    if (!el.tScroll || el.tScroll.offsetParent === null && !force) return;
    const n = S.view.length;
    el.tBody.style.height = `${n * ROW_H}px`;
    if (!n) { el.tRows.innerHTML = ''; tRange.s = tRange.e = -1; return; }
    const top = el.tScroll.scrollTop;
    const vh = el.tScroll.clientHeight || 400;
    const vs = Math.floor(top / ROW_H), ve = Math.ceil((top + vh) / ROW_H);
    if (!force && tRange.s >= 0 && vs >= tRange.s && ve <= tRange.e) return;
    const s = Math.max(0, vs - OVERSCAN), e = Math.min(n, ve + OVERSCAN);
    const parts = [];
    for (let i = s; i < e; i++) parts.push(rowHtml(S.view[i], i));
    el.tRows.innerHTML = parts.join('');
    el.tRows.style.transform = `translateY(${s * ROW_H}px)`;
    tRange.s = s; tRange.e = e;
  }
  function rowHtml(c, vi) {
    const sel = c._i === S.sel;
    let saved;
    if (c._st) saved = '<span class="in-stored">Stored</span>';
    else if (c._sv == null) saved = '<span class="faint">Unknown</span>';
    else saved = `<span class="in-sbar"><i style="width:${(c._sv * 100).toFixed(0)}%;background:${V.seqColor(c._sv)}"></i></span><span class="num muted">${V.fmt.pct(c._sv)}</span>`;
    const hash = c.hash
      ? `<span class="mono in-hash" data-tip="${esc(c.hash)}">${esc(shortHash(c.hash))}</span><button type="button" class="icon-btn in-cp" data-copy="${esc(c.hash)}" aria-label="Copy hash of chunk ${c.index}">${V.icon('copy')}</button>`
      : `<span class="faint">${S.locked ? 'Hidden' : 'None'}</span>`;
    const entry = c.entry ? `<span data-tip="${esc(c.entry)}">${esc(c.entry)}</span>` : `<span class="faint">${S.locked ? 'Hidden' : 'None'}</span>`;
    return `<div class="in-row${sel ? ' sel' : ''}" role="row" aria-selected="${sel}" aria-rowindex="${vi + 2}" data-i="${c._i}">`
      + `<div class="num right" role="gridcell">${num(c.index)}</div>`
      + `<div role="gridcell">${c._off >= 0 ? `<span class="mono">${hex8(c._off)}</span>` : '<span class="faint">None</span>'}</div>`
      + `<div class="num right" role="gridcell">${num(c.headerLen)}</div>`
      + `<div class="num right" role="gridcell" data-tip="${num(c.packed)} bytes">${V.fmt.bytes(c.packed)}</div>`
      + `<div class="num right" role="gridcell" data-tip="${num(c.raw)} bytes">${V.fmt.bytes(c.raw)}</div>`
      + `<div class="in-saved" role="gridcell">${saved}</div>`
      + `<div role="gridcell">${esc(c.codec)}</div>`
      + `<div class="num right" role="gridcell">${c.level != null ? c.level : '<span class="faint">None</span>'}</div>`
      + `<div class="num right" role="gridcell">${c.dictId != null ? c.dictId : '<span class="faint">None</span>'}</div>`
      + `<div class="in-hcell" role="gridcell">${hash}</div>`
      + `<div role="gridcell">${entry}</div></div>`;
  }
  function tableKey(e) {
    const n = S.view.length;
    if (!n) return;
    const page = Math.max(1, Math.floor((el.tScroll.clientHeight - ROW_H) / ROW_H) - 1);
    let vi = S.sel >= 0 ? S.view.findIndex((c) => c._i === S.sel) : -1;
    let next = null;
    switch (e.key) {
      case 'ArrowDown': next = vi < 0 ? 0 : vi + 1; break;
      case 'ArrowUp': next = vi < 0 ? 0 : vi - 1; break;
      case 'PageDown': next = (vi < 0 ? 0 : vi) + page; break;
      case 'PageUp': next = (vi < 0 ? 0 : vi) - page; break;
      case 'Home': next = 0; break;
      case 'End': next = n - 1; break;
      case 'Enter': { const c = S.chunks[S.sel]; if (c && c.entry) V.files?.reveal?.(c.entry); e.preventDefault(); return; }
      default: return;
    }
    e.preventDefault();
    vi = clamp(next, 0, n - 1);
    const top = vi * ROW_H, sc = el.tScroll;
    if (top < sc.scrollTop) sc.scrollTop = top;
    else if (top + ROW_H > sc.scrollTop + sc.clientHeight - ROW_H) sc.scrollTop = Math.max(0, top + ROW_H - (sc.clientHeight - ROW_H));
    S.sel = S.view[vi]._i;
    renderRows(true);
    renderDetail();
  }
  function showInTable(i) {
    S.q = ''; if (el.filter) el.filter.value = '';
    S.entryFilter = null;
    S.sort = { key: 'index', dir: 1 };
    rebuildView();
    S.sel = i;
    setTab('chunks', false);
    raf(() => {
      renderChunksTop(); renderTHeaderSort();
      const vi = S.view.findIndex((c) => c._i === i);
      el.tScroll.scrollTop = Math.max(0, vi * ROW_H - el.tScroll.clientHeight / 2);
      renderRows(true);
    });
  }

  /* ------------------------------------------------------------------ header tab */
  function renderHeader() {
    const r = S.rep;
    if (!r) return;
    const t = r.totals || {};
    const saved = t.raw > 0 ? 1 - t.packed / t.raw : null;
    const tile = (label, big, sub) => `<div class="in-tile"><div class="in-tile-l">${label}</div><div class="in-big num">${big}</div><div class="in-sub num">${sub || ''}</div></div>`;
    const tiles = [
      tile('File size', V.fmt.bytes(r.fileSize), `${num(r.fileSize)} bytes`),
      tile('Unpacked', V.fmt.bytes(t.raw || 0), `${plural(t.files || 0, 'file', 'files')}${t.dirs ? `, ${plural(t.dirs, 'folder', 'folders')}` : ''}`),
      tile('Packed', V.fmt.bytes(t.packed || 0), t.raw > 0 ? `${V.fmt.pct(t.packed / t.raw)} of the original` : ''),
      tile('Saved', saved == null ? 'Unknown' : V.fmt.pct(Math.max(0, saved)), t.raw > 0 ? `${V.fmt.bytes(Math.max(0, t.raw - t.packed))} smaller` : ''),
      tile('Overhead', V.fmt.bytes(t.overhead || 0), r.fileSize ? `${V.fmt.pct((t.overhead || 0) / r.fileSize)} of the file` : ''),
      tile('Entries', num(t.entries || 0), r.version ? `Format version ${esc(r.version)}` : ''),
    ].join('');

    const bytes = String(r.magicHex || '').trim().split(/\s+/).filter(Boolean);
    const ascii = Array.from(String(r.magicAscii || ''));
    const magic = bytes.length
      ? `<div class="in-magic" role="group" aria-label="First bytes of the file">${bytes.map((b, i) => `<div class="in-byte"><span class="mono">${esc(b)}</span><span class="mono in-asc">${esc(ascii[i] && ascii[i] !== ' ' ? ascii[i] : (ascii[i] === ' ' ? '\u00a0' : '.'))}</span></div>`).join('')}</div>`
      : '<p class="muted">No magic bytes were read.</p>';

    const e = r.encryption;
    let enc;
    if (!e) {
      enc = `<section class="card in-card"><h3 class="in-ct">Encryption</h3><p class="status good">${V.icon('check')}<span>Not encrypted</span></p><p class="muted">Anyone with the file can read its contents.</p></section>`;
    } else {
      const row = (k, v) => `<dt>${k}</dt><dd>${v}</dd>`;
      const hexv = (h) => (h ? `<span class="mono in-hexv">${esc(h)}</span>` : '<span class="faint">Not recorded</span>');
      enc = `<section class="card in-card"><h3 class="in-ct">Encryption</h3>
        <div class="in-enc-st">
          <span class="status ${e.unlocked ? 'good' : 'warning'}">${V.icon(e.unlocked ? 'unlock' : 'lock')}<span>${e.unlocked ? 'Unlocked' : 'Locked'}</span></span>
          <span class="status ${e.namesEncrypted ? 'warning' : 'good'}">${V.icon(e.namesEncrypted ? 'eyeOff' : 'eye')}<span>${e.namesEncrypted ? 'File names hidden' : 'File names visible'}</span></span>
          ${e.unlocked ? '' : '<button type="button" class="btn small" data-do="unlock">Unlock</button>'}
        </div>
        <dl class="kv in-kv">
          ${row('Key derivation', esc(e.kdf || 'Unknown'))}
          ${e.mCostKib != null ? row('Memory', V.fmt.bytes(e.mCostKib * 1024)) : ''}
          ${e.tCost != null ? row('Passes', num(e.tCost)) : ''}
          ${e.pCost != null ? row('Lanes', num(e.pCost)) : ''}
          ${row('Salt', hexv(e.saltHex))}
          ${row('Cipher', esc(e.aead || 'Unknown'))}
          ${row('Nonce', hexv(e.nonceHex))}
          ${row('Key check', hexv(e.keyCheckHex))}
        </dl></section>`;
    }

    const groups = new Map();
    for (const f of r.fields) { if (!groups.has(f.group)) groups.set(f.group, []); groups.get(f.group).push(f); }
    const fieldCards = [...groups.entries()].map(([g, list]) => `
      <section class="card in-card"><h3 class="in-ct">${esc(g || 'Fields')}</h3>
        <dl class="in-fields">${list.map((f) => `<dt>${esc(f.label)}</dt><dd>${esc(f.value)}</dd><dd class="in-foff">${f.offset != null ? `<span class="mono" data-tip="Byte ${num(f.offset)}">${hex8(f.offset)}</span>` : ''}</dd>`).join('')}</dl>
      </section>`).join('');

    const warn = r.warnings.length
      ? `<section class="card in-card in-warn"><h3 class="in-ct">Warnings</h3><ul class="in-wlist">${r.warnings.map((w) => `<li class="status warning">${V.icon('warn')}<span><b>Warning</b> ${esc(w)}</span></li>`).join('')}</ul></section>`
      : `<section class="card in-card"><h3 class="in-ct">Warnings</h3><p class="status good">${V.icon('check')}<span>No problems found</span></p></section>`;

    el.hdr.innerHTML = `
      <div class="in-tiles">${tiles}</div>
      <div class="in-hgrid">
        <section class="card in-card in-card-magic"><h3 class="in-ct">Magic bytes</h3>${magic}<p class="muted in-mnote">The first ${bytes.length} bytes, as hex with the matching text underneath.</p></section>
        ${enc}
        ${warn}
        ${fieldCards}
      </div>`;
  }

  /* ------------------------------------------------------------------ telemetry */
  const TELE_EVS = [['job_start', 'job start'], ['chunk', 'chunk'], ['file', 'file'], ['throughput', 'throughput'], ['kdf', 'key derivation'], ['job_end', 'job end'], ['note', 'note'], ['other', 'other']];
  const EVC = { job_start: '--t-image', chunk: '--t-code', file: '--t-doc', throughput: '--t-program', kdf: '--t-audio', job_end: '--t-video', note: '--t-folder', other: '--t-other' };
  const EVL = Object.fromEntries(TELE_EVS);
  const CAP = 20000, TL_H = 30;
  const T = {
    lines: [], fv: [], seq: 0, counts: {}, evOn: new Set(TELE_EVS.map((e) => e[0])), level: 'info', job: '', q: '',
    follow: true, unseen: 0, dirty: false, queued: false, rs: -1, re: -1,
    thr: [], jobs: new Map(), jobOrder: [], cur: null, lat: [], jobsDirty: true, lastMetrics: 0,
  };
  for (const [k] of TELE_EVS) T.counts[k] = 0;
  const LEVEL_RANK = { info: 0, warn: 1, error: 2 };

  function mk(s, at) {
    let o = null;
    try { o = JSON.parse(s); } catch { o = null; }
    const known = o && typeof o === 'object' && EVL[o.ev] && o.ev !== 'other';
    return { n: ++T.seq, raw: s, o: known ? o : null, ev: known ? o.ev : 'other', job: known && o.job != null ? String(o.job) : '', ts: known && +o.ts_ms ? +o.ts_ms : 0, at };
  }
  function matches(r) {
    if (!T.evOn.has(r.ev)) return false;
    if (T.job && r.job !== T.job) return false;
    if (T.level !== 'info' && r.ev === 'note') {
      const lv = LEVEL_RANK[r.o && r.o.level] ?? 0;
      if (lv < LEVEL_RANK[T.level]) return false;
    }
    if (T.q && !r.raw.toLowerCase().includes(T.q)) return false;
    return true;
  }
  function track(r, hist) {
    const o = r.o;
    if (!o) return;
    const id = r.job;
    let j = T.jobs.get(id);
    if (!j) {
      j = { id, threads: null, detail: '', bin: 0, bout: 0, ended: false, ok: null, ms: null, kdf: null, busy: null };
      T.jobs.set(id, j); T.jobOrder.push(id); T.jobsDirty = true;
      if (T.jobOrder.length > 60) T.jobs.delete(T.jobOrder.shift());
    }
    if (!hist && T.cur !== id) { T.cur = id; T.lat = []; }
    else if (hist && T.cur == null) T.cur = id;
    switch (o.ev) {
      case 'job_start': j.threads = o.threads; j.detail = o.detail || ''; j.ended = false; break;
      case 'chunk':
        j.bin += +o.raw || 0; j.bout += +o.packed || 0;
        if (id === T.cur && +o.micros > 0) T.lat.push(+o.micros);
        break;
      case 'file': if (id === T.cur && +o.micros > 0) T.lat.push(+o.micros); break;
      case 'throughput':
        j.busy = o.busy_threads;
        T.thr.push({ at: r.at, v: +o.mb_per_s || 0 });
        break;
      case 'kdf': j.kdf = o; break;
      case 'job_end':
        j.ended = true; j.ok = !!o.ok; j.ms = o.millis; j.busy = 0;
        if (+o.bytes_in > 0) j.bin = +o.bytes_in;
        if (+o.bytes_out > 0) j.bout = +o.bytes_out;
        break;
      default: break;
    }
    if (T.lat.length > 4000) T.lat = T.lat.slice(-2000);
  }
  function capLines() {
    if (T.lines.length <= CAP) return;
    const drop = T.lines.splice(0, T.lines.length - CAP);
    for (const r of drop) T.counts[r.ev]--;
    const first = T.lines[0].n;
    let k = 0;
    while (k < T.fv.length && T.fv[k].n < first) k++;
    if (k) T.fv.splice(0, k);
  }
  function ingestLive(arr) {
    if (!Array.isArray(arr) || !arr.length) return;
    const now = Date.now();
    for (const s of arr) {
      if (typeof s !== 'string' || !s.trim()) continue;
      const r = mk(s, now);
      T.lines.push(r);
      T.counts[r.ev]++;
      track(r, false);
      if (matches(r)) { T.fv.push(r); if (!T.follow) T.unseen++; }
    }
    capLines();
    scheduleTele();
  }
  function scheduleTele() {
    if (!S.open || S.tab !== 'telemetry') { T.dirty = true; return; }
    if (T.queued) return;
    T.queued = true;
    raf(() => { T.queued = false; renderTele(false); });
  }
  async function fetchHistory() {
    let arr = [];
    try { arr = await V.call('telemetry_recent'); } catch { arr = []; }
    if (!Array.isArray(arr)) return;
    const seen = new Set(T.lines.map((l) => l.raw));
    const fresh = arr.filter((s) => typeof s === 'string' && s.trim() && !seen.has(s));
    if (!fresh.length) return;
    const now = Date.now();
    const recs = fresh.map((s) => mk(s, now));
    let maxTs = 0;
    for (const r of recs) if (r.ts > maxTs) maxTs = r.ts;
    for (const r of recs) { const d = maxTs - r.ts; r.at = r.ts && d < 3.6e6 ? now - d : now; }
    for (const r of recs) { T.counts[r.ev]++; track(r, true); }
    T.lines = recs.concat(T.lines);
    T.lines.forEach((l, i) => { l.n = i + 1; });
    T.seq = T.lines.length;
    capLines();
    T.fv = T.lines.filter(matches);
    T.dirty = true;
    scheduleTele();
  }
  function rebuildTele() {
    T.fv = T.lines.filter(matches);
    T.unseen = 0;
    T.rs = T.re = -1;
    scheduleTele();
  }
  let metricsTimer = 0;
  function startMetricsTimer() { if (!metricsTimer) metricsTimer = setInterval(() => { if (S.open && S.tab === 'telemetry') renderMetrics(); }, 500); }
  function stopMetricsTimer() { clearInterval(metricsTimer); metricsTimer = 0; }

  function pctile(arr, p) {
    if (!arr.length) return null;
    const s = Float64Array.from(arr).sort();
    return s[Math.min(s.length - 1, Math.floor(p * s.length))];
  }

  function renderTele(force) {
    if (!el.sScroll) return;
    T.dirty = false;
    // chip counts
    for (const b of $$('[data-count]', drawer)) b.textContent = num(T.counts[b.dataset.count] || 0);
    if (T.jobsDirty) renderJobOptions();
    renderMetrics();
    renderStream(force);
  }
  function renderJobOptions() {
    T.jobsDirty = false;
    const sel = el.job;
    const cur = sel.value;
    const items = T.jobOrder.slice(-30).reverse();
    sel.innerHTML = `<option value="">All jobs</option>${items.map((id) => { const j = T.jobs.get(id); return `<option value="${esc(id)}">Job ${esc(id)}${j && j.detail ? `, ${esc(j.detail)}` : ''}</option>`; }).join('')}`;
    sel.value = items.includes(cur) ? cur : '';
    if (sel.value !== T.job) T.job = sel.value;
  }
  function renderMetrics() {
    if (!el.mThr) return;
    const now = Date.now();
    while (T.thr.length && T.thr[0].at < now - 65000) T.thr.shift();
    const last = T.thr[T.thr.length - 1];
    const live = !!last && now - last.at < 3000;
    const v = live ? last.v : 0;
    el.mThr.textContent = `${v < 100 ? v.toFixed(1) : Math.round(v)} MB/s`;
    let peak = 0;
    for (const p of T.thr) if (p.at >= now - 60000 && p.v > peak) peak = p.v;
    el.mThrSub.textContent = live ? `Peak ${Math.round(peak)} MB/s in the last minute` : T.thr.length ? `Idle. Peak ${Math.round(peak)} MB/s in the last minute` : 'Idle';
    drawSpark(now, peak);

    const j = T.jobs.get(T.cur);
    if (!j) {
      el.mBusy.textContent = 'No job yet'; el.mBusyBar.style.width = '0'; el.mBusySub.textContent = 'Start an extract or create job to see activity.';
      el.mJob.textContent = 'No job yet'; el.mJobSub.textContent = ''; el.mJobState.innerHTML = '';
      el.mKdf.textContent = 'None'; el.mKdfSub.textContent = '';
    } else {
      const busy = j.ended ? 0 : (j.busy ?? 0);
      el.mBusy.textContent = j.threads != null ? `${busy} of ${j.threads}` : `${busy}`;
      el.mBusyBar.style.width = j.threads ? `${clamp((busy / j.threads) * 100, 0, 100)}%` : '0';
      el.mBusySub.textContent = j.ended ? 'The job has finished' : 'Worker threads working right now';
      el.mJob.textContent = `${V.fmt.bytes(j.bin)} in, ${V.fmt.bytes(j.bout)} out`;
      el.mJobSub.textContent = `${j.bin > 0 ? `${V.fmt.pct(j.bout / j.bin)} of the original` : 'No data yet'}${j.ended && j.ms != null ? `, took ${V.fmt.dur(j.ms)}` : ''}${j.detail ? `. ${j.detail}` : ''}`;
      el.mJobState.innerHTML = j.ended
        ? (j.ok ? `<span class="status good">${V.icon('check')}<span>Finished</span></span>` : `<span class="status critical">${V.icon('danger')}<span>Failed</span></span>`)
        : '<span class="chip accent">Running</span>';
      if (j.kdf) {
        el.mKdf.textContent = V.fmt.dur(+j.kdf.millis || 0);
        const k = j.kdf;
        el.mKdfSub.textContent = `${k.algorithm || 'Argon2id'}${k.m_cost_kib ? `, ${V.fmt.bytes(k.m_cost_kib * 1024)}` : ''}${k.t_cost ? `, ${k.t_cost} passes` : ''}${k.p_cost ? `, ${k.p_cost} lanes` : ''}`;
      } else { el.mKdf.textContent = 'None'; el.mKdfSub.textContent = 'No key derivation in this job'; }
    }
    const p50 = pctile(T.lat, 0.5), p95 = pctile(T.lat, 0.95);
    el.mLat.textContent = p50 == null ? 'No data' : micros(p50);
    el.mLatSub.textContent = p50 == null ? 'Median, with the 95th percentile' : `Median. 95th percentile ${micros(p95)}`;
  }
  function drawSpark(now, peak) {
    const c = el.spark;
    const W = c.clientWidth, H = c.clientHeight;
    if (!W || !H) return;
    const ctx = prep(c, W, H);
    const accent = cssVar('--accent-text');
    ctx.strokeStyle = 'rgba(255,255,255,.08)'; ctx.lineWidth = 1;
    ctx.beginPath(); ctx.moveTo(0, H - 0.5); ctx.lineTo(W, H - 0.5); ctx.stroke();
    const pts = T.thr.filter((p) => p.at >= now - 60000);
    c.setAttribute('aria-label', pts.length ? `Throughput over the last 60 seconds, peak ${Math.round(peak)} MB/s` : 'No throughput in the last 60 seconds');
    if (pts.length < 1) return;
    const max = Math.max(peak * 1.15, 1);
    const X = (at) => ((at - (now - 60000)) / 60000) * W;
    const Y = (v) => H - 2 - (v / max) * (H - 6);
    ctx.beginPath();
    pts.forEach((p, i) => { if (i) ctx.lineTo(X(p.at), Y(p.v)); else ctx.moveTo(X(p.at), Y(p.v)); });
    const lastP = pts[pts.length - 1];
    ctx.lineTo(Math.min(W, X(now)), Y(now - lastP.at < 3000 ? lastP.v : 0));
    ctx.strokeStyle = accent; ctx.lineWidth = 2; ctx.lineJoin = 'round'; ctx.stroke();
    ctx.lineTo(Math.min(W, X(now)), H); ctx.lineTo(X(pts[0].at), H); ctx.closePath();
    ctx.fillStyle = 'rgba(111,220,111,.12)'; ctx.fill();
    ctx.beginPath(); ctx.arc(X(lastP.at), Y(lastP.v), 3, 0, Math.PI * 2);
    ctx.fillStyle = accent; ctx.fill(); ctx.strokeStyle = cssVar('--panel'); ctx.lineWidth = 2; ctx.stroke();
  }

  function fmtTs(ts) {
    if (!ts) return '';
    if (ts > 1e11) { const d = new Date(ts); return `${d.toLocaleTimeString([], { hour12: false })}.${String(d.getMilliseconds()).padStart(3, '0')}`; }
    return `${(ts / 1000).toFixed(3)} s`;
  }
  function compactJson(r) {
    if (!r.o) return r.raw;
    const { ev, job, ts_ms, ...rest } = r.o; // eslint-disable-line no-unused-vars
    return JSON.stringify(rest);
  }
  function lineHtml(r, i) {
    const lv = r.ev === 'note' && r.o ? r.o.level : null;
    const lvl = lv === 'warn' ? `<span class="status warning in-lv">${V.icon('warn')}<span>Warning</span></span>`
      : lv === 'error' ? `<span class="status critical in-lv">${V.icon('danger')}<span>Error</span></span>` : '';
    return `<div class="in-line" role="row" data-i="${i}" aria-rowindex="${i + 1}">`
      + `<span class="num in-ltime">${esc(fmtTs(r.ts))}</span>`
      + `<span class="in-ev" style="--c:var(${EVC[r.ev]})"><i></i>${esc(EVL[r.ev])}</span>`
      + `<span class="in-ljob num" data-tip="Job ${esc(r.job)}">${r.job !== '' ? esc(r.job) : ''}</span>`
      + `${lvl}<span class="mono in-json" data-tip="${esc(r.raw.length > 600 ? `${r.raw.slice(0, 600)}…` : r.raw)}">${esc(compactJson(r))}</span>`
      + `<button type="button" class="icon-btn in-cp" data-copyline="${i}" aria-label="Copy this line" data-tip="Copy line">${V.icon('copy')}</button></div>`;
  }
  function renderStream(force) {
    const sc = el.sScroll;
    const n = T.fv.length;
    el.sBody.style.height = `${n * TL_H}px`;
    el.sEmpty.hidden = n > 0;
    if (!n) {
      el.sEmpty.innerHTML = T.lines.length
        ? '<h3>No lines match</h3><p>Change the event types, level or job, or clear the text filter.</p>'
        : `<h3>Waiting for telemetry</h3><p>Lines appear here as soon as a job runs. Each one is a JSON record.</p>`;
      el.sRows.innerHTML = ''; T.rs = T.re = -1;
    } else {
      if (T.follow) sc.scrollTop = sc.scrollHeight;
      const top = sc.scrollTop, vh = sc.clientHeight || 300;
      const vs = Math.floor(top / TL_H), ve = Math.ceil((top + vh) / TL_H);
      if (force || T.follow || T.rs < 0 || vs < T.rs || ve > T.re) {
        const s = Math.max(0, vs - 6), e = Math.min(n, ve + 6);
        const parts = [];
        for (let i = s; i < e; i++) parts.push(lineHtml(T.fv[i], i));
        el.sRows.innerHTML = parts.join('');
        el.sRows.style.transform = `translateY(${s * TL_H}px)`;
        T.rs = s; T.re = e;
      }
    }
    el.sFoot.textContent = `${num(n)} of ${num(T.lines.length)} lines${T.lines.length >= CAP ? ` (the newest ${num(CAP)} are kept)` : ''}`;
    renderFollowBtn();
  }
  function renderFollowBtn() {
    const b = el.follow;
    b.setAttribute('aria-pressed', String(T.follow));
    b.innerHTML = `${ic(T.follow ? 'follow' : 'pause')}<span>${T.follow ? 'Following' : `Paused${T.unseen ? `, ${num(T.unseen)} new` : ''}`}</span>`;
  }
  function onStreamScroll() {
    const sc = el.sScroll;
    const atBottom = sc.scrollHeight - sc.scrollTop - sc.clientHeight < 6;
    if (atBottom && !T.follow) { T.follow = true; T.unseen = 0; renderFollowBtn(); }
    else if (!atBottom && T.follow) { T.follow = false; renderFollowBtn(); }
    if (!T.queued) { T.queued = true; raf(() => { T.queued = false; renderStream(false); }); }
  }
  function saveJsonl() {
    const list = T.fv.length ? T.fv : T.lines;
    if (!list.length) { V.toast('There are no telemetry lines to save yet.', 'warning'); return; }
    const blob = new Blob([`${list.map((r) => r.raw).join('\n')}\n`], { type: 'application/x-ndjson' });
    const a = document.createElement('a');
    const d = new Date(), p = (x) => String(x).padStart(2, '0');
    a.href = URL.createObjectURL(blob);
    a.download = `vaultzip-telemetry-${d.getFullYear()}${p(d.getMonth() + 1)}${p(d.getDate())}-${p(d.getHours())}${p(d.getMinutes())}${p(d.getSeconds())}.jsonl`;
    document.body.append(a);
    a.click();
    a.remove();
    setTimeout(() => URL.revokeObjectURL(a.href), 4000);
    V.toast(`Saved ${plural(list.length, 'line', 'lines')} as ${a.download}`, 'good');
  }
  function clearTele() {
    T.lines = []; T.fv = []; T.counts = Object.fromEntries(TELE_EVS.map((e) => [e[0], 0]));
    T.thr = []; T.jobs = new Map(); T.jobOrder = []; T.cur = null; T.lat = []; T.jobsDirty = true; T.unseen = 0; T.rs = T.re = -1; T.follow = true;
    renderTele(true);
  }

  /* ------------------------------------------------------------------ events and wiring */
  function copyText(text, done) {
    const fallback = () => V.toast("Couldn't copy to the clipboard. Select the text and press Ctrl+C.", 'warning');
    try { navigator.clipboard.writeText(text).then(() => V.toast(done), fallback); } catch { fallback(); }
  }

  function wire() {
    // tabs
    const tabs = $('.in-tabs', drawer);
    tabs.addEventListener('click', (e) => { const b = e.target.closest('.in-tab'); if (b) setTab(b.dataset.tab, false); });
    tabs.addEventListener('keydown', (e) => {
      const i = TAB_KEYS.indexOf(S.tab);
      let n = null;
      if (e.key === 'ArrowRight') n = (i + 1) % TAB_KEYS.length;
      else if (e.key === 'ArrowLeft') n = (i - 1 + TAB_KEYS.length) % TAB_KEYS.length;
      else if (e.key === 'Home') n = 0;
      else if (e.key === 'End') n = TAB_KEYS.length - 1;
      if (n == null) return;
      e.preventDefault();
      setTab(TAB_KEYS[n], true);
    });
    el.close.addEventListener('click', () => close(true));
    el.refresh.addEventListener('click', refresh);
    el.lockBtn.addEventListener('click', unlock);

    // generic [data-do] buttons and copy buttons inside the drawer
    drawer.addEventListener('click', (e) => {
      const cp = e.target.closest('[data-copy]');
      if (cp) { e.stopPropagation(); copyText(cp.dataset.copy, 'Hash copied'); return; }
      const cl = e.target.closest('[data-copyline]');
      if (cl) { const r = T.fv[+cl.dataset.copyline]; if (r) copyText(r.raw, 'Line copied'); return; }
      const d = e.target.closest('[data-do]');
      if (!d) return;
      switch (d.dataset.do) {
        case 'open': V.pickAndOpen?.(); break;
        case 'unlock': unlock(); break;
        case 'retry': S.stale = true; load(); break;
        case 'reveal': { const c = S.chunks[S.sel]; if (c && c.entry) V.files?.reveal?.(c.entry); break; }
        case 'intable': if (S.sel >= 0) showInTable(S.sel); break;
        default: break;
      }
    });

    // esc closes; esc in a filled text field clears it first
    drawer.addEventListener('keydown', (e) => {
      if (e.key !== 'Escape') return;
      const t = e.target;
      if (t && t.matches && t.matches('input[type="search"]') && t.value) { t.value = ''; t.dispatchEvent(new Event('input')); e.stopPropagation(); return; }
      e.stopPropagation();
      close(true);
    });

    // grip
    const grip = el.grip;
    let drag = null;
    grip.addEventListener('pointerdown', (e) => {
      if (e.button !== 0) return;
      drag = { y: e.clientY, h: prefs.h };
      grip.setPointerCapture(e.pointerId);
      drawer.classList.add('in-dragging');
      document.body.classList.add('in-resizing');
      e.preventDefault();
    });
    grip.addEventListener('pointermove', (e) => {
      if (!drag) return;
      prefs.h = drag.h + (drag.y - e.clientY);
      applyHeight();
    });
    const endDrag = () => { if (!drag) return; drag = null; drawer.classList.remove('in-dragging'); document.body.classList.remove('in-resizing'); savePrefs(); };
    grip.addEventListener('pointerup', endDrag);
    grip.addEventListener('pointercancel', endDrag);
    grip.addEventListener('dblclick', () => { prefs.h = 380; applyHeight(); savePrefs(); });
    grip.addEventListener('keydown', (e) => {
      const step = e.shiftKey ? 80 : 24;
      if (e.key === 'ArrowUp') prefs.h += step;
      else if (e.key === 'ArrowDown') prefs.h -= step;
      else return;
      e.preventDefault();
      applyHeight(); savePrefs();
    });
    window.addEventListener('resize', () => { if (S.open) { applyHeight(); } });

    // map
    el.grid.addEventListener('mousemove', onGridMove);
    el.grid.addEventListener('mouseleave', onGridLeave);
    el.grid.addEventListener('click', (e) => {
      const r = el.grid.getBoundingClientRect();
      const i = hitGrid(e.clientX - r.left, e.clientY - r.top);
      if (i >= 0) select(i, { reveal: true });
    });
    el.grid.addEventListener('keydown', onGridKey);
    el.band.addEventListener('mousemove', onBandMove);
    el.band.addEventListener('mouseleave', onBandLeave);

    // chunks table
    el.tHead.addEventListener('click', (e) => {
      const b = e.target.closest('.in-th');
      if (!b) return;
      const k = b.dataset.k;
      S.sort = S.sort.key === k ? { key: k, dir: -S.sort.dir } : { key: k, dir: ['codec', 'hash', 'entry', 'index', 'offset'].includes(k) ? 1 : -1 };
      rebuildView(); renderChunksTop(); renderTHeaderSort(); renderRows(true);
    });
    let sraf = 0;
    el.tScroll.addEventListener('scroll', () => { if (sraf) return; sraf = raf(() => { sraf = 0; renderRows(false); }); }, { passive: true });
    el.tScroll.addEventListener('keydown', tableKey);
    el.tRows.addEventListener('mousedown', (e) => {
      if (e.target.closest('[data-copy]')) return;
      const r = e.target.closest('.in-row');
      if (!r) return;
      el.tScroll.focus({ preventScroll: true });
      S.sel = +r.dataset.i;
      renderRows(true); renderDetail();
    });
    el.tRows.addEventListener('dblclick', (e) => {
      const r = e.target.closest('.in-row');
      const c = r && S.chunks[+r.dataset.i];
      if (c && c.entry) V.files?.reveal?.(c.entry);
    });
    el.filter.addEventListener('input', () => {
      clearTimeout(filterTimer);
      filterTimer = setTimeout(() => { S.q = el.filter.value; rebuildView(); renderChunksTop(); renderRows(true); }, 130);
    });
    el.entryChip.addEventListener('click', () => { S.entryFilter = null; rebuildView(); renderChunksTop(); renderRows(true); });

    // telemetry
    for (const b of $$('.in-evchip', drawer)) {
      b.addEventListener('click', () => {
        const k = b.dataset.ev;
        const on = !T.evOn.has(k);
        if (on) T.evOn.add(k); else T.evOn.delete(k);
        b.setAttribute('aria-pressed', String(on));
        rebuildTele();
      });
    }
    el.level.addEventListener('change', () => { T.level = el.level.value; rebuildTele(); });
    el.job.addEventListener('change', () => { T.job = el.job.value; rebuildTele(); });
    let tq = 0;
    el.tFilter.addEventListener('input', () => { clearTimeout(tq); tq = setTimeout(() => { T.q = el.tFilter.value.trim().toLowerCase(); rebuildTele(); }, 130); });
    el.follow.addEventListener('click', () => {
      T.follow = !T.follow;
      if (T.follow) { T.unseen = 0; renderStream(true); } else renderFollowBtn();
    });
    el.save.addEventListener('click', saveJsonl);
    el.clear.addEventListener('click', clearTele);
    el.sScroll.addEventListener('scroll', onStreamScroll, { passive: true });

    // size changes
    let rz = 0;
    new ResizeObserver(() => {
      if (!S.open || rz) return;
      rz = raf(() => {
        rz = 0;
        if (S.tab === 'map' && S.state === 'ready') layoutAndDraw(false);
        else if (S.tab === 'chunks' && S.state === 'ready') renderRows(true);
        else if (S.tab === 'telemetry') { renderStream(true); renderMetrics(); }
      });
    }).observe(el.body);
  }

  function injectToggle() {
    const sr = $('#statusRight');
    if (!sr) return;
    const b = document.createElement('button');
    b.type = 'button';
    b.id = 'inspectBtn';
    b.className = 'btn ghost small in-toggle';
    b.setAttribute('aria-controls', 'drawer');
    b.setAttribute('aria-expanded', 'false');
    b.setAttribute('aria-pressed', 'false');
    b.setAttribute('data-tip', 'Inspect binary and telemetry (Ctrl+I)');
    b.innerHTML = `${ic('inspect')}<span>Inspect</span>`;
    b.addEventListener('click', toggle);
    const place = () => { if (!sr.contains(b)) sr.prepend(b); };
    place();
    // core rewrites the status text with textContent, which removes the button; put it back.
    new MutationObserver(place).observe(sr, { childList: true });
  }

  /* ------------------------------------------------------------------ boot */
  V.inspect = { open, close: () => close(false), toggle, refresh };

  if (build()) {
    wire();
    injectToggle();
    S.state = V.S.archive ? 'idle' : 'none';
    setTab(S.tab, false);
    renderStates();

    V.on('archive-opened', (info) => {
      const same = S.path && info && S.path === info.path;
      if (!same) { clearData(); }
      else S.stale = true;
      S.state = same && S.rep ? S.state : 'idle';
      if (S.open) load(); else S.stale = true;
      if (!S.open) renderStates();
    });
    V.on('archive-closed', () => { clearData(); S.state = 'none'; renderAll(); });

    document.addEventListener('keydown', (e) => {
      if (document.body.classList.contains('compact')) return;
      if (V.sheet && V.sheet.open_) return;
      if ((e.ctrlKey || e.metaKey) && !e.shiftKey && !e.altKey && e.key.toLowerCase() === 'i') { e.preventDefault(); toggle(); }
    });

    // The Rust side batches JSONL lines every 90 ms; listen from the start so nothing is missed while closed.
    if (TAURI && TAURI.event && TAURI.event.listen) {
      TAURI.event.listen('telemetry', (e) => ingestLive(e.payload)).catch(() => {});
    }
    // A launch in "inspect" mode calls V.inspect.open(); nothing else is needed here.
  }
})();

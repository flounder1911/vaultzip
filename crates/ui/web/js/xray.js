/* VaultZip X-ray view: stat tiles, treemap, type breakdown, saving histogram, largest files, timeline, methods, deepest paths. */
(() => {
  'use strict';
  const V = window.V;
  const $ = (s, r) => (r || document).querySelector(s);
  const $$ = (s, r) => Array.from((r || document).querySelectorAll(s));
  const esc = (s) => V.esc(s);
  const pl = (n, one, many) => `${V.fmt.num(n)} ${n === 1 ? one : many || one + 's'}`;
  const FONT = '"Segoe UI Variable Text","Segoe UI",system-ui,sans-serif';
  const MONTHS = ['Jan', 'Feb', 'Mar', 'Apr', 'May', 'Jun', 'Jul', 'Aug', 'Sep', 'Oct', 'Nov', 'Dec'];
  const reduced = () => window.matchMedia('(prefers-reduced-motion: reduce)').matches;
  const TYPES = V.types.list;
  const NT = TYPES.length;
  const tIdxByKey = new Map(TYPES.map((t, i) => [t.key, i]));
  const TOP_CAP = 600;
  const NEST_CAP = 60;
  const HEAD = 18;
  const NO_PACK_TIP = "This format doesn't store a packed size for each file, so there is no per-file compression to show.";

  let root = null;       // #view-xray
  let el = {};           // cached elements
  let dirty = true;
  let active = false;
  let data = null;       // analysis result for the open archive
  let st = { mode: 'comp', cur: null, filter: null, hl: null };
  let tlWidth = 0;

  const tm = {
    canvas: null, ctx: null, stage: null, base: null, items: [], hover: null, hlItem: null,
    w: 0, h: 0, dpr: 1, anim: false, raf: 0, colors: null, ready: false,
  };
  const sortedCache = new Map();
  const tbCache = new Map();

  /* ------------------------------------------------------------------ helpers */
  const typeIdxOfName = (name) => {
    const i = tIdxByKey.get(V.types.of(name, false).key);
    return i === undefined ? NT - 1 : i;
  };
  const cleanPath = (p) => String(p || '').replace(/^\/+/, '');
  const bigBytes = (n) => {
    const s = V.fmt.bytes(n);
    const i = s.lastIndexOf(' ');
    return i < 0 ? esc(s) : `${esc(s.slice(0, i))}<small>${esc(s.slice(i + 1))}</small>`;
  };
  const basename = (p) => p.slice(p.lastIndexOf('/') + 1);

  /* ------------------------------------------------------------------ analysis (one pass) */
  function analyze() {
    const a = V.S.archive;
    const entries = a.entries || [];
    const known = V.S.packedKnown;
    const T = TYPES.map(() => ({ files: 0, size: 0, packed: 0, ksize: 0 }));
    const hist = Array.from({ length: 10 }, () => ({ files: 0, bytes: 0 }));
    let histSkipped = 0;
    const methods = new Map();
    const top = [];
    let topMinI = -1;
    let topMin = 0;
    const timeMap = new Map();
    let dated = 0, noDate = 0;
    const longest = [];
    let longMinI = -1;
    let longMin = 0;
    let lastT = null, lastKey = 0;
    let fileCount = 0;

    for (let i = 0; i < entries.length; i++) {
      const e = entries[i];
      const p = e.p;
      const len = p.length;
      // five longest paths (files and folders)
      if (longest.length < 5) {
        longest.push(e);
        if (longest.length === 5) { longMinI = 0; longMin = longest[0].p.length; for (let q = 1; q < 5; q++) if (longest[q].p.length < longMin) { longMin = longest[q].p.length; longMinI = q; } }
      } else if (len > longMin) {
        longest[longMinI] = e;
        longMinI = 0; longMin = longest[0].p.length;
        for (let q = 1; q < 5; q++) if (longest[q].p.length < longMin) { longMin = longest[q].p.length; longMinI = q; }
      }
      if (e.d) continue;
      fileCount++;
      const size = e.s || 0;
      const packed = e.c || 0;
      const ti = typeIdxOfName(p);
      const t = T[ti];
      t.files++;
      t.size += size;
      const kn = known && (packed > 0 || size === 0);
      if (kn) { t.packed += packed; t.ksize += size; }

      // histogram of saving, weighted by unpacked bytes
      if (known && size > 0) {
        if (kn) {
          let sv = 1 - packed / size;
          if (sv < 0) sv = 0; else if (sv > 1) sv = 1;
          const b = Math.min(9, Math.floor(sv * 10));
          hist[b].files++;
          hist[b].bytes += size;
        } else histSkipped++;
      }

      // methods
      const mk = e.m || 'Unknown';
      let m = methods.get(mk);
      if (!m) { m = { name: mk, files: 0, size: 0, packed: 0, ksize: 0 }; methods.set(mk, m); }
      m.files++;
      m.size += size;
      if (kn) { m.packed += packed; m.ksize += size; }

      // top 12 by size
      if (size > 0) {
        if (top.length < 12) {
          top.push(e);
          if (top.length === 12) { topMinI = 0; topMin = top[0].s; for (let q = 1; q < 12; q++) if (top[q].s < topMin) { topMin = top[q].s; topMinI = q; } }
        } else if (size > topMin) {
          top[topMinI] = e;
          topMinI = 0; topMin = top[0].s;
          for (let q = 1; q < 12; q++) if (top[q].s < topMin) { topMin = top[q].s; topMinI = q; }
        }
      }

      // timeline
      const mt = e.t;
      if (mt != null && mt > 0) {
        let key;
        if (mt === lastT) key = lastKey;
        else { const d = new Date(mt * 1000); key = d.getFullYear() * 12 + d.getMonth(); lastT = mt; lastKey = key; }
        let rec = timeMap.get(key);
        if (!rec) { rec = [0, 0]; timeMap.set(key, rec); }
        rec[0]++;
        rec[1] += size;
        dated++;
      } else noDate++;
    }
    top.sort((x, y) => y.s - x.s);
    longest.sort((x, y) => y.p.length - x.p.length);
    const meth = Array.from(methods.values()).sort((x, y) => y.size - x.size || y.files - x.files);
    const depthOf = (p) => { let n = 1; for (let i = 0; i < p.length; i++) if (p.charCodeAt(i) === 47) n++; return n; };
    return {
      T, hist, histSkipped, methods: meth, top,
      timeline: buildTimeline(timeMap, dated),
      noDate, dated, fileCount,
      longest: longest.map((e) => ({ path: cleanPath(e.p), chars: e.p.length, depth: depthOf(cleanPath(e.p)) })),
      totalSize: T.reduce((s, t) => s + t.size, 0),
    };
  }

  function buildTimeline(timeMap, dated) {
    if (!dated) return null;
    let minK = Infinity, maxK = -Infinity;
    for (const k of timeMap.keys()) { if (k < minK) minK = k; if (k > maxK) maxK = k; }
    const bars = [];
    if (maxK - minK <= 23) {
      for (let k = minK; k <= maxK; k++) {
        const v = timeMap.get(k);
        const y = Math.floor(k / 12), m = k % 12;
        bars.push({ label: `${MONTHS[m]} ${y}`, short: `${MONTHS[m]} ${String(y).slice(2)}`, n: v ? v[0] : 0, bytes: v ? v[1] : 0 });
      }
      return { mode: 'month', bars };
    }
    const years = new Map();
    for (const [k, v] of timeMap) {
      const y = Math.floor(k / 12);
      const r = years.get(y) || [0, 0];
      r[0] += v[0]; r[1] += v[1];
      years.set(y, r);
    }
    const ys = Array.from(years.keys()).sort((a, b) => a - b);
    const y0 = ys[0], y1 = ys[ys.length - 1];
    if (y1 - y0 <= 150) {
      for (let y = y0; y <= y1; y++) { const v = years.get(y); bars.push({ label: String(y), short: String(y), n: v ? v[0] : 0, bytes: v ? v[1] : 0 }); }
    } else {
      for (const y of ys) { const v = years.get(y); bars.push({ label: String(y), short: String(y), n: v[0], bytes: v[1] }); }
    }
    return { mode: 'year', bars };
  }

  /* ------------------------------------------------------------------ tree helpers (treemap) */
  function sortedKids(n) {
    let s = sortedCache.get(n);
    if (!s) {
      s = n.kids.filter((k) => k.size > 0);
      s.sort((a, b) => b.size - a.size);
      sortedCache.set(n, s);
    }
    return s;
  }
  function levelKids(n, cap) {
    const s = sortedKids(n);
    if (s.length <= cap) return { list: s, rest: null };
    let sz = 0;
    for (let i = cap; i < s.length; i++) sz += s[i].size;
    return { list: s.slice(0, cap), rest: { n: s.length - cap, size: sz } };
  }
  function typeBytes(n) {
    let r = tbCache.get(n);
    if (r) return r;
    r = new Float64Array(NT);
    for (const k of n.kids) {
      if (k.dir) { const kb = typeBytes(k); for (let i = 0; i < NT; i++) r[i] += kb[i]; }
      else r[typeIdxOfName(k.name)] += k.size;
    }
    tbCache.set(n, r);
    return r;
  }
  function dominant(n) {
    const tb = typeBytes(n);
    let bi = NT - 1, bv = -1;
    for (let i = 0; i < NT; i++) if (tb[i] > bv) { bv = tb[i]; bi = i; }
    return bi;
  }
  function startNode() {
    let n = V.S.root;
    for (let guard = 0; guard < 64; guard++) {
      const ks = sortedKids(n);
      if (ks.length === 1 && ks[0].dir && n.kids.length === 1) n = ks[0]; else break;
    }
    return n;
  }

  /* ------------------------------------------------------------------ squarified layout */
  function squarify(vals, X, Y, W, H) {
    const n = vals.length;
    const out = new Array(n);
    let total = 0;
    for (let i = 0; i < n; i++) total += vals[i];
    if (!(total > 0) || W <= 0 || H <= 0) return out;
    const k = (W * H) / total;
    const areas = new Float64Array(n);
    for (let i = 0; i < n; i++) areas[i] = vals[i] * k;
    let x = X, y = Y, w = W, h = H, i = 0;
    while (i < n && w > 0.01 && h > 0.01) {
      const short = Math.min(w, h);
      const s2 = short * short;
      let sum = areas[i];
      let worst = Math.max((s2 * areas[i]) / (sum * sum), (sum * sum) / (s2 * areas[i]));
      let j = i + 1;
      while (j < n) {
        const a = areas[j];
        const ns = sum + a;
        const nw = Math.max((s2 * areas[i]) / (ns * ns), (ns * ns) / (s2 * a));
        if (nw > worst) break;
        worst = nw; sum = ns; j++;
      }
      const th = sum / short;
      if (w >= h) {
        let yy = y;
        for (let q = i; q < j; q++) { const hh = areas[q] / th; out[q] = { x, y: yy, w: th, h: hh }; yy += hh; }
        x += th; w -= th;
      } else {
        let xx = x;
        for (let q = i; q < j; q++) { const ww = areas[q] / th; out[q] = { x: xx, y, w: ww, h: th }; xx += ww; }
        y += th; h -= th;
      }
      i = j;
    }
    return out;
  }
  function inset(r) {
    if (!r) return null;
    const g = Math.min(1, r.w / 3, r.h / 3);
    const w = r.w - 2 * g, h = r.h - 2 * g;
    if (w < 0.6 || h < 0.6) return null;
    return { x: r.x + g, y: r.y + g, w, h };
  }

  function fillFor(n) {
    const c = tm.colors;
    if (st.mode === 'type' || !V.S.packedKnown) return c.types[n.dir ? dominant(n) : typeIdxOfName(n.name)];
    return V.seqColor(V.saving(n));
  }

  function buildLayout() {
    const W = tm.w, H = tm.h;
    const items = [];
    tm.items = items;
    tm.hlItem = null;
    const cur = st.cur;
    if (!cur || W < 20 || H < 20) return;
    const { list, rest } = levelKids(cur, TOP_CAP);
    if (!list.length) return;
    const sizes = list.map((n) => n.size);
    if (rest) sizes.push(rest.size);
    const rects = squarify(sizes, 0, 0, W, H);
    for (let i = 0; i < sizes.length; i++) {
      const r = inset(rects[i]);
      if (!r) continue;
      if (rest && i === list.length) {
        items.push({ k: 'group', x: r.x, y: r.y, w: r.w, h: r.h, n: rest.n, size: rest.size, c: tm.colors.unknown, rad: Math.min(r.w, r.h) > 24 ? 4 : 0 });
        continue;
      }
      const n = list[i];
      if (n.dir && r.w >= 64 && r.h >= 46) {
        items.push({ k: 'box', node: n, x: r.x, y: r.y, w: r.w, h: r.h });
        const inner = { x: r.x + 1, y: r.y + HEAD, w: r.w - 2, h: r.h - HEAD - 1 };
        const sub = levelKids(n, NEST_CAP);
        const sv = sub.list.map((k) => k.size);
        if (sub.rest) sv.push(sub.rest.size);
        const rr = squarify(sv, inner.x, inner.y, inner.w, inner.h);
        for (let j = 0; j < sv.length; j++) {
          const q = inset(rr[j]);
          if (!q) continue;
          const rad = Math.min(q.w, q.h) > 24 ? 4 : 0;
          if (sub.rest && j === sub.list.length) items.push({ k: 'group', x: q.x, y: q.y, w: q.w, h: q.h, n: sub.rest.n, size: sub.rest.size, c: tm.colors.unknown, rad });
          else { const kn = sub.list[j]; items.push({ k: kn.dir ? 'dir' : 'file', node: kn, x: q.x, y: q.y, w: q.w, h: q.h, c: fillFor(kn), rad }); }
        }
        continue;
      }
      items.push({ k: n.dir ? 'dir' : 'file', node: n, x: r.x, y: r.y, w: r.w, h: r.h, c: fillFor(n), rad: Math.min(r.w, r.h) > 24 ? 4 : 0 });
    }
    if (st.hl) {
      tm.hlItem = items.find((it) => it.node === st.hl) || null;
      if (!tm.hlItem) {
        // inside a grouped tile: highlight the group that holds the biggest remainder
        let n = st.hl;
        while (n && n.parent !== cur) n = n.parent;
        if (n) tm.hlItem = items.find((it) => it.node === n) || items.find((it) => it.k === 'group') || null;
      }
    }
  }

  /* ------------------------------------------------------------------ canvas painting */
  function readColors() {
    const cs = getComputedStyle(document.documentElement);
    const g = (n, f) => cs.getPropertyValue(n).trim() || f;
    tm.colors = {
      panel2: g('--panel-2', '#232523'), text: g('--text', '#f3f4f3'), text2: g('--text-2', '#a9ada9'),
      accent: g('--accent-text', '#6fdc6f'), unknown: g('--seq-unknown', '#3a3d3a'),
      types: TYPES.map((t) => g((t.color.match(/--[\w-]+/) || ['--t-other'])[0], '#6f746f')),
    };
  }
  function rr(g, x, y, w, h, r) {
    g.beginPath();
    if (r > 0 && g.roundRect) g.roundRect(x, y, w, h, r);
    else g.rect(x, y, w, h);
  }
  function ellipsize(g, text, maxW) {
    if (g.measureText(text).width <= maxW) return text;
    let lo = 0, hi = text.length;
    while (lo < hi) {
      const mid = (lo + hi + 1) >> 1;
      if (g.measureText(text.slice(0, mid) + '\u2026').width <= maxW) lo = mid; else hi = mid - 1;
    }
    return lo > 0 ? text.slice(0, lo) + '\u2026' : '';
  }
  function matchesFilter(it, fi) {
    if (!it.node) return false;
    return it.node.dir ? typeBytes(it.node)[fi] > 0 : typeIdxOfName(it.node.name) === fi;
  }
  function tileLabel(g, it, name, sizeText) {
    if (it.w < 54 || it.h < 20) return;
    const pad = 5;
    const maxW = it.w - pad * 2 - 6;
    g.font = `600 12px ${FONT}`;
    const nm = ellipsize(g, name, maxW);
    if (!nm) return;
    const w1 = g.measureText(nm).width;
    const two = it.h >= 38 && it.w >= 64;
    let w2 = 0;
    if (two) { g.font = `400 11px ${FONT}`; w2 = g.measureText(sizeText).width; }
    const bw = Math.min(maxW + 6, Math.max(w1, w2) + 10);
    const bh = two ? 34 : 20;
    g.fillStyle = 'rgba(0,0,0,.5)';
    rr(g, it.x + pad - 1, it.y + pad - 1, bw, bh, 4);
    g.fill();
    g.fillStyle = tm.colors.text;
    g.textBaseline = 'alphabetic';
    g.font = `600 12px ${FONT}`;
    g.fillText(nm, it.x + pad + 4, it.y + pad + 12);
    if (two) {
      g.font = `400 11px ${FONT}`;
      g.fillStyle = tm.colors.text;
      g.fillText(sizeText, it.x + pad + 4, it.y + pad + 26);
    }
  }
  function paintItems(g) {
    const c = tm.colors;
    g.clearRect(0, 0, tm.w, tm.h);
    const fi = st.filter != null ? tIdxByKey.get(st.filter) : -1;
    for (const it of tm.items) {
      g.globalAlpha = fi >= 0 && !matchesFilter(it, fi) ? 0.2 : 1;
      if (it.k === 'box') {
        g.fillStyle = c.panel2;
        rr(g, it.x, it.y, it.w, it.h, 6);
        g.fill();
        g.fillStyle = 'rgba(255,255,255,.06)';
        if (g.roundRect) { g.beginPath(); g.roundRect(it.x, it.y, it.w, HEAD, [6, 6, 0, 0]); } else { g.beginPath(); g.rect(it.x, it.y, it.w, HEAD); }
        g.fill();
        g.font = `600 11.5px ${FONT}`;
        g.textBaseline = 'alphabetic';
        const sz = V.fmt.bytes(it.node.size);
        g.font = `400 11px ${FONT}`;
        const szW = g.measureText(sz).width;
        const showSz = it.w > szW + 80;
        g.font = `600 11.5px ${FONT}`;
        g.fillStyle = c.text;
        const nm = ellipsize(g, it.node.name, it.w - 14 - (showSz ? szW + 10 : 0));
        g.fillText(nm, it.x + 7, it.y + 13);
        if (showSz) { g.font = `400 11px ${FONT}`; g.fillStyle = c.text2; g.fillText(sz, it.x + it.w - 7 - szW, it.y + 13); }
        continue;
      }
      g.fillStyle = it.c;
      rr(g, it.x, it.y, it.w, it.h, it.rad);
      g.fill();
      if (it.k === 'dir' && it.w > 6 && it.h > 6) {
        g.strokeStyle = 'rgba(255,255,255,.3)';
        g.lineWidth = 1;
        rr(g, it.x + 2.5, it.y + 2.5, it.w - 5, it.h - 5, Math.max(0, it.rad - 2));
        g.stroke();
      }
      if (it.k === 'group') tileLabel(g, it, `${V.fmt.num(it.n)} smaller items`, V.fmt.bytes(it.size));
      else tileLabel(g, it, it.node.name, V.fmt.bytes(it.node.size));
    }
    g.globalAlpha = 1;
    if (!tm.items.length) {
      g.fillStyle = c.text2;
      g.font = `400 14px ${FONT}`;
      g.textAlign = 'center';
      g.fillText('Nothing to show in this folder.', tm.w / 2, tm.h / 2);
      g.textAlign = 'left';
    }
  }
  function makeCanvas() {
    const cv = document.createElement('canvas');
    cv.width = tm.canvas.width;
    cv.height = tm.canvas.height;
    return cv;
  }
  function relayout() {
    measure();
    if (tm.w < 20 || tm.h < 20 || !st.cur) return;
    readColors();
    tm.hover = null;
    buildLayout();
    const base = makeCanvas();
    const g = base.getContext('2d');
    g.setTransform(tm.dpr, 0, 0, tm.dpr, 0, 0);
    paintItems(g);
    tm.base = base;
  }
  function ring(g, it, color, width) {
    g.strokeStyle = color;
    g.lineWidth = width;
    const o = width / 2;
    rr(g, it.x + o - 1 + 0.5, it.y + o - 1 + 0.5, it.w - width + 1, it.h - width + 1, Math.min(it.rad ?? 6, 6));
    g.stroke();
  }
  function present() {
    if (!tm.ctx || !tm.base) return;
    const g = tm.ctx;
    g.setTransform(1, 0, 0, 1, 0, 0);
    g.clearRect(0, 0, tm.canvas.width, tm.canvas.height);
    g.drawImage(tm.base, 0, 0);
    g.setTransform(tm.dpr, 0, 0, tm.dpr, 0, 0);
    if (tm.hlItem) ring(g, tm.hlItem, tm.colors.accent, 3);
    if (tm.hover && tm.hover !== tm.hlItem) ring(g, tm.hover, '#ffffff', 2);
    else if (tm.hover) ring(g, tm.hover, '#ffffff', 2);
  }
  function measure() {
    const r = tm.stage.getBoundingClientRect();
    const w = Math.floor(r.width), h = Math.floor(r.height);
    const dpr = window.devicePixelRatio || 1;
    if (w < 10 || h < 10) return false;
    if (w === tm.w && h === tm.h && dpr === tm.dpr) return false;
    tm.w = w; tm.h = h; tm.dpr = dpr;
    tm.canvas.width = Math.round(w * dpr);
    tm.canvas.height = Math.round(h * dpr);
    return true;
  }
  function cancelAnim() {
    if (tm.raf) cancelAnimationFrame(tm.raf);
    tm.raf = 0;
    tm.anim = false;
  }
  function animate(prev, dir, rect) {
    cancelAnim();
    tm.anim = true;
    const t0 = performance.now();
    const cw = tm.canvas.width, ch = tm.canvas.height, d = tm.dpr, g = tm.ctx;
    const step = (now) => {
      const t = Math.min(1, (now - t0) / 180);
      const e = 1 - Math.pow(1 - t, 3);
      g.setTransform(1, 0, 0, 1, 0, 0);
      g.clearRect(0, 0, cw, ch);
      g.globalAlpha = 1;
      if (dir === 'in' && rect) {
        g.drawImage(prev, rect.x * d * e, rect.y * d * e, cw + (rect.w * d - cw) * e, ch + (rect.h * d - ch) * e, 0, 0, cw, ch);
        g.globalAlpha = e;
        g.drawImage(tm.base, 0, 0);
      } else if (dir === 'out' && rect) {
        g.drawImage(tm.base, 0, 0);
        g.globalAlpha = 1 - e;
        g.drawImage(prev, 0, 0, cw, ch, rect.x * d * e, rect.y * d * e, cw + (rect.w * d - cw) * e, ch + (rect.h * d - ch) * e);
      } else {
        g.drawImage(prev, 0, 0);
        g.globalAlpha = e;
        g.drawImage(tm.base, 0, 0);
      }
      g.globalAlpha = 1;
      if (t < 1) tm.raf = requestAnimationFrame(step);
      else { tm.raf = 0; tm.anim = false; present(); }
    };
    tm.raf = requestAnimationFrame(step);
  }

  /* ------------------------------------------------------------------ treemap navigation + interaction */
  function go(node, o = {}) {
    if (!node || !tm.ready) return;
    const prevBase = tm.base;
    const prevCur = st.cur;
    cancelAnim();
    st.cur = node;
    st.hl = o.hl || null;
    tm.hover = null;
    V.hideTip();
    relayout();
    renderCrumbs();
    updateAria();
    if (prevBase && tm.base && prevBase !== tm.base && o.dir && !reduced() && tm.w > 20) {
      let rect = o.rect || null;
      if (o.dir === 'out' && !rect) { const it = tm.items.find((x) => x.node === prevCur); rect = it ? { x: it.x, y: it.y, w: it.w, h: it.h } : null; }
      animate(prevBase, o.dir, rect);
    } else present();
  }
  function itemAt(x, y) {
    const items = tm.items;
    for (let i = items.length - 1; i >= 0; i--) {
      const it = items[i];
      if (x >= it.x && x <= it.x + it.w && y >= it.y && y <= it.y + it.h) return it;
    }
    return null;
  }
  function tipFor(it) {
    if (it.k === 'group') {
      return `<div class="xr-tt"><b>${V.fmt.num(it.n)} smaller items</b><div class="xr-tt-row"><span>Size</span><span>${V.fmt.bytes(it.size)} combined</span></div><div class="xr-tt-note">Open this folder in Files to see them.</div></div>`;
    }
    const n = it.node;
    const rows = [];
    rows.push(['Size', `${V.fmt.bytes(n.size)}${st.cur && st.cur.size ? `, ${V.fmt.pct(n.size / st.cur.size)} of this folder` : ''}`]);
    if (n.dir) rows.push(['Contents', `${pl(n.files, 'file')} in ${pl(n.folders, 'folder')}`]);
    if (!V.S.packedKnown) rows.push(['Compression', 'Not stored in this archive']);
    else if (n.unknown) rows.push(['Packed', n.dir ? 'Partly unknown' : 'Unknown']);
    else {
      rows.push(['Packed', V.fmt.bytes(n.packed)]);
      const sv = V.saving(n);
      rows.push(['Saved', sv == null ? 'Nothing' : `${V.fmt.pct(sv)} (${V.fmt.bytes(Math.max(0, n.size - n.packed))})`]);
    }
    rows.push(['Type', n.dir ? 'Folder' : V.types.of(n.name, false).label]);
    const path = n.path || V.S.archive.name;
    return `<div class="xr-tt"><b>${esc(n.name)}</b><div class="xr-tt-path">${esc(path)}</div>${rows.map((r) => `<div class="xr-tt-row"><span>${esc(r[0])}</span><span>${esc(r[1])}</span></div>`).join('')}</div>`;
  }
  function updateAria() {
    const c = st.cur;
    if (!c) return;
    const ks = sortedKids(c).slice(0, 3).map((k) => `${k.name} ${V.fmt.bytes(k.size)}`).join(', ');
    tm.canvas.setAttribute('aria-label', `Treemap of ${c.name || V.S.archive.name}, ${V.fmt.bytes(c.size)}. Largest items: ${ks || 'none'}. Use the folder path above to move between folders.`);
  }
  function renderCrumbs() {
    const chain = [];
    for (let n = st.cur; n; n = n.parent) chain.unshift(n);
    let shown = chain.map((n, i) => ({ n, i }));
    let collapsed = false;
    if (shown.length > 6) { shown = [shown[0], ...shown.slice(-4)]; collapsed = true; }
    const parts = [];
    shown.forEach((s, idx) => {
      const last = s.i === chain.length - 1;
      const name = s.n.name || V.S.archive.name;
      if (idx === 1 && collapsed) parts.push(`<span class="xr-crumb faint" title="Folders in between are hidden">\u2026</span><span class="xr-sep">${V.icon('chevron')}</span>`);
      if (last) parts.push(`<span class="xr-crumb cur" aria-current="location" title="${esc(name)}">${esc(name)}</span>`);
      else parts.push(`<button class="xr-crumb" type="button" data-crumb="${s.i}" title="${esc(name)}">${esc(name)}</button><span class="xr-sep">${V.icon('chevron')}</span>`);
    });
    el.crumbs.innerHTML = parts.join('');
    el.crumbs._chain = chain;
    el.chip.innerHTML = st.filter
      ? `<span class="chip accent">Showing ${esc(V.types.get(st.filter).label)} only<button class="xr-chip-x" type="button" data-clear="1" aria-label="Show all file types">${V.icon('close')}</button></span>`
      : '';
  }
  function setupCanvas() {
    const cv = tm.canvas;
    cv.addEventListener('mousemove', (e) => {
      if (tm.anim || !tm.base) return;
      const r = cv.getBoundingClientRect();
      const it = itemAt(e.clientX - r.left, e.clientY - r.top);
      if (it !== tm.hover) { tm.hover = it; present(); cv.style.cursor = it && it.k !== 'group' ? 'pointer' : 'default'; }
      if (it) { if (!it.tip) it.tip = tipFor(it); V.showTip(it.tip, e.clientX, e.clientY); } else V.hideTip();
    });
    cv.addEventListener('mouseleave', () => { V.hideTip(); if (tm.hover) { tm.hover = null; present(); } });
    cv.addEventListener('click', (e) => {
      if (tm.anim) return;
      const r = cv.getBoundingClientRect();
      const it = itemAt(e.clientX - r.left, e.clientY - r.top);
      if (!it || it.k === 'group') return;
      if (it.node.dir) go(it.node, { dir: 'in', rect: { x: it.x, y: it.y, w: it.w, h: it.h } });
      else if (V.files && V.files.reveal) V.files.reveal(cleanPath(it.node.path));
    });
    cv.addEventListener('keydown', (e) => {
      if ((e.key === 'Backspace' || e.key === 'ArrowLeft' || e.key === 'Escape') && st.cur && st.cur.parent) { e.preventDefault(); e.stopPropagation(); goUp(); }
    });
    if (window.ResizeObserver) {
      let pending = 0;
      new ResizeObserver(() => {
        if (!tm.ready || pending) return;
        pending = requestAnimationFrame(() => { pending = 0; resizeCheck(); });
      }).observe(tm.stage);
    }
    window.addEventListener('resize', () => { if (active && tm.ready) resizeCheck(); });
  }
  function resizeCheck() {
    if (!tm.ready || !active) return;
    const rw = Math.floor(tm.stage.getBoundingClientRect().width);
    const rh = Math.floor(tm.stage.getBoundingClientRect().height);
    if (rw < 10 || rh < 10) return;
    if (rw === tm.w && rh === tm.h && (window.devicePixelRatio || 1) === tm.dpr && tm.base) return;
    cancelAnim();
    relayout();
    present();
  }
  function goUp() {
    if (!st.cur || !st.cur.parent) return false;
    go(st.cur.parent, { dir: 'out' });
    return true;
  }

  /* ------------------------------------------------------------------ legend */
  function renderLegend() {
    const T = data.T;
    if (st.mode === 'comp') {
      el.legend.innerHTML = `
        <div class="xr-lg-scale">
          <span class="xr-lg-end">Barely shrank</span>
          <span class="xr-lg-barwrap">
            <span class="xr-lg-bar" style="background:linear-gradient(90deg,var(--seq-0),var(--seq-1),var(--seq-2),var(--seq-3),var(--seq-4),var(--seq-5))"></span>
            <span class="xr-lg-ticks"><span style="left:0">0%</span><span style="left:50%">50%</span><span style="left:100%">100%</span></span>
          </span>
          <span class="xr-lg-end">Shrank a lot</span>
        </div>
        <div class="xr-lg-item"><i class="xr-sw" style="background:var(--seq-unknown)"></i><span>Unknown</span></div>`;
      return;
    }
    const total = data.totalSize || 1;
    el.legend.innerHTML = '<div class="xr-lg-types">' + TYPES.map((t, i) => (T[i].files
      ? `<button type="button" class="xr-lg-item xr-lg-btn" data-type="${t.key}" aria-pressed="${st.filter === t.key}"><i class="xr-sw" style="background:${t.color}"></i><span>${esc(t.label)}</span><span class="faint num">${V.fmt.pct(T[i].size / total)}</span></button>`
      : '')).join('') + '</div>';
  }

  /* ------------------------------------------------------------------ cards */
  function renderStats() {
    const a = V.S.archive, r = V.S.root;
    const size = r.size, fsz = a.file_size || 0;
    const saved = Math.max(0, size - fsz);
    const ratio = size > 0 ? saved / size : null;
    el.stats.innerHTML = `
      <div class="card xr-stat"><div class="xr-stat-num num">${bigBytes(size)}</div><div class="xr-stat-lab">Unpacked size</div><div class="xr-stat-sub">&nbsp;</div></div>
      <div class="card xr-stat"><div class="xr-stat-num num">${bigBytes(fsz)}</div><div class="xr-stat-lab">Archive size</div><div class="xr-stat-sub">${esc(a.format || '')}${a.solid ? ', solid' : ''}</div></div>
      <div class="card xr-stat"><div class="xr-stat-num num">${ratio == null ? '\u2014' : esc(V.fmt.pct(ratio))}</div><div class="xr-stat-lab">Space saved</div><div class="xr-stat-sub">${ratio == null ? 'Nothing to compare' : saved > 0 ? `${esc(V.fmt.bytes(saved))} saved` : 'No space saved'}</div></div>
      <div class="card xr-stat"><div class="xr-stat-num num">${esc(V.fmt.num(r.files))}<small>${r.files === 1 ? 'file' : 'files'}</small></div><div class="xr-stat-lab">Files and folders</div><div class="xr-stat-sub">in ${esc(pl(r.folders, 'folder'))}</div></div>`;
  }
  function renderModeSeg() {
    const known = V.S.packedKnown;
    const bc = $('[data-mode="comp"]', el.seg), bt = $('[data-mode="type"]', el.seg);
    bc.classList.toggle('on', st.mode === 'comp');
    bt.classList.toggle('on', st.mode === 'type');
    bc.setAttribute('aria-pressed', st.mode === 'comp');
    bt.setAttribute('aria-pressed', st.mode === 'type');
    bc.classList.toggle('xr-off', !known);
    if (known) { bc.removeAttribute('aria-disabled'); bc.removeAttribute('data-tip'); }
    else { bc.setAttribute('aria-disabled', 'true'); bc.setAttribute('data-tip', NO_PACK_TIP); }
  }
  function renderTypes() {
    const T = data.T, total = data.totalSize;
    const known = V.S.packedKnown;
    const rows = TYPES.map((t, i) => ({ t, i, d: T[i] })).filter((r) => r.d.files > 0).sort((a, b) => b.d.size - a.d.size);
    const bar = rows.map((r) => {
      const share = total ? r.d.size / total : 0;
      return `<span class="xr-bseg" data-type="${r.t.key}" style="flex:${Math.max(r.d.size, 1)} 1 0;background:${r.t.color}" data-tip="${esc(`${r.t.label}: ${pl(r.d.files, 'file')}, ${V.fmt.bytes(r.d.size)}, ${V.fmt.pct(share)}`)}"></span>`;
    }).join('');
    const body = rows.map((r) => {
      const share = total ? r.d.size / total : 0;
      const sv = r.d.ksize > 0 ? Math.max(0, 1 - r.d.packed / r.d.ksize) : null;
      return `<button type="button" class="xr-trow" data-type="${r.t.key}" aria-pressed="${st.filter === r.t.key}" data-tip="${esc(st.filter === r.t.key ? 'Show all file types in the treemap' : `Show only ${r.t.label.toLowerCase()} in the treemap`)}">
        <i class="xr-sw" style="background:${r.t.color}"></i><span class="xr-tname">${esc(r.t.label)}</span>
        <span class="num">${V.fmt.num(r.d.files)}</span><span class="num">${esc(V.fmt.bytes(r.d.size))}</span><span class="num">${esc(V.fmt.pct(share))}</span>
        ${known ? `<span class="num">${sv == null ? '\u2014' : esc(V.fmt.pct(sv))}</span>` : ''}</button>`;
    }).join('');
    el.types.innerHTML = `
      <h3 class="card-title">File types</h3>
      <div class="xr-bar" role="img" aria-label="Share of unpacked size by file type">${bar}</div>
      <div class="xr-table${known ? '' : ' xr-nosave'}">
        <div class="xr-thead"><span></span><span>Type</span><span class="num">Files</span><span class="num">Size</span><span class="num">Share</span>${known ? '<span class="num">Saved</span>' : ''}</div>
        ${body}
      </div>
      <p class="xr-note faint">Select a type to filter the treemap.</p>`;
  }
  function renderHist() {
    if (!V.S.packedKnown) {
      el.hist.innerHTML = `<h3 class="card-title">Where the space went</h3>
        <div class="xr-nodata">${V.icon('info')}<div><b>Compression details aren't stored in this archive</b><p class="muted">This format doesn't record how much each file shrank, so there is nothing to chart here.</p></div></div>`;
      return;
    }
    const H = data.hist;
    const max = Math.max(1, ...H.map((b) => b.bytes));
    const any = H.some((b) => b.files);
    const rows = H.map((b, i) => {
      const f = b.bytes / max;
      const lab = `${i * 10}-${i * 10 + 10}%`;
      return `<div class="xr-hrow" data-tip="${esc(`Saved ${lab}: ${pl(b.files, 'file')}, ${V.fmt.bytes(b.bytes)} unpacked`)}">
        <span class="xr-hlab num">${lab}</span>
        <span class="xr-htrack"><i style="--f:${f.toFixed(4)};background:${V.seqColor((i + 0.5) / 10)};${b.bytes > 0 ? 'min-width:3px' : 'display:none'}"></i><b class="num${b.bytes ? '' : ' faint'}">${b.bytes ? esc(V.fmt.bytes(b.bytes)) : '0 bytes'}</b></span></div>`;
    }).join('');
    el.hist.innerHTML = `<h3 class="card-title">Where the space went</h3>
      <p class="xr-sub muted">Unpacked bytes grouped by how much each file shrank. Dim bars barely shrank.</p>
      ${any ? `<div class="xr-hist" role="img" aria-label="Unpacked size by percentage saved">${rows}</div>` : '<p class="muted">No files with packed sizes to chart.</p>'}
      ${data.histSkipped ? `<p class="xr-note faint">${esc(pl(data.histSkipped, 'file'))} left out because their packed size isn't stored.</p>` : ''}`;
  }
  function renderLargest() {
    const top = data.top;
    if (!top.length) { el.largest.innerHTML = '<h3 class="card-title">Largest files</h3><p class="muted">No files with content.</p>'; return; }
    const max = top[0].s || 1;
    el.largest.innerHTML = `<h3 class="card-title">Largest files</h3><div class="xr-llist">` + top.map((e) => {
      const p = cleanPath(e.p);
      const t = V.types.of(p, false);
      return `<button type="button" class="xr-lrow" data-reveal="${esc(p)}" data-tip="${esc(`${p}, ${V.fmt.bytes(e.s)}. Show in Files`)}">
        <span class="xr-lname">${esc(basename(p))}</span><span class="xr-lsize num">${esc(V.fmt.bytes(e.s))}</span>
        <span class="xr-lbar"><i style="width:${Math.max(0.5, (e.s / max) * 100).toFixed(2)}%;background:${t.color}"></i></span></button>`;
    }).join('') + '</div>';
  }
  function renderTimeline() {
    const tl = data.timeline;
    const noDate = data.noDate;
    const note = noDate ? `<p class="xr-note faint">${esc(pl(noDate, 'file'))} ${noDate === 1 ? 'has' : 'have'} no date.</p>` : '';
    if (!tl) {
      el.timeline.innerHTML = `<h3 class="card-title">Timeline</h3><p class="muted">${data.fileCount ? 'None of the files in this archive have a date.' : 'No files to plot.'}</p>`;
      return;
    }
    const W = Math.max(280, Math.floor(el.timeline.clientWidth - 40) || 480);
    tlWidth = W;
    const bars = tl.bars, n = bars.length;
    const H = 170, padL = 36, padB = 24, padT = 10;
    const plotW = W - padL, plotH = H - padB - padT;
    const max = Math.max(1, ...bars.map((b) => b.n));
    const slot = plotW / n;
    const bw = Math.max(1, Math.min(slot - 2, 44));
    const labW = tl.mode === 'month' ? 52 : 36;
    const step = Math.max(1, Math.ceil(labW / slot));
    const gridVals = [0, Math.round(max / 2), max].filter((v, i, a) => a.indexOf(v) === i);
    let svg = `<svg class="xr-tl-svg" viewBox="0 0 ${W} ${H}" width="${W}" height="${H}" role="img" aria-label="Files by ${tl.mode} modified">`;
    for (const v of gridVals) {
      const y = padT + plotH - (v / max) * plotH;
      svg += `<line x1="${padL}" x2="${W}" y1="${y.toFixed(1)}" y2="${y.toFixed(1)}" class="${v === 0 ? 'xr-axis' : 'xr-grid'}"/><text x="${padL - 6}" y="${(y + 4).toFixed(1)}" text-anchor="end" class="xr-ax-t">${V.fmt.num(v)}</text>`;
    }
    bars.forEach((b, i) => {
      const x0 = padL + i * slot;
      const x = x0 + (slot - bw) / 2;
      const h = b.n > 0 ? Math.max(2, (b.n / max) * plotH) : 0;
      const y = padT + plotH - h;
      const r = Math.min(4, bw / 2, h);
      const tip = esc(`${b.label}: ${pl(b.n, 'file')}, ${V.fmt.bytes(b.bytes)}`);
      if (h > 0) {
        svg += `<path class="xr-tl-bar" d="M${x.toFixed(1)} ${(y + h).toFixed(1)}V${(y + r).toFixed(1)}a${r} ${r} 0 0 1 ${r} ${-r}h${(bw - 2 * r).toFixed(1)}a${r} ${r} 0 0 1 ${r} ${r}V${(y + h).toFixed(1)}Z"/>`;
      }
      svg += `<rect x="${x0.toFixed(1)}" y="${padT}" width="${slot.toFixed(1)}" height="${plotH}" fill="transparent" class="xr-tl-hit" data-tip="${tip}"/>`;
      if (i % step === 0) svg += `<text x="${(x0 + slot / 2).toFixed(1)}" y="${H - 7}" text-anchor="middle" class="xr-ax-t">${esc(tl.mode === 'month' && slot < 46 ? b.short : b.label)}</text>`;
    });
    svg += '</svg>';
    el.timeline.innerHTML = `<h3 class="card-title">Timeline</h3><p class="xr-sub muted">Files by ${tl.mode} modified.</p><div class="xr-tl">${svg}</div>${note}`;
  }
  function renderMethods() {
    const M = data.methods;
    const known = V.S.packedKnown;
    if (!M.length) { el.methods.innerHTML = '<h3 class="card-title">Compression methods</h3><p class="muted">No files.</p>'; return; }
    el.methods.innerHTML = `<h3 class="card-title">Compression methods</h3>
      <div class="xr-table xr-mtable${known ? '' : ' xr-nosave'}">
        <div class="xr-thead"><span>Method</span><span class="num">Files</span><span class="num">Size</span>${known ? '<span class="num">Average saved</span>' : ''}</div>
        ${M.slice(0, 14).map((m) => {
          const sv = m.ksize > 0 ? Math.max(0, 1 - m.packed / m.ksize) : null;
          return `<div class="xr-mrow"><span class="xr-tname" title="${esc(m.name)}">${esc(m.name)}</span><span class="num">${V.fmt.num(m.files)}</span><span class="num">${esc(V.fmt.bytes(m.size))}</span>${known ? `<span class="num">${sv == null ? '\u2014' : esc(V.fmt.pct(sv))}</span>` : ''}</div>`;
        }).join('')}
      </div>
      ${M.length > 14 ? `<p class="xr-note faint">${esc(pl(M.length - 14, 'more method'))} not shown.</p>` : ''}`;
  }
  function renderDeepest() {
    const L = data.longest;
    el.deepest.innerHTML = `<h3 class="card-title">Deepest paths</h3><p class="xr-sub muted">The longest paths in the archive. Very long paths can fail to extract on Windows.</p>` + (L.length ? `<div class="xr-plist">${L.map((p) => `
      <button type="button" class="xr-prow" data-reveal="${esc(p.path)}" data-tip="${esc(p.path)}">
        <span class="xr-ppath">${esc(p.path)}</span>
        <span class="xr-pmeta muted num">${esc(`${pl(p.depth, 'level')} deep, ${pl(p.chars, 'character')}`)}</span>
        ${p.chars >= 240 ? `<span class="status warning">${V.icon('warn')}Long for Windows</span>` : ''}</button>`).join('')}</div>` : '<p class="muted">No paths.</p>');
  }

  /* ------------------------------------------------------------------ build / refresh */
  function buildSkeleton() {
    root.innerHTML = `
      <div class="xr">
        <header class="xr-head">
          <div>
            <h2 class="section-title">X-ray</h2>
            <p class="muted xr-lead">Every file, sized by how big it is and colored by how much it shrank.</p>
          </div>
          <div class="xr-colorby"><span class="muted">Color by</span>
            <div class="seg" id="xrSeg" role="group" aria-label="Color by">
              <button type="button" data-mode="comp">Compression</button>
              <button type="button" data-mode="type">File type</button>
            </div>
          </div>
        </header>
        <div class="xr-empty empty" hidden>
          <h3>This archive has no files</h3>
          <p>There is nothing to chart. Open another archive from Home.</p>
        </div>
        <div class="xr-content">
          <div class="xr-stats"></div>
          <section class="card xr-tm-card" aria-label="Treemap">
            <div class="xr-tm-top"><nav class="xr-crumbs" aria-label="Folder path"></nav><div class="xr-chipwrap"></div></div>
            <div class="xr-stage">
              <canvas class="xr-canvas" tabindex="0" role="img" aria-label="Treemap of the archive"></canvas>
              <div class="xr-msg" hidden></div>
            </div>
            <div class="xr-legend"></div>
          </section>
          <div class="xr-cols">
            <div class="xr-col">
              <section class="card xr-card xr-o1" id="xrTypes"></section>
              <section class="card xr-card xr-o3" id="xrLargest"></section>
              <section class="card xr-card xr-o5" id="xrDeepest"></section>
            </div>
            <div class="xr-col">
              <section class="card xr-card xr-o2" id="xrHist"></section>
              <section class="card xr-card xr-o4" id="xrTimeline"></section>
              <section class="card xr-card xr-o6" id="xrMethods"></section>
            </div>
          </div>
        </div>
      </div>`;
    el = {
      seg: $('#xrSeg', root), stats: $('.xr-stats', root), crumbs: $('.xr-crumbs', root), chip: $('.xr-chipwrap', root),
      legend: $('.xr-legend', root), types: $('#xrTypes', root), hist: $('#xrHist', root), largest: $('#xrLargest', root),
      timeline: $('#xrTimeline', root), methods: $('#xrMethods', root), deepest: $('#xrDeepest', root),
      empty: $('.xr-empty', root), content: $('.xr-content', root), msg: $('.xr-msg', root), card: $('.xr-tm-card', root),
      scroller: $('.xr', root),
    };
    tm.canvas = $('.xr-canvas', root);
    tm.ctx = tm.canvas.getContext('2d');
    tm.stage = $('.xr-stage', root);
    setupCanvas();
  }

  function clearCaches() {
    sortedCache.clear();
    tbCache.clear();
    tm.base = null; tm.items = []; tm.hover = null; tm.hlItem = null; tm.ready = false; tm.w = 0; tm.h = 0;
    cancelAnim();
  }

  function showNone() {
    data = null;
    el.content.hidden = true;
    el.empty.hidden = false;
  }

  function refresh() {
    dirty = false;
    clearCaches();
    V.hideTip();
    const a = V.S.archive;
    if (!a || !V.S.root) { showNone(); return; }
    const t0 = performance.now();
    data = analyze();
    if (!V.S.root.files && !data.fileCount) { showNone(); return; }
    el.empty.hidden = true;
    el.content.hidden = false;
    st = { mode: V.S.packedKnown ? 'comp' : 'type', cur: startNode(), filter: null, hl: null };
    renderModeSeg();
    renderStats();
    renderTypes();
    renderHist();
    renderLargest();
    renderTimeline();
    renderMethods();
    renderDeepest();
    renderLegend();
    // treemap
    const totalSize = V.S.root.size;
    el.msg.hidden = totalSize > 0;
    el.msg.textContent = totalSize > 0 ? '' : 'Every file in this archive is empty, so there is nothing to size.';
    tm.canvas.style.visibility = totalSize > 0 ? 'visible' : 'hidden';
    tm.ready = totalSize > 0;
    if (tm.ready) { relayout(); renderCrumbs(); updateAria(); present(); }
    else { el.crumbs.innerHTML = ''; el.chip.innerHTML = ''; }
    if (window.console && console.debug) console.debug(`[xray] analyzed ${V.fmt.num(a.entries.length)} entries in ${Math.round(performance.now() - t0)} ms`);
  }

  function setMode(mode) {
    if (mode === st.mode) return;
    if (mode === 'comp' && !V.S.packedKnown) return;
    st.mode = mode;
    renderModeSeg();
    renderLegend();
    if (tm.ready) { cancelAnim(); relayout(); present(); }
  }
  function toggleFilter(key) {
    st.filter = st.filter === key ? null : key;
    $$('[data-type]', el.types).forEach((b) => { if (b.matches('button')) b.setAttribute('aria-pressed', b.dataset.type === st.filter); });
    $$('.xr-lg-btn', el.legend).forEach((b) => b.setAttribute('aria-pressed', b.dataset.type === st.filter));
    if (tm.ready) { cancelAnim(); relayout(); renderCrumbs(); present(); }
    else renderCrumbs();
  }

  function onClick(e) {
    const mode = e.target.closest('[data-mode]');
    if (mode) { if (mode.getAttribute('aria-disabled') === 'true') return; setMode(mode.dataset.mode); return; }
    const crumb = e.target.closest('[data-crumb]');
    if (crumb) {
      const n = el.crumbs._chain && el.crumbs._chain[Number(crumb.dataset.crumb)];
      if (n) go(n, { dir: 'out' });
      return;
    }
    if (e.target.closest('[data-clear]')) { toggleFilter(st.filter); return; }
    const type = e.target.closest('button[data-type], .xr-bseg[data-type]');
    if (type) { toggleFilter(type.dataset.type); return; }
    const rev = e.target.closest('[data-reveal]');
    if (rev) { V.files?.reveal?.(rev.dataset.reveal); }
  }

  /* ------------------------------------------------------------------ public */
  function focus(path) {
    const a = V.S.archive;
    if (!a) return;
    const p = String(path || '').replace(/^\/+|\/+$/g, '');
    const n = V.S.map.get(p);
    if (!n || n === V.S.root) return;
    if (V.S.view !== 'xray') V.showView('xray');
    if (dirty) refresh();
    if (!data || !tm.ready) return;
    go(n.parent || V.S.root, { hl: n, dir: 'in' });
    try { el.card.scrollIntoView({ block: 'nearest', behavior: reduced() ? 'auto' : 'smooth' }); } catch (_) { /* older engines */ }
  }
  V.xray.focus = focus;

  V.views.xray = {
    mount(section) {
      root = section;
      buildSkeleton();
      root.addEventListener('click', onClick);
      if (window.ResizeObserver) {
        new ResizeObserver(() => {
          if (!active || !data || !data.timeline) return;
          const w = Math.max(280, Math.floor(el.timeline.clientWidth - 40));
          if (Math.abs(w - tlWidth) > 3) renderTimeline();
        }).observe(el.timeline);
      }
      V.on('archive-opened', () => { dirty = true; });
      V.on('archive-closed', () => { dirty = true; data = null; clearCaches(); });
    },
    show() {
      active = true;
      if (!root) return;
      if (dirty) refresh();
      else resizeCheck();
    },
    hide() {
      active = false;
      V.hideTip();
    },
    back() {
      return goUp();
    },
  };
})();

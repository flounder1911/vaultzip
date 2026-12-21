/* VaultZip Files view: toolbar, compression strip, breadcrumb, virtual table, search, inspector. */
(() => {
  'use strict';
  const V = window.V;
  const ROW_H = 36;
  const OVERSCAN = 10;
  const SEARCH_CAP = 50000;
  const SEARCH_CHUNK = 12000;
  const CACHE_MAX = 6;
  const SMALL_SORT = 20000;

  const esc = (s) => V.esc(s);
  const coll = new Intl.Collator(undefined, { numeric: true, sensitivity: 'base' });
  const searchInput = () => document.getElementById('search');

  const st = {
    root: null, archive: null, cur: null,
    q: '', results: null, searching: false, capped: false, searchToken: 0,
    rows: [], sel: new Set(), anchor: -1, focus: -1,
    sort: { key: 'name', dir: 1 },
    rs: -1, re: -1, lvl: 0,
    metaToken: 0, cache: new Map(), stripSegs: [], stripHover: -1,
    typeBuf: '', typeAt: 0, inspRaf: 0, scrollRaf: 0, stripRaf: 0, crumbRaf: 0,
  };
  const el = {};

  /* ------------------------------------------------------------------ helpers */
  const cssCache = {};
  const cssVar = (n) => cssCache[n] ?? (cssCache[n] = getComputedStyle(document.documentElement).getPropertyValue(n).trim());
  const typeHex = (t) => { const m = /--[\w-]+/.exec(t.color); return m ? cssVar(m[0]) : '#6f746f'; };
  const packedOK = (n) => V.S.packedKnown && !n.unknown;
  const num = (n) => V.fmt.num(n);
  const plural = (n, one, many) => `${num(n)} ${n === 1 ? one : many}`;
  const fmtCrc = (r) => (r >>> 0).toString(16).toUpperCase().padStart(8, '0');
  const fmtOff = (o) => '0x' + Number(o).toString(16).toUpperCase().padStart(8, '0');
  const parentOf = (n) => (n.parent ? n.parent.path : '');
  const clamp = (v, a, b) => Math.max(a, Math.min(b, v));

  const DBL = /\.(pdf|docx?|xlsx?|pptx?|txt|rtf|csv|jpe?g|png|gif|bmp|mp3|mp4|zip|rar|7z)\.(exe|scr|bat|cmd|com|ps1|vbs|vbe|js|jse|jar|msi|lnk|hta|pif|cpl|wsf)$/i;
  const WIN_BAD = /[<>:"|?*\u0000-\u001f]|[. ]$/;
  const WIN_RES = /^(con|prn|aux|nul|com[1-9]|lpt[1-9])(\..*)?$/i;
  const badWinName = (name) => WIN_BAD.test(name) || WIN_RES.test(name);

  function flagsOf(n) {
    const e = n.e;
    if (!e) return { enc: false, unsafe: false, dbl: false, link: false };
    return { enc: !!e.e, unsafe: !!e.u, dbl: !n.dir && DBL.test(n.name), link: !!e.l };
  }

  const TYPE_SINGULAR = { image: 'Image', video: 'Video', code: 'Code', doc: 'Document', audio: 'Audio', archive: 'Archive', program: 'Program or script', other: 'File', folder: 'Folder' };
  function typeLabel(n, t) {
    if (n.dir) return 'Folder';
    if (t.key === 'other') {
      const x = V.types.ext(n.name);
      if (x) return `${x.toUpperCase()} file`;
    }
    return TYPE_SINGULAR[t.key] || 'File';
  }

  function attrText(n) {
    const e = n.e;
    if (!e || e.a == null) return '—';
    const host = String(e.h || '');
    if (/unix|linux|mac|bsd/i.test(host)) {
      const mode = (e.a >>> 16) & 0xffff;
      if (mode) {
        const kind = (mode & 0o170000) === 0o120000 ? 'l' : (mode & 0o170000) === 0o040000 ? 'd' : '-';
        let s = kind;
        for (let i = 0; i < 9; i++) s += mode & (1 << (8 - i)) ? 'rwxrwxrwx'[i] : '-';
        return `${s} (${(mode & 0o777).toString(8)})`;
      }
    }
    const low = e.a & 0xff;
    const out = [];
    if (low & 1) out.push('Read-only');
    if (low & 2) out.push('Hidden');
    if (low & 4) out.push('System');
    if (low & 0x20) out.push('Archive');
    return out.length ? out.join(', ') : 'None set';
  }
  const HOSTS = { dos: 'MS-DOS', windows: 'Windows', unix: 'Unix' };
  const hostText = (h) => (h ? HOSTS[String(h).toLowerCase()] || String(h) : '—');

  function notesFor(n) {
    const e = n.e;
    const out = [];
    if (e && e.u) out.push(['critical', 'danger', 'Path tries to leave the folder. VaultZip keeps it inside the destination.']);
    if (!n.dir && e) {
      const t = V.types.of(n.name, false);
      if (t.key === 'program') out.push(['warning', 'warn', 'Runs code when opened.']);
      if (DBL.test(n.name)) out.push(['serious', 'warn', 'Double extension. It looks like a document but is a program.']);
      if (e.c > 0 && e.s / e.c > 1000) out.push(['warning', 'warn', `Very high expansion: ${num(Math.round(e.s / e.c))} times its packed size.`]);
    }
    if (e && badWinName(n.name)) out.push(['warning', 'warn', "Name Windows can't use. VaultZip renames it."]);
    return out;
  }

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
  function roundRectPath(ctx, x, y, w, h, r) {
    ctx.beginPath();
    if (ctx.roundRect) ctx.roundRect(x, y, w, h, r); else ctx.rect(x, y, w, h);
  }

  const readPrefs = () => { try { return { replace: true, ...JSON.parse(localStorage.getItem('vaultzip.extract')) }; } catch { return { replace: true }; } };

  /* ------------------------------------------------------------------ sorting */
  const KEYS = {
    name: (n) => n.name,
    size: (n) => n.size,
    packed: (n) => (packedOK(n) ? n.packed : -1),
    saved: (n) => { const s = V.saving(n); return s == null ? -1 : s; },
    method: (n) => String((n.e && n.e.m) || '').toLowerCase(),
    modified: (n) => (n.e && n.e.t != null ? n.e.t : -1),
    crc: (n) => (n.e && n.e.r != null ? n.e.r >>> 0 : -1),
  };
  function sortList(list) {
    const { key, dir } = st.sort;
    const get = KEYS[key];
    const small = list.length <= SMALL_SORT;
    const isStr = key === 'name' || key === 'method';
    const dec = new Array(list.length);
    for (let i = 0; i < list.length; i++) {
      const n = list[i];
      const t = small ? n.name : n.name.toLowerCase();
      dec[i] = { n, d: n.dir ? 0 : 1, t, k: key === 'name' ? t : get(n) };
    }
    const byName = small ? (a, b) => coll.compare(a.t, b.t) : (a, b) => (a.t < b.t ? -1 : a.t > b.t ? 1 : 0);
    dec.sort((a, b) => {
      if (a.d !== b.d) return a.d - b.d;
      let c;
      if (key === 'name') c = byName(a, b);
      else if (isStr) c = a.k < b.k ? -1 : a.k > b.k ? 1 : 0;
      else c = a.k - b.k;
      if (c) return c * dir;
      c = byName(a, b);
      if (c) return c;
      return a.n.path < b.n.path ? -1 : a.n.path > b.n.path ? 1 : 0;
    });
    return dec.map((x) => x.n);
  }

  /* ------------------------------------------------------------------ template */
  function template() {
    const th = (k, label, cls) => `<div class="files-hc c-${cls}${cls === 'size' || cls === 'packed' ? ' right' : ''}" role="columnheader" data-k="${k}"><button class="files-th" data-k="${k}"><span>${label}</span><span class="files-sort"></span></button></div>`;
    return `
    <div class="files-root" data-role="root">
      <div class="files-main">
        <section class="card files-toolbar" aria-label="Archive">
          <div class="files-title-block">
            <h1 class="files-title" data-role="title"></h1>
            <div class="files-chips" data-role="chips"></div>
          </div>
          <div class="files-actions">
            <button class="btn ghost files-details-btn" data-act="details" aria-expanded="false">${V.icon('info')}<span>Details</span></button>
            <button class="btn" data-act="test">${V.icon('test')}<span>Test</span></button>
            <button class="btn" data-act="add" data-role="add" hidden>${V.icon('plus')}<span>Add files</span></button>
            <button class="btn danger" data-act="delete" data-role="delete" hidden disabled>${V.icon('trash')}<span>Delete</span></button>
            <button class="btn primary" data-act="extract">${V.icon('extract')}<span data-role="extractLbl">Extract</span></button>
          </div>
        </section>
        <section class="panel files-strip">
          <canvas data-role="strip" role="img" aria-label="Compression overview of this folder"></canvas>
          <p class="files-caption muted" data-role="caption"></p>
        </section>
        <nav class="files-crumbs" data-role="crumbs" aria-label="Folder path"></nav>
        <section class="panel files-tablecard" data-role="tablecard" data-lvl="0">
          <div class="files-scroll" data-role="scroll" tabindex="0" role="grid" aria-label="Archive contents" aria-multiselectable="true">
            <div class="files-inner" data-role="inner">
              <div class="files-head" role="row" data-role="head">
                ${th('name', 'Name', 'name')}${th('size', 'Size', 'size')}${th('packed', 'Packed', 'packed')}${th('saved', 'Saved', 'saved')}${th('method', 'Method', 'method')}${th('modified', 'Modified', 'mod')}${th('crc', 'CRC32', 'crc')}
              </div>
              <div class="files-empty empty" data-role="empty" hidden></div>
              <div class="files-body" data-role="body"><div class="files-rows" data-role="rows"></div></div>
            </div>
          </div>
        </section>
      </div>
      <aside class="card files-inspector" aria-label="Details" data-role="insp">
        <div class="files-insp-head">
          <h2 class="card-title">Details</h2>
          <button class="icon-btn files-insp-x" data-act="close-insp" aria-label="Close details">${V.icon('close')}</button>
        </div>
        <div class="files-insp-body" data-role="ibody"></div>
      </aside>
    </div>`;
  }

  /* ------------------------------------------------------------------ mount */
  function mount(section) {
    st.root = section;
    section.innerHTML = template();
    for (const n of section.querySelectorAll('[data-role]')) el[n.dataset.role] = n;

    el.head.addEventListener('click', (e) => {
      const b = e.target.closest('.files-th');
      if (!b) return;
      const k = b.dataset.k;
      if (st.sort.key === k) st.sort.dir = -st.sort.dir;
      else st.sort = { key: k, dir: k === 'name' || k === 'method' ? 1 : -1 };
      updateHeaders();
      rebuildRows();
    });

    el.scroll.addEventListener('scroll', () => {
      if (st.scrollRaf) return;
      st.scrollRaf = requestAnimationFrame(() => { st.scrollRaf = 0; renderRows(false); });
    }, { passive: true });
    el.scroll.addEventListener('keydown', onKey);
    el.rows.addEventListener('mousedown', onRowDown);
    el.rows.addEventListener('dblclick', (e) => {
      const r = e.target.closest('.files-row');
      if (r) openNode(st.rows[+r.dataset.i]);
    });
    el.rows.addEventListener('contextmenu', onRowMenu);
    el.inner.addEventListener('mousedown', (e) => {
      if ((e.target === el.inner || e.target === el.body || e.target === el.empty) && e.button === 0 && st.sel.size) {
        st.sel = new Set(); st.anchor = -1; selChanged();
      }
    });

    st.root.addEventListener('click', onActionClick);
    el.crumbs.addEventListener('click', onCrumbClick);

    el.strip.addEventListener('mousemove', onStripMove);
    el.strip.addEventListener('mouseleave', () => { V.hideTip(); if (st.stripHover !== -1) { st.stripHover = -1; drawStrip(); } });
    el.strip.addEventListener('click', onStripClick);

    const ro = new ResizeObserver((entries) => {
      for (const en of entries) {
        if (en.target === el.scroll) { updateLevel(); renderRows(true); }
        else if (en.target === el.strip) { if (!st.stripRaf) st.stripRaf = requestAnimationFrame(() => { st.stripRaf = 0; drawStrip(); }); }
        else if (en.target === el.crumbs) { if (!st.crumbRaf) st.crumbRaf = requestAnimationFrame(() => { st.crumbRaf = 0; renderCrumbs(); }); }
      }
    });
    ro.observe(el.scroll); ro.observe(el.strip); ro.observe(el.crumbs);

    updateHeaders();
    if (V.S.archive) onOpened(V.S.archive);
    else renderEmptyShell();
  }

  function show() {
    if (V.S.archive && V.S.archive !== st.archive) onOpened(V.S.archive);
    updateLevel();
    renderRows(true);
    renderCrumbs();
    drawStrip();
    renderInspector();
  }
  function hide() { V.hideTip?.(); V.closeMenu?.(); st.root?.classList.remove('insp-open'); }

  function renderEmptyShell() {
    el.title.textContent = '';
    el.chips.innerHTML = '';
    el.caption.textContent = '';
    el.crumbs.innerHTML = '';
    el.ibody.innerHTML = '';
    setRows([]);
  }

  /* ------------------------------------------------------------------ archive lifecycle */
  function onOpened(info) {
    if (!st.root) return;
    const same = !!st.archive && st.archive.path === info.path;
    const prevCur = st.cur ? st.cur.path : null;
    st.archive = info;
    st.cache.clear();
    st.stripSegs = []; st.stripHover = -1;
    const node = same && prevCur != null ? V.S.map.get(prevCur) : null;
    st.cur = node && node.dir ? node : V.S.root;
    st.sel = new Set(); st.anchor = st.focus = -1;
    if (!same) { st.q = ''; st.results = null; st.searching = false; st.searchToken++; }
    el.add.hidden = !info.can_modify;
    el.delete.hidden = !info.can_modify;
    el.title.textContent = info.name;
    el.title.setAttribute('data-tip', info.path);
    renderChips(info);
    if (st.q) {
      // Keep the search after a reload; results are recomputed against the new listing.
      runSearch(st.q);
    } else {
      rebuildRows();
    }
    renderCrumbs();
    updateToolbar();
    scheduleMeta();
  }

  function onClosed() {
    st.archive = null; st.cur = null; st.q = ''; st.results = null; st.searching = false; st.searchToken++;
    st.sel = new Set(); st.anchor = st.focus = -1; st.cache.clear(); st.stripSegs = [];
    st.metaToken++;
    if (st.root) { renderEmptyShell(); updateToolbar(); st.root.classList.remove('insp-open'); }
  }

  function renderChips(a) {
    const enc = a.encrypted_headers || a.entries.some((e) => e.e);
    const chips = [`<span class="chip accent">${esc(a.format)}</span>`];
    if (a.solid) chips.push('<span class="chip">Solid</span>');
    if (enc) chips.push(`<span class="chip">${V.icon('lock')}Encrypted</span>`);
    if (a.multi_volume) chips.push('<span class="chip">Multi-part</span>');
    if (a.recovery_record) chips.push('<span class="chip">Recovery record</span>');
    el.chips.innerHTML = chips.join('');
  }

  function updateToolbar() {
    const n = st.sel.size;
    el.extractLbl.textContent = n ? `Extract ${plural(n, 'item', 'items')}` : 'Extract';
    el.delete.disabled = n === 0;
  }

  /* ------------------------------------------------------------------ rows */
  function rebuildRows() {
    if (!st.archive || !st.cur) { setRows([]); return; }
    const list = st.q ? (st.results || []).slice() : st.cur.kids.slice();
    setRows(sortList(list));
  }

  function setRows(list) {
    st.rows = list;
    el.body.style.height = `${list.length * ROW_H}px`;
    el.scroll.setAttribute('aria-rowcount', String(list.length + 1));
    st.rs = st.re = -1;
    el.scroll.scrollTop = 0;
    updateEmpty();
    renderRows(true);
  }

  function updateEmpty() {
    const n = st.rows.length;
    el.empty.hidden = n > 0 || !st.archive;
    if (n > 0 || !st.archive) return;
    let h;
    if (st.q) {
      h = st.searching
        ? '<h3>Searching</h3><p>Looking through the archive.</p>'
        : `<h3>No files match '${esc(st.q)}'</h3><p>Check the spelling or try a shorter search.</p>`;
    } else if (st.archive.entries.length === 0) {
      h = `<h3>This archive is empty</h3><p>${st.archive.can_modify ? 'Use Add files to put something in it.' : 'There is nothing to show.'}</p>`;
    } else {
      h = `<h3>This folder is empty</h3><p>${st.archive.can_modify ? 'Use Add files to put something here.' : 'Go up a folder to see more.'}</p>`;
    }
    el.empty.innerHTML = h;
  }

  function renderRows(force) {
    const n = st.rows.length;
    if (!n) { el.rows.innerHTML = ''; st.rs = st.re = -1; return; }
    const top = el.scroll.scrollTop;
    const vh = el.scroll.clientHeight || 600;
    const vs = Math.floor(top / ROW_H);
    const ve = Math.ceil((top + vh) / ROW_H);
    if (!force && st.rs >= 0 && vs >= st.rs && ve <= st.re) return;
    const s = Math.max(0, vs - OVERSCAN);
    const e = Math.min(n, ve + OVERSCAN);
    const parts = [];
    for (let i = s; i < e; i++) parts.push(rowHTML(st.rows[i], i));
    el.rows.innerHTML = parts.join('');
    el.rows.style.transform = `translateY(${s * ROW_H}px)`;
    st.rs = s; st.re = e;
  }

  function rowHTML(n, i) {
    const e = n.e;
    const dir = n.dir;
    const t = V.types.of(n.name, dir);
    const fl = flagsOf(n);
    const sel = st.sel.has(n.path);
    const pk = packedOK(n);
    const sv = V.saving(n);
    let badges = '';
    if (fl.enc) badges += `<span class="files-badge" data-tip="Encrypted">${V.icon('lock')}</span>`;
    if (fl.unsafe) badges += `<span class="files-badge bad" data-tip="Path tries to leave the folder">${V.icon('warn')}</span>`;
    else if (fl.dbl) badges += `<span class="files-badge bad" data-tip="Double extension">${V.icon('warn')}</span>`;
    if (fl.link) badges += `<span class="files-badge" data-tip="Symbolic link">${V.icon('link')}</span>`;
    const sub = st.q ? `<span class="files-nm-p">${esc(parentOf(n) || 'Top of the archive')}</span>` : '';
    const cnt = dir ? `<span class="files-cnt">${plural(n.kids.length, 'item', 'items')}</span>` : '';
    const saved = sv == null
      ? '<span class="faint">—</span>'
      : `<span class="files-sbar"><i style="width:${(sv * 100).toFixed(0)}%;background:${V.seqColor(sv)}"></i></span><span class="files-spct num">${V.fmt.pct(sv)}</span>`;
    const method = dir ? '' : esc((e && e.m) || '—');
    const mod = e && e.t != null ? V.fmt.date(e.t) : (dir ? '' : '<span class="faint">—</span>');
    const crc = !dir && e && e.r != null ? `<span class="mono">${fmtCrc(e.r)}</span>` : (dir ? '' : '<span class="faint">—</span>');
    return `<div class="files-row${sel ? ' sel' : ''}${i === st.focus ? ' foc' : ''}" role="row" aria-selected="${sel}" aria-rowindex="${i + 2}" data-i="${i}">`
      + `<div class="c-name" role="gridcell"><span class="files-ico" style="--c:${t.color}">${V.icon(t.icon)}</span>`
      + `<span class="files-nm" data-tip="${esc(n.path)}"><span class="files-nm-t">${esc(n.name)}</span>${sub}</span>${cnt}<span class="files-badges">${badges}</span></div>`
      + `<div class="c-size num" role="gridcell">${V.fmt.bytes(n.size)}</div>`
      + `<div class="c-packed num" role="gridcell">${pk ? V.fmt.bytes(n.packed) : '<span class="faint">—</span>'}</div>`
      + `<div class="c-saved" role="gridcell">${saved}</div>`
      + `<div class="c-method" role="gridcell">${method}</div>`
      + `<div class="c-mod num" role="gridcell">${mod}</div>`
      + `<div class="c-crc" role="gridcell">${crc}</div>`
      + '</div>';
  }

  function updateLevel() {
    const w = el.scroll.clientWidth;
    if (!w) return;
    const lvl = w >= 940 ? 0 : w >= 840 ? 1 : w >= 740 ? 2 : w >= 640 ? 3 : 4;
    if (lvl !== st.lvl || el.tablecard.dataset.lvl !== String(lvl)) { st.lvl = lvl; el.tablecard.dataset.lvl = String(lvl); }
  }

  function updateHeaders() {
    for (const c of el.head.querySelectorAll('.files-hc')) {
      const on = c.dataset.k === st.sort.key;
      c.setAttribute('aria-sort', on ? (st.sort.dir > 0 ? 'ascending' : 'descending') : 'none');
      const ind = c.querySelector('.files-sort');
      ind.innerHTML = on ? V.icon('up') : '';
      ind.classList.toggle('desc', on && st.sort.dir < 0);
    }
  }

  function ensureVisible(i) {
    const sc = el.scroll;
    const vh = sc.clientHeight;
    const top = i * ROW_H;
    if (top < sc.scrollTop) sc.scrollTop = top;
    else if (top + ROW_H > sc.scrollTop + vh - ROW_H) sc.scrollTop = Math.max(0, top + ROW_H - (vh - ROW_H));
  }
  function scrollToIndex(i, center) {
    const sc = el.scroll;
    const top = i * ROW_H;
    sc.scrollTop = center ? Math.max(0, top - (sc.clientHeight - ROW_H) / 2) : top;
    renderRows(true);
  }

  /* ------------------------------------------------------------------ selection */
  function selChanged() {
    renderRows(true);
    updateToolbar();
    scheduleInspector();
    V.emit('selection', st.sel);
  }
  function selectOnly(i) {
    const n = st.rows[i]; if (!n) return;
    st.sel = new Set([n.path]); st.anchor = st.focus = i;
  }
  function toggleAt(i) {
    const n = st.rows[i]; if (!n) return;
    if (st.sel.has(n.path)) st.sel.delete(n.path); else st.sel.add(n.path);
    st.anchor = st.focus = i;
  }
  function rangeTo(i) {
    if (!st.rows[i]) return;
    const a = st.anchor < 0 ? 0 : st.anchor;
    const lo = Math.min(a, i), hi = Math.max(a, i);
    const s = new Set();
    for (let k = lo; k <= hi; k++) s.add(st.rows[k].path);
    st.sel = s; st.focus = i; st.anchor = a;
  }
  function selectAll() {
    const s = new Set();
    for (const n of st.rows) s.add(n.path);
    st.sel = s; st.anchor = 0;
    if (st.focus < 0 && st.rows.length) st.focus = 0;
  }
  const selNodes = () => {
    const out = [];
    for (const p of st.sel) { const n = V.S.map.get(p); if (n) out.push(n); }
    return out;
  };

  function onRowDown(e) {
    if (e.button !== 0) return;
    const r = e.target.closest('.files-row');
    if (!r) return;
    const i = +r.dataset.i;
    el.scroll.focus({ preventScroll: true });
    if (e.shiftKey) { rangeTo(i); e.preventDefault(); }
    else if (e.ctrlKey || e.metaKey) toggleAt(i);
    else selectOnly(i);
    selChanged();
  }

  function moveFocus(i, shift, ctrl) {
    const n = st.rows.length;
    if (!n) return;
    i = clamp(i, 0, n - 1);
    ensureVisible(i);
    if (shift) rangeTo(i);
    else if (ctrl) st.focus = i;
    else selectOnly(i);
    selChanged();
  }

  function typeAhead(ch) {
    const now = performance.now();
    if (now - st.typeAt > 800) st.typeBuf = '';
    st.typeAt = now;
    st.typeBuf += ch.toLowerCase();
    const b = st.typeBuf;
    const rows = st.rows;
    if (!rows.length) return;
    const start = b.length === 1 ? st.focus + 1 : Math.max(0, st.focus);
    for (let k = 0; k < rows.length; k++) {
      const i = (start + k) % rows.length;
      if (rows[i].name.toLowerCase().startsWith(b)) { moveFocus(i, false, false); return; }
    }
  }

  function onKey(e) {
    const n = st.rows.length;
    const ctrl = e.ctrlKey || e.metaKey;
    const page = Math.max(1, Math.floor((el.scroll.clientHeight - ROW_H) / ROW_H) - 1);
    const f = st.focus;
    switch (e.key) {
      case 'ArrowDown': e.preventDefault(); moveFocus(f < 0 ? 0 : f + 1, e.shiftKey, ctrl); break;
      case 'ArrowUp': e.preventDefault(); moveFocus(f < 0 ? 0 : f - 1, e.shiftKey, ctrl); break;
      case 'PageDown': e.preventDefault(); moveFocus(f + page, e.shiftKey, ctrl); break;
      case 'PageUp': e.preventDefault(); moveFocus(f < 0 ? 0 : f - page, e.shiftKey, ctrl); break;
      case 'Home': e.preventDefault(); moveFocus(0, e.shiftKey, ctrl); break;
      case 'End': e.preventDefault(); moveFocus(n - 1, e.shiftKey, ctrl); break;
      case 'Enter': {
        e.preventDefault();
        const node = f >= 0 && st.rows[f] ? st.rows[f] : (st.sel.size === 1 ? V.S.map.get(st.sel.values().next().value) : null);
        openNode(node);
        break;
      }
      case 'Backspace': e.preventDefault(); back(); break;
      case 'Delete': if (st.archive?.can_modify && st.sel.size) { e.preventDefault(); deleteSelection(); } break;
      case 'Escape': if (st.sel.size) { st.sel = new Set(); st.anchor = -1; selChanged(); } break;
      case ' ':
        e.preventDefault();
        if (ctrl && f >= 0) { toggleAt(f); selChanged(); }
        break;
      default:
        if (ctrl && (e.key === 'a' || e.key === 'A')) { e.preventDefault(); selectAll(); selChanged(); }
        else if (!ctrl && !e.altKey && e.key.length === 1) typeAhead(e.key);
    }
  }

  /* ------------------------------------------------------------------ navigation */
  function leaveSearch() {
    if (!st.q) return;
    st.q = ''; st.results = null; st.searching = false; st.capped = false; st.searchToken++;
    const inp = searchInput();
    if (inp) inp.value = '';
  }

  function goTo(path, { select = null } = {}) {
    const node = V.S.map.get(path);
    if (!node || !node.dir) return;
    leaveSearch();
    st.cur = node;
    st.sel = new Set(); st.anchor = st.focus = -1;
    st.stripHover = -1;
    rebuildRows();
    if (select) {
      const i = st.rows.findIndex((r) => r.path === select);
      if (i >= 0) {
        st.sel.add(select); st.anchor = st.focus = i;
        scrollToIndex(i, true);
      }
    }
    renderCrumbs();
    updateToolbar();
    scheduleMeta();
    V.emit('selection', st.sel);
  }

  function back() {
    if (!st.archive || !st.cur) return;
    if (st.q) { clearSearch(); return; }
    if (st.cur.parent) goTo(st.cur.parent.path, { select: st.cur.path });
  }

  function reveal(path) {
    if (!V.S.archive) return;
    const p = String(path || '').replace(/^\/+/, '');
    const n = V.S.map.get(p);
    if (!n) return;
    V.showView('files');
    if (!st.archive || st.archive !== V.S.archive) onOpened(V.S.archive);
    goTo(n.parent ? n.parent.path : '', { select: n.path });
    el.scroll.focus({ preventScroll: true });
  }

  function openNode(n) {
    if (!n) return;
    if (n.dir) { goTo(n.path); return; }
    const a = st.archive;
    V.runJob('Opening', () => V.call('open_entry', { path: a.path, entry: n.e ? n.e.p : n.path, password: V.S.password }));
  }

  /* ------------------------------------------------------------------ breadcrumb */
  function renderCrumbs() {
    const nav = el.crumbs;
    if (!st.archive || !st.cur) { nav.innerHTML = ''; return; }
    if (st.q) {
      const count = st.results ? st.results.length : 0;
      nav.innerHTML = `<span class="files-crumb-res">Results for '${esc(st.q)}' (${num(count)}${st.capped ? '+' : ''}${st.searching ? ', searching' : ''})</span>`
        + '<button class="btn ghost small files-clear" data-act="clear-search">Clear search</button>';
      return;
    }
    const chain = [];
    for (let n = st.cur; n; n = n.parent) chain.unshift(n);
    const sep = `<span class="files-crumb-sep" aria-hidden="true">${V.icon('chevron')}</span>`;
    const build = (h) => {
      const parts = [];
      chain.forEach((n, i) => {
        const last = i === chain.length - 1;
        if (i >= 1 && i <= h) {
          if (i === 1) parts.push(sep, `<button class="files-crumb" data-act="more" aria-label="Show hidden folders" aria-haspopup="menu">…</button>`);
          return;
        }
        if (i > 0) parts.push(sep);
        const label = i === 0 ? n.name || st.archive.name : n.name;
        parts.push(`<button class="files-crumb${last ? ' cur' : ''}" data-i="${i}" data-tip="${esc(n.path || label)}"${last ? ' aria-current="location"' : ''}>${i === 0 ? V.icon('files') : ''}<span>${esc(label)}</span></button>`);
      });
      return parts.join('');
    };
    let h = 0;
    nav.innerHTML = build(0);
    if (nav.clientWidth > 0) {
      while (nav.scrollWidth > nav.clientWidth + 1 && h < chain.length - 2) {
        h++;
        nav.innerHTML = build(h);
      }
    }
    st.crumbChain = chain;
    st.crumbHidden = h;
  }

  function onCrumbClick(e) {
    const more = e.target.closest('[data-act="more"]');
    if (more) {
      const r = more.getBoundingClientRect();
      const items = [];
      for (let i = 1; i <= st.crumbHidden; i++) {
        const n = st.crumbChain[i];
        items.push({ label: n.name, icon: 'folder', onClick: () => goTo(n.path) });
      }
      V.menu(r.left, r.bottom + 4, items);
      return;
    }
    if (e.target.closest('[data-act="clear-search"]')) { clearSearch(); return; }
    const b = e.target.closest('.files-crumb[data-i]');
    if (!b) return;
    const n = st.crumbChain[+b.dataset.i];
    if (n) goTo(n.path);
  }

  /* ------------------------------------------------------------------ search */
  function clearSearch() {
    const inp = searchInput();
    if (inp) inp.value = '';
    V.emit('search', '');
  }

  function onSearch(text) {
    if (!st.archive) return;
    text = String(text || '').trim();
    if (text === st.q) return;
    st.sel = new Set(); st.anchor = st.focus = -1;
    if (!text) {
      leaveSearch();
      rebuildRows();
      renderCrumbs();
      updateToolbar();
      scheduleInspector();
      V.emit('selection', st.sel);
      return;
    }
    runSearch(text);
  }

  function runSearch(text) {
    const token = ++st.searchToken;
    const q = text.toLowerCase();
    const entries = st.archive.entries;
    const map = V.S.map;
    const results = [];
    const seen = new Set();
    let i = 0;
    st.q = text; st.results = results; st.searching = true; st.capped = false;
    st.sel = new Set(); st.anchor = st.focus = -1;
    renderCrumbs();
    updateToolbar();
    rebuildRows();
    let first = true;
    const step = () => {
      if (token !== st.searchToken) return;
      const end = Math.min(entries.length, i + SEARCH_CHUNK);
      for (; i < end && results.length < SEARCH_CAP; i++) {
        let p = entries[i].p;
        if (p.charCodeAt(0) === 47) p = p.replace(/^\/+/, '');
        if (!p) continue;
        if (p.toLowerCase().includes(q)) {
          const n = map.get(p);
          if (n && !seen.has(n)) { seen.add(n); results.push(n); }
        }
      }
      const capped = results.length >= SEARCH_CAP;
      const done = i >= entries.length || capped;
      if (done) {
        st.searching = false;
        st.capped = capped && i < entries.length;
        rebuildRows();
        renderCrumbs();
        scheduleInspector();
        return;
      }
      if (first) { first = false; rebuildRows(); }
      renderCrumbs();
      setTimeout(step, 0);
    };
    setTimeout(step, 0);
  }

  /* ------------------------------------------------------------------ folder meta: strip, caption */
  function folderFiles(node) {
    let ent = st.cache.get(node.path);
    if (ent) return ent;
    const files = [];
    const stack = [node];
    while (stack.length) {
      const d = stack.pop();
      for (const k of d.kids) {
        if (k.dir) stack.push(k);
        else if (k.size > 0) files.push(k);
      }
    }
    files.sort((a, b) => b.size - a.size);
    let total = 0;
    for (const f of files) total += f.size;
    ent = { files, total };
    if (st.cache.size >= CACHE_MAX) st.cache.delete(st.cache.keys().next().value);
    st.cache.set(node.path, ent);
    return ent;
  }

  function scheduleMeta() {
    const tok = ++st.metaToken;
    renderCaption();
    if (!st.sel.size) renderInspector();
    setTimeout(() => {
      if (tok !== st.metaToken || !st.cur) return;
      folderFiles(st.cur);
      drawStrip();
      if (!st.sel.size) renderInspector();
    }, 0);
  }

  function renderCaption() {
    const c = st.cur;
    if (!st.archive || !c) { el.caption.textContent = ''; return; }
    const label = c === V.S.root ? 'This archive' : 'This folder';
    if (!c.files) { el.caption.textContent = `${label} has no files.`; return; }
    let t = `${label}: ${plural(c.files, 'file', 'files')}, ${V.fmt.bytes(c.size)} unpacked`;
    if (packedOK(c)) {
      t += `, ${V.fmt.bytes(c.packed)} packed`;
      const sv = V.saving(c);
      if (sv != null) t += `, ${V.fmt.pct(sv)} saved`;
    } else t += ', packed size not recorded';
    el.caption.textContent = t;
  }

  function drawStrip() {
    const c = el.strip;
    const W = c.clientWidth;
    const H = 28;
    if (!W || !st.cur) return;
    const ctx = prep(c, W, H);
    ctx.save();
    roundRectPath(ctx, 0, 0, W, H, 8);
    ctx.clip();
    ctx.fillStyle = cssVar('--panel-2');
    ctx.fillRect(0, 0, W, H);
    const ent = st.cache.get(st.cur.path);
    const segs = [];
    if (ent && ent.total > 0) {
      const files = ent.files;
      const total = ent.total;
      let x = 0, used = 0, idx = 0;
      const known = V.S.packedKnown;
      for (; idx < files.length; idx++) {
        const f = files[idx];
        const w = (f.size / total) * W;
        if (w < 1) break;
        const color = known ? V.seqColor(f.unknown ? null : V.saving(f)) : typeHex(V.types.of(f.name, false));
        const gap = w >= 4 ? 1 : 0;
        ctx.fillStyle = color;
        ctx.fillRect(x, 0, w - gap, H);
        segs.push({ x0: x, x1: x + w, node: f });
        x += w; used += f.size;
      }
      if (idx < files.length) {
        ctx.fillStyle = '#4a4e4a';
        ctx.fillRect(x, 0, Math.max(1, W - x), H);
        segs.push({ x0: x, x1: W, tail: true, count: files.length - idx, size: total - used });
      }
      if (st.stripHover >= 0 && segs[st.stripHover]) {
        const s = segs[st.stripHover];
        ctx.fillStyle = 'rgba(255,255,255,.2)';
        ctx.fillRect(s.x0, 0, Math.max(1, s.x1 - s.x0), H);
      }
    }
    ctx.restore();
    st.stripSegs = segs;
    c.style.cursor = segs.length ? 'pointer' : 'default';
  }

  function segIndexAt(x) {
    const s = st.stripSegs;
    let lo = 0, hi = s.length - 1, ans = -1;
    while (lo <= hi) {
      const mid = (lo + hi) >> 1;
      if (s[mid].x0 <= x) { ans = mid; lo = mid + 1; } else hi = mid - 1;
    }
    return ans >= 0 && x < s[ans].x1 + 0.5 ? ans : -1;
  }
  function segTip(s) {
    if (s.tail) return `<strong>${plural(s.count, 'smaller file', 'smaller files')}</strong><br>${V.fmt.bytes(s.size)} unpacked`;
    const n = s.node;
    const packed = packedOK(n) ? `${V.fmt.bytes(n.packed)} packed, ${V.fmt.pct(V.saving(n))} saved` : 'packed size not recorded';
    return `<strong>${esc(n.name)}</strong><br>${esc(n.path)}<br>${V.fmt.bytes(n.size)} unpacked, ${packed}`;
  }
  function onStripMove(e) {
    const r = el.strip.getBoundingClientRect();
    const i = segIndexAt(e.clientX - r.left);
    if (i !== st.stripHover) { st.stripHover = i; drawStrip(); }
    if (i < 0) { V.hideTip(); return; }
    V.showTip(segTip(st.stripSegs[i]), e.clientX, e.clientY);
  }
  function onStripClick(e) {
    const r = el.strip.getBoundingClientRect();
    const i = segIndexAt(e.clientX - r.left);
    const s = st.stripSegs[i];
    if (s && s.node) reveal(s.node.path);
  }

  /* ------------------------------------------------------------------ inspector */
  function scheduleInspector() {
    if (st.inspRaf) return;
    st.inspRaf = requestAnimationFrame(() => { st.inspRaf = 0; renderInspector(); });
  }

  function renderInspector() {
    if (!el.ibody) return;
    if (!st.archive || !st.cur) { el.ibody.innerHTML = ''; return; }
    const n = st.sel.size;
    if (n === 0) return renderSummary();
    if (n === 1) {
      const node = V.S.map.get(st.sel.values().next().value);
      if (node) return renderItem(node);
    }
    renderMulti();
  }

  function kv(rows) {
    return `<dl class="kv">${rows.map(([k, v]) => `<dt>${k}</dt><dd>${v}</dd>`).join('')}</dl>`;
  }

  function drawDonut(canvas, frac) {
    const S = 148;
    const ctx = prep(canvas, S, S);
    const cx = S / 2, cy = S / 2, r = 64;
    const packedC = '#4a4e4a';
    const savedC = cssVar('--seq-4');
    ctx.lineWidth = 16;
    const start = -Math.PI / 2;
    const arc = (a0, a1, color) => { ctx.beginPath(); ctx.strokeStyle = color; ctx.arc(cx, cy, r, a0, a1); ctx.stroke(); };
    if (frac == null || frac <= 0) arc(0, Math.PI * 2, frac == null ? cssVar('--seq-unknown') : packedC);
    else if (frac >= 1) arc(0, Math.PI * 2, savedC);
    else {
      const sa = frac * Math.PI * 2;
      const gap = 0.05;
      arc(start + gap / 2, start + sa - gap / 2, savedC);
      arc(start + sa + gap / 2, start + Math.PI * 2 - gap / 2, packedC);
    }
  }

  function renderSummary() {
    const c = st.cur;
    if (st.q) {
      const count = st.results ? st.results.length : 0;
      el.ibody.innerHTML = `<p class="files-insp-sub">Search results</p><p class="muted">${st.searching ? 'Searching the archive.' : `${plural(count, 'match', 'matches')}${st.capped ? ' shown (the search stops at 50,000)' : ''}.`} Select a result to see its details.</p>`;
      return;
    }
    const pk = packedOK(c);
    const sv = V.saving(c);
    const ent = st.cache.get(c.path);
    let largest = '<span class="muted">Calculating</span>';
    if (ent) {
      const f = ent.files[0];
      largest = f ? `<span class="files-trunc" style="display:block" data-tip="${esc(f.path)}">${esc(f.name)}</span>${V.fmt.bytes(f.size)}` : '—';
    }
    const savedBytes = pk ? Math.max(0, c.size - c.packed) : 0;
    const tip = pk && sv != null ? `Saved ${V.fmt.bytes(savedBytes)} of ${V.fmt.bytes(c.size)}` : 'Packed sizes are not recorded for this archive';
    el.ibody.innerHTML = `
      <div>
        <p class="files-insp-sub" data-tip="${esc(c === V.S.root ? st.archive.name : c.path)}">${c === V.S.root ? 'This archive' : esc(c.name)}</p>
        <div class="files-donut-wrap" data-tip="${esc(tip)}">
          <canvas class="files-donut" aria-hidden="true"></canvas>
          <div class="files-donut-mid"><b>${sv == null ? '—' : V.fmt.pct(sv)}</b><span>${sv == null ? 'not recorded' : 'saved'}</span></div>
        </div>
      </div>
      <ul class="files-legend">
        <li><i style="background:#4a4e4a"></i>Packed<b>${pk ? V.fmt.bytes(c.packed) : '—'}</b></li>
        <li><i style="background:${cssVar('--seq-4')}"></i>Saved<b>${pk && sv != null ? V.fmt.bytes(savedBytes) : '—'}</b></li>
      </ul>
      ${kv([
        ['Files', num(c.files)],
        ['Folders', num(c.folders)],
        ['Unpacked', V.fmt.bytes(c.size)],
        ['Packed', pk ? V.fmt.bytes(c.packed) : 'Not recorded'],
        ['Largest file', largest],
        ['Newest change', c.t != null ? `${V.fmt.date(c.t)}<br><span class="muted">${esc(V.fmt.ago(c.t))}</span>` : '—'],
      ])}
      <div class="files-insp-actions"><button class="btn" data-act="extract-folder">${V.icon('extract')}<span>${c === V.S.root ? 'Extract all' : 'Extract this folder'}</span></button></div>`;
    const cv = el.ibody.querySelector('.files-donut');
    if (cv) drawDonut(cv, pk ? sv : null);
  }

  /* One pair of thin bars per selected file: raw size over packed size, on a shared scale. */
  function ratioBars(nodes) {
    const files = nodes.filter((n) => !n.dir && n.size > 0);
    if (!files.length) return '';
    const shown = files.slice().sort((a, b) => b.size - a.size).slice(0, 12);
    const max = shown[0].size || 1;
    const rows = shown.map((n) => {
      const pk = packedOK(n);
      const sv = V.saving(n);
      const rw = Math.max(1.5, (n.size / max) * 100);
      const pw = pk ? Math.max(1.5, (n.packed / max) * 100) : 0;
      const label = pk && sv != null ? `${V.fmt.pct(sv)} saved` : 'Packed size not recorded';
      return `<li class="files-rb" data-tip="${esc(n.path)}: ${V.fmt.bytes(n.size)} raw${pk ? `, ${V.fmt.bytes(n.packed)} packed` : ''}">`
        + `<span class="files-rb-n"><span class="files-rb-name">${esc(n.name)}</span><span class="files-rb-v num">${label}</span></span>`
        + `<span class="files-rb-t"><i class="raw" style="width:${rw.toFixed(1)}%"></i></span>`
        + `<span class="files-rb-t"><i style="width:${pw.toFixed(1)}%;background:${pk ? V.seqColor(sv) : 'transparent'}"></i></span></li>`;
    }).join('');
    const more = files.length > shown.length ? `<li class="files-rb-more muted">and ${num(files.length - shown.length)} more</li>` : '';
    return `<div class="files-rbars"><h4>Packed compared with raw</h4>`
      + `<p class="files-rb-key muted"><span><i class="raw"></i>Raw</span><span><i class="pk"></i>Packed</span></p><ul>${rows}${more}</ul></div>`;
  }

  function renderItem(n) {
    const e = n.e;
    const t = V.types.of(n.name, n.dir);
    const pk = packedOK(n);
    const sv = V.saving(n);
    const rows = [['Path', esc(n.path || n.name)]];
    const exact = n.size >= 1024 ? `${V.fmt.bytes(n.size)} (${num(n.size)} bytes)` : V.fmt.bytes(n.size);
    if (n.dir) {
      rows.push(['Contains', `${plural(n.files, 'file', 'files')}, ${plural(n.folders, 'folder', 'folders')}`]);
      rows.push(['Unpacked', exact]);
      rows.push(['Packed', pk ? V.fmt.bytes(n.packed) : 'Not recorded']);
      rows.push(['Saved', sv == null ? '—' : V.fmt.pct(sv)]);
      rows.push(['Modified', e && e.t != null ? `${V.fmt.date(e.t)}<br><span class="muted">${esc(V.fmt.ago(e.t))}</span>` : '—']);
    } else {
      rows.push(['Size', exact]);
      rows.push(['Packed', pk ? V.fmt.bytes(n.packed) : 'Not recorded']);
      rows.push(['Saved', sv == null ? '—' : V.fmt.pct(sv)]);
      rows.push(['Method', esc((e && e.m) || '—')]);
      rows.push(['CRC32', e && e.r != null
        ? `<span class="files-kv-row"><span class="mono">${fmtCrc(e.r)}</span><button class="icon-btn files-copy" data-copy="${fmtCrc(e.r)}" aria-label="Copy CRC32">${V.icon('copy')}</button></span>`
        : '—']);
      rows.push(['Modified', e && e.t != null ? `${V.fmt.date(e.t)}<br><span class="muted">${esc(V.fmt.ago(e.t))}</span>` : '—']);
      rows.push(['Encrypted', e && e.e ? 'Yes' : 'No']);
      rows.push(['Attributes', esc(attrText(n))]);
      rows.push(['Made on', esc(hostText(e && e.h))]);
      rows.push(['Header offset', e && e.o != null ? `<span class="mono">${fmtOff(e.o)}</span>` : '—']);
    }
    const notes = notesFor(n);
    const notesHtml = notes.length
      ? `<div class="files-notes"><h4>Notes</h4>${notes.map(([kind, icon, text]) => `<div class="status ${kind}">${V.icon(icon)}<span>${esc(text)}</span></div>`).join('')}</div>`
      : '';
    el.ibody.innerHTML = `
      <div>
        <span class="files-bigico" style="--c:${t.color}">${V.icon(t.icon)}</span>
        <h3 class="files-insp-name">${esc(n.name)}</h3>
        <p class="files-insp-type">${esc(typeLabel(n, t))}</p>
      </div>
      ${kv(rows)}
      ${n.dir ? '' : ratioBars([n])}
      ${notesHtml}
      <div class="files-insp-actions">
        <button class="btn primary" data-act="i-extract">${V.icon('extract')}<span>Extract…</span></button>
        <button class="btn" data-act="i-open">${V.icon('open')}<span>Open</span></button>
        <button class="btn ghost" data-act="i-inspect">${V.icon('xray')}<span>Inspect</span></button>
      </div>`;
  }

  function renderMulti() {
    const nodes = selNodes();
    const top = nodes.filter((n) => {
      for (let p = n.parent; p; p = p.parent) if (st.sel.has(p.path)) return false;
      return true;
    });
    let size = 0, packed = 0, unknown = false;
    const mix = new Map();
    for (const n of top) {
      size += n.size; packed += n.packed;
      if (n.unknown) unknown = true;
      const key = n.dir ? 'folder' : V.types.of(n.name, false).key;
      const m = mix.get(key) || { count: 0, size: 0 };
      m.count++; m.size += n.size;
      mix.set(key, m);
    }
    const pk = V.S.packedKnown && !unknown;
    const sv = pk && size > 0 ? Math.max(0, Math.min(1, 1 - packed / size)) : null;
    const useSize = size > 0;
    const entries = [...mix.entries()].sort((a, b) => (useSize ? b[1].size - a[1].size : b[1].count - a[1].count));
    const bar = entries.map(([k, m]) => {
      const t = k === 'folder' ? { color: 'var(--t-folder)', label: 'Folders' } : V.types.get(k);
      return `<i style="flex:${Math.max(0.001, useSize ? m.size : m.count)} 1 0;background:${t.color}"></i>`;
    }).join('');
    const legend = entries.map(([k, m]) => {
      const t = k === 'folder' ? { color: 'var(--t-folder)', label: 'Folders' } : V.types.get(k);
      return `<li><i style="background:${t.color}"></i>${esc(t.label)}<b>${num(m.count)}</b></li>`;
    }).join('');
    const count = st.sel.size;
    el.ibody.innerHTML = `
      <div>
        <p class="files-insp-sub">${plural(count, 'item', 'items')} selected</p>
      </div>
      ${kv([
        ['Unpacked', V.fmt.bytes(size)],
        ['Packed', pk ? V.fmt.bytes(packed) : 'Not recorded'],
        ['Saved', sv == null ? '—' : V.fmt.pct(sv)],
      ])}
      <div><div class="files-mix" role="img" aria-label="Mix of file types in the selection">${bar}</div></div>
      <ul class="files-legend">${legend}</ul>
      ${ratioBars(nodes)}
      <div class="files-insp-actions">
        <button class="btn primary" data-act="i-extract">${V.icon('extract')}<span>Extract selected</span></button>
        ${st.archive.can_modify ? `<button class="btn danger" data-act="delete">${V.icon('trash')}<span>Delete</span></button>` : ''}
      </div>`;
  }

  /* ------------------------------------------------------------------ actions */
  const baseFor = () => (st.q || !st.cur ? '' : st.cur.path);

  function extractSelection() {
    const paths = [...st.sel];
    if (!paths.length) { V.extractFlow({}); return; }
    V.extractFlow({ selection: paths, base: baseFor() });
  }

  async function extractHere(paths) {
    const a = st.archive;
    if (!a) return;
    const dest = await V.call('default_dest', { path: a.path, here: true, entriesSingleTop: false });
    if (!dest) return;
    const req = { path: a.path, dest, here: false, selection: paths.length ? paths : null, base: baseFor(), password: V.S.password, overwrite: readPrefs().replace !== false, openAfter: false };
    const r = await V.runJob('Extracting', () => V.call('extract', { req }));
    if (r) V.reportExtract?.(r);
  }

  async function addFiles(folders) {
    const a = st.archive;
    if (!a || !a.can_modify) return;
    const picked = await V.call('pick_files', { folders });
    if (!picked || !picked.length) return;
    const folder = st.cur ? st.cur.path : '';
    const r = await V.runJob('Adding', () => V.call('zip_add', { path: a.path, sources: picked, folder, level: 'normal', password: V.S.password }));
    if (!r) return;
    if (r.errors && r.errors.length) V.toast(`Added ${plural(r.files, 'file', 'files')}. ${plural(r.errors.length, 'item', 'items')} couldn't be added: ${r.errors[0].path}: ${r.errors[0].error}`, 'warning');
    else V.toast(`Added ${plural(r.files, 'file', 'files')} to ${folder || a.name}`, 'good');
    await V.reload();
  }

  async function deleteSelection() {
    const a = st.archive;
    if (!a || !a.can_modify || !st.sel.size) return;
    const paths = [...st.sel];
    const n = paths.length;
    let text = "They will be removed from the archive file itself. This can't be undone.";
    if (n === 1) {
      const node = V.S.map.get(paths[0]);
      text = `${node ? node.name : paths[0]} will be removed from the archive file itself. ${node && node.dir ? 'Everything inside it goes too. ' : ''}This can't be undone.`;
    }
    const ok = await V.confirm({ title: n === 1 ? 'Delete this item?' : `Delete ${num(n)} items?`, text, okLabel: 'Delete', danger: true });
    if (!ok) return;
    const r = await V.runJob('Deleting', () => V.call('zip_delete', { path: a.path, paths }));
    if (!r) return;
    V.toast(`Deleted ${plural(n, 'item', 'items')} from the archive`, 'good');
    st.sel = new Set();
    await V.reload();
  }

  function copyText(text, done) {
    const fallback = () => V.toast("Couldn't copy to the clipboard. Select the text and press Ctrl+C.", 'warning');
    try {
      navigator.clipboard.writeText(text).then(() => V.toast(done), fallback);
    } catch { fallback(); }
  }

  function onRowMenu(e) {
    const r = e.target.closest('.files-row');
    if (!r) return;
    e.preventDefault();
    const i = +r.dataset.i;
    const n = st.rows[i];
    if (!n) return;
    if (!st.sel.has(n.path)) { selectOnly(i); selChanged(); }
    else { st.focus = i; }
    const paths = [...st.sel];
    const single = paths.length === 1 ? V.S.map.get(paths[0]) : null;
    const items = [
      { label: single && single.dir ? 'Open folder' : 'Open', icon: 'open', disabled: !single, onClick: () => openNode(single) },
      'sep',
      { label: 'Extract to…', icon: 'extract', onClick: extractSelection },
      { label: 'Extract here', icon: 'folder', onClick: () => extractHere(paths) },
      { label: 'Show in X-ray', icon: 'xray', disabled: !single, onClick: () => { V.showView('xray'); V.xray?.focus?.(single.path); } },
      { label: paths.length > 1 ? 'Copy paths' : 'Copy path', icon: 'copy', onClick: () => copyText(paths.join('\n'), paths.length > 1 ? 'Paths copied' : 'Path copied') },
    ];
    if (st.archive.can_modify) {
      items.push('sep', { label: 'Delete', icon: 'trash', danger: true, onClick: deleteSelection });
    }
    V.menu(e.clientX, e.clientY, items);
  }

  function onActionClick(e) {
    const copy = e.target.closest('[data-copy]');
    if (copy) { copyText(copy.dataset.copy, 'Copied'); return; }
    const b = e.target.closest('[data-act]');
    if (!b || b.closest('.files-crumbs')) return;
    switch (b.dataset.act) {
      case 'extract': extractSelection(); break;
      case 'test': V.showView('health'); V.health?.runTest?.(); break;
      case 'add': {
        const r = b.getBoundingClientRect();
        V.menu(r.left, r.bottom + 6, [
          { label: 'Add files…', icon: 'plus', onClick: () => addFiles(false) },
          { label: 'Add a folder…', icon: 'folder', onClick: () => addFiles(true) },
        ]);
        break;
      }
      case 'delete': deleteSelection(); break;
      case 'details': {
        const open = st.root.querySelector('.files-root').classList.toggle('insp-open');
        b.setAttribute('aria-expanded', String(open));
        break;
      }
      case 'close-insp':
        st.root.querySelector('.files-root').classList.remove('insp-open');
        st.root.querySelector('.files-details-btn')?.setAttribute('aria-expanded', 'false');
        break;
      case 'i-extract': extractSelection(); break;
      case 'i-open': {
        const n = st.sel.size === 1 ? V.S.map.get(st.sel.values().next().value) : null;
        openNode(n);
        break;
      }
      case 'i-inspect': {
        const n = st.sel.size === 1 ? V.S.map.get(st.sel.values().next().value) : null;
        if (n) V.inspect?.open('chunks', { entry: n.e ? n.e.p : n.path });
        break;
      }
      case 'extract-folder': {
        const c = st.cur;
        if (!c || c === V.S.root) V.extractFlow({});
        else V.extractFlow({ selection: [c.path], base: c.parent ? c.parent.path : '' });
        break;
      }
      case 'clear-search': clearSearch(); break;
      default: break;
    }
  }

  /* ------------------------------------------------------------------ register */
  V.views.files = { mount, show, hide, back };
  V.files = V.files || {};
  V.files.reveal = reveal;
  V.on('archive-opened', (info) => { if (st.root) onOpened(info); });
  V.on('archive-closed', onClosed);
  V.on('search', onSearch);
})();

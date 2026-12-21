/* VaultZip home: Home view, sidebar recent list, install card, compact right-click mode, V.home.boot(). */
(() => {
  'use strict';
  const V = window.V;
  const $ = (s, r = document) => r.querySelector(s);
  const $$ = (s, r = document) => Array.from(r.querySelectorAll(s));
  const esc = (s) => V.esc(s);
  const TAURI = window.__TAURI__;

  /* ------------------------------------------------------------------ helpers */
  const baseName = (p) => String(p || '').split(/[\\/]/).pop();
  const dirName = (p) => String(p || '').replace(/[\\/][^\\/]*$/, '');
  const plural = (n, one, many) => `${V.fmt.num(n)} ${n === 1 ? one : many}`;

  const FMT_KEY = { VZIP: 'archive', ZIP: 'archive', '7Z': 'program', RAR: 'doc', TAR: 'code', GZIP: 'image', XZ: 'audio', BZIP2: 'video', ZSTD: 'other' };
  function fmtVar(format) {
    const f = String(format || '').toUpperCase();
    return `var(--t-${FMT_KEY[f] || (f.startsWith('TAR') ? 'code' : 'archive')})`;
  }
  function guessFormat(name) {
    const n = String(name || '').toLowerCase();
    if (/\.(tar\.gz|tgz)$/.test(n)) return 'TAR.GZ';
    if (/\.(tar\.xz|txz)$/.test(n)) return 'TAR.XZ';
    if (/\.(tar\.bz2|tbz2)$/.test(n)) return 'TAR.BZ2';
    if (/\.(tar\.zst|tzst)$/.test(n)) return 'TAR.ZST';
    if (/\.vzip$/.test(n)) return 'VZIP';
    if (/\.7z$/.test(n)) return '7z';
    if (/\.rar$/.test(n)) return 'RAR';
    if (/\.tar$/.test(n)) return 'TAR';
    if (/\.gz$/.test(n)) return 'GZIP';
    if (/\.xz$/.test(n)) return 'XZ';
    if (/\.bz2$/.test(n)) return 'BZIP2';
    if (/\.zst$/.test(n)) return 'ZSTD';
    return 'ZIP';
  }
  const icoTile = (format, cls = '') => `<span class="hm-ico ${cls}" style="--c:${fmtVar(format)}" aria-hidden="true">${V.icon('archive')}</span>`;
  const nowSec = () => Math.floor(Date.now() / 1000);

  /* ------------------------------------------------------------------ recent archives */
  function recents() {
    try {
      if (V.recent?.list) return V.recent.list();
      return JSON.parse(localStorage.getItem('vaultzip.recent')) || [];
    } catch { return []; }
  }
  function removeRecent(path) {
    if (V.recent?.remove) { V.recent.remove(path); return; }
    try {
      localStorage.setItem('vaultzip.recent', JSON.stringify(recents().filter((r) => r.path !== path)));
      V.emit('recent-changed');
    } catch { /* storage unavailable */ }
  }

  // Missing-file detection: path_info rejects for paths that are gone.
  const missing = new Set();
  const checkedAt = new Map();
  let checking = false;
  async function checkMissing(force) {
    if (checking) return;
    checking = true;
    let changed = false;
    try {
      const t = Date.now();
      for (const r of recents()) {
        if (!force && t - (checkedAt.get(r.path) || 0) < 20000) continue;
        checkedAt.set(r.path, t);
        let gone = false;
        try { await V.call('path_info', { path: r.path }); } catch { gone = true; }
        if (gone !== missing.has(r.path)) { changed = true; if (gone) missing.add(r.path); else missing.delete(r.path); }
      }
    } finally { checking = false; }
    if (changed) { renderSidebar(); renderSide(); renderGrid(); }
  }

  function openRecent(path) {
    if (missing.has(path)) { notFound(path); return; }
    V.S.password = null;
    V.openArchive(path);
  }
  function notFound(path) {
    V.toast(`${baseName(path)} isn't there any more. It may have been moved or deleted.`, 'warning', { label: 'Remove from list', onClick: () => removeRecent(path) });
  }
  async function quickExtract(path) {
    if (missing.has(path)) { notFound(path); return; }
    V.S.password = null;
    const r = await V.runJob('Extracting', () => V.call('extract', { req: { path, here: false, password: V.S.password, overwrite: true, openAfter: false } }));
    if (r) (V.reportExtract || ((x) => V.toast(`Extracted ${V.fmt.num(x.files)} files`, 'good')))(r);
  }
  function recentMenu(e, path) {
    e.preventDefault();
    const gone = missing.has(path);
    V.menu(e.clientX, e.clientY, [
      { label: 'Open', icon: 'open', disabled: gone, onClick: () => openRecent(path) },
      { label: 'Extract', icon: 'extract', disabled: gone, onClick: () => quickExtract(path) },
      { label: 'Show in folder', icon: 'folder', disabled: gone, onClick: () => V.call('reveal', { path }) },
      'sep',
      { label: 'Remove from list', icon: 'trash', onClick: () => removeRecent(path) },
    ]);
  }

  /* ------------------------------------------------------------------ sidebar recent list */
  function renderSidebar() {
    const ul = $('#recentList');
    if (!ul) return;
    const list = recents();
    if (!list.length) { ul.innerHTML = '<li class="hm-side-empty">Archives you open show up here.</li>'; return; }
    ul.innerHTML = list.map((r) => {
      const gone = missing.has(r.path);
      const sub = gone ? 'File not found' : `${esc(r.format || guessFormat(r.name))}, ${V.fmt.bytes(r.size)}`;
      return `<li><button class="hm-row${gone ? ' missing' : ''}" data-path="${esc(r.path)}" data-tip="${esc(r.path)}">
        ${icoTile(r.format || guessFormat(r.name), 'sm')}
        <span class="hm-row-text"><span class="hm-row-name">${esc(r.name || baseName(r.path))}</span><span class="hm-row-sub">${sub}</span></span>
      </button></li>`;
    }).join('');
  }
  function mountSidebar() {
    const ul = $('#recentList');
    ul.addEventListener('click', (e) => { const b = e.target.closest('[data-path]'); if (b) openRecent(b.dataset.path); });
    ul.addEventListener('contextmenu', (e) => { const b = e.target.closest('[data-path]'); if (b) recentMenu(e, b.dataset.path); });
    renderSidebar();
  }

  /* ------------------------------------------------------------------ install card */
  let inst = null; // IntegrationStatus, or null while unknown
  let instBusy = false;
  async function refreshInstall() {
    try { inst = await V.call('integration_status'); } catch { inst = null; }
    renderInstall();
    renderShort();
  }
  // Settings used by the one-click install: every listed type, the classic menu, and the Windows 11 menu only
  // when it needs no extra Windows prompt (Settings handles the certificate step).
  function defaultSettings() {
    return {
      exts: (inst?.extensions || []).map((x) => x.ext),
      classicMenu: true,
      win11Menu: !!(inst?.win11Supported && inst?.packageReady && inst?.certTrusted),
    };
  }
  function menuLine() {
    if (inst?.win11Menu) return 'Right-click an archive and choose VaultZip.';
    if (inst?.classicMenu) return 'On Windows 11 the menu is under Show more options.';
    return 'Turn on the right-click menu in Settings.';
  }
  function renderInstall() {
    const el = $('#installCard');
    if (!el) return;
    if (!inst) { el.innerHTML = ''; return; }
    el.innerHTML = inst.installed
      ? `<div class="hm-inst">
          <span class="status good">${V.icon('check')}<span>Installed</span></span>
          <p class="hm-inst-text">${esc(menuLine())}</p>
          <div class="hm-inst-actions">
            <button class="btn small ghost" data-act="inst-default">Set as default</button>
            <button class="btn small ghost" data-act="inst-settings">Settings</button>
          </div>
        </div>`
      : `<div class="hm-inst">
          <div class="hm-inst-head"><span class="hm-inst-ico">${V.icon('install')}</span><b>Install VaultZip</b></div>
          <p class="hm-inst-text">Adds the right-click menu so you can extract or zip without opening this window.</p>
          <div class="hm-inst-actions">
            <button class="btn primary small" data-act="inst-add"${instBusy ? ' disabled' : ''}>${instBusy ? 'Installing' : 'Install'}</button>
            <button class="btn small ghost" data-act="inst-settings">Settings</button>
          </div>
        </div>`;
  }
  async function installAdd() {
    if (instBusy) return;
    instBusy = true; renderInstall(); renderShort();
    try {
      inst = await V.call('install_app', { settings: defaultSettings() });
      V.toast('VaultZip is installed. Open Settings to choose which file types it handles.', 'good', { label: 'Settings', onClick: () => V.showView('settings') });
    } catch (err) {
      V.toast(`Couldn't install VaultZip: ${String(err?.message ?? err)}. Close other VaultZip windows and try again.`, 'critical');
    }
    instBusy = false;
    await refreshInstall();
  }
  async function installDefault() {
    try { await V.call('open_default_apps'); } catch (err) { V.toast(`Couldn't open Windows settings: ${String(err?.message ?? err)}. Open Settings, then Apps, then Default apps yourself.`, 'critical'); }
  }
  function instAct(act) {
    if (act === 'inst-add') installAdd();
    else if (act === 'inst-settings') V.showView('settings');
    else if (act === 'inst-default') installDefault();
  }
  V.home.refreshInstall = refreshInstall;

  /* ------------------------------------------------------------------ mosaic */
  const colorCache = new Map();
  function typeColor(key) {
    let c = colorCache.get(key);
    if (!c) {
      c = getComputedStyle(document.documentElement).getPropertyValue(`--t-${key}`).trim() || '#6f746f';
      colorCache.set(key, c);
    }
    return c;
  }
  function topFiles(limit) {
    // Keep a bounded candidate buffer so 300,000 entries never need a full sort.
    let buf = [];
    let floor = 0;
    const cap = limit * 8;
    for (const n of V.S.map.values()) {
      if (n.dir || !(n.size > 0) || n.size <= floor) continue;
      buf.push(n);
      if (buf.length > cap) {
        buf.sort((a, b) => b.size - a.size);
        buf.length = limit;
        floor = buf[limit - 1].size;
      }
    }
    buf.sort((a, b) => b.size - a.size);
    return buf.slice(0, limit);
  }
  function buildMosaic() {
    const files = topFiles(120);
    return files.map((n) => ({ w: Math.sqrt(n.size), color: typeColor(V.types.of(n.name, false).key) }));
  }
  function idleMosaic() {
    let seed = 11;
    const rnd = () => ((seed = (seed * 16807) % 2147483647) / 2147483647);
    const keys = ['image', 'video', 'code', 'doc', 'audio', 'archive', 'program', 'other'];
    const items = [];
    for (let i = 0; i < 64; i++) items.push({ w: 1 + Math.pow(rnd(), 3) * 40, color: typeColor(keys[Math.floor(rnd() * keys.length)]) });
    items.sort((a, b) => b.w - a.w);
    return items;
  }
  function layout(items, x, y, w, h, out) {
    if (!items.length || w < 1 || h < 1) return;
    if (items.length === 1) { out.push({ x, y, w, h, it: items[0] }); return; }
    let total = 0;
    for (const it of items) total += it.w;
    let acc = 0, k = 0;
    while (k < items.length - 1 && acc + items[k].w < total / 2) { acc += items[k].w; k++; }
    if (k === 0) { acc = items[0].w; k = 1; }
    const a = items.slice(0, k), b = items.slice(k);
    const frac = total > 0 ? acc / total : 0.5;
    if (w >= h) {
      layout(a, x, y, w * frac, h, out);
      layout(b, x + w * frac, y, w * (1 - frac), h, out);
    } else {
      layout(a, x, y, w, h * frac, out);
      layout(b, x, y + h * frac, w, h * (1 - frac), out);
    }
  }
  let mosaic = null; // { items, muted }
  function paintMosaic() {
    const cv = $('#hmMosaic');
    if (!cv || !mosaic) return;
    const dpr = window.devicePixelRatio || 1;
    const w = cv.clientWidth, h = cv.clientHeight;
    if (!w || !h) return;
    cv.width = Math.round(w * dpr);
    cv.height = Math.round(h * dpr);
    const ctx = cv.getContext('2d');
    ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
    ctx.clearRect(0, 0, w, h);
    const rects = [];
    layout(mosaic.items, 0, 0, w, h, rects);
    rects.forEach((r, i) => {
      const gap = 1.5;
      const rw = r.w - gap * 2, rh = r.h - gap * 2;
      if (rw < 1 || rh < 1) return;
      ctx.globalAlpha = (mosaic.muted ? 0.2 : 0.5) + ((i * 37) % 11) / 11 * (mosaic.muted ? 0.12 : 0.25);
      ctx.fillStyle = r.it.color;
      ctx.beginPath();
      if (ctx.roundRect) ctx.roundRect(r.x + gap, r.y + gap, rw, rh, Math.min(6, rw / 2, rh / 2));
      else ctx.rect(r.x + gap, r.y + gap, rw, rh);
      ctx.fill();
    });
    ctx.globalAlpha = 1;
  }
  let ro = null;
  let paintQueued = false;
  function queuePaint() {
    if (paintQueued) return;
    paintQueued = true;
    requestAnimationFrame(() => { paintQueued = false; paintMosaic(); });
  }

  /* ------------------------------------------------------------------ home view */
  let root = null;
  let openedAt = 0;

  function renderHero() {
    const el = $('#hmHero', root);
    if (!el) return;
    const a = V.S.archive;
    let body;
    if (a) {
      const files = V.S.root;
      const unpacked = files?.size || 0;
      let saved = '<b class="num">Not recorded</b><span>Space saved</span>';
      if (V.S.packedKnown && unpacked > 0) {
        const pct = V.saving(files);
        const bytes = Math.max(0, unpacked - (files.packed || 0));
        saved = `<b class="num">${V.fmt.bytes(bytes)}</b><span>Space saved${pct != null ? `, ${V.fmt.pct(pct)}` : ''}</span>`;
      }
      const n = a.entries.length;
      body = `
        <div class="hm-hero-text">
          <span class="chip accent">${V.icon('archive')}${esc(a.format)}</span>
          <h1 class="hm-title" title="${esc(a.name)}">${esc(a.name)}</h1>
          <p class="hm-meta">${esc(a.format)}, ${plural(n, 'entry', 'entries')}, Opened <span id="hmAgo">${esc(V.fmt.ago(openedAt))}</span></p>
        </div>
        <div class="hm-stats">
          <div class="hm-stat"><b class="num">${V.fmt.bytes(unpacked)}</b><span>Unpacked size</span></div>
          <div class="hm-stat"><b class="num">${V.fmt.bytes(a.file_size)}</b><span>Archive size</span></div>
          <div class="hm-stat">${saved}</div>
        </div>
        <div class="hm-actions">
          <button class="btn primary big" data-act="extract-all">${V.icon('extract')}Extract all</button>
          <button class="btn big" data-act="browse">${V.icon('files')}Browse files</button>
          <button class="btn big ghost" data-act="close-archive">Close archive</button>
        </div>`;
    } else {
      body = `
        <div class="hm-hero-text">
          <h1 class="hm-title idle">Open an archive or drop one anywhere</h1>
          <p class="hm-meta">VaultZip packs and unpacks on every core of your CPU. It opens .vzip, zip, 7z, rar, tar, gz, xz, bz2 and zst.</p>
        </div>
        <div class="hm-actions">
          <button class="btn primary big" data-act="open-pick">${V.icon('open')}Open archive</button>
          <button class="btn big" data-act="create">${V.icon('create')}Create archive</button>
        </div>`;
    }
    el.innerHTML = `<canvas class="hm-mosaic" id="hmMosaic" aria-hidden="true"></canvas><div class="hm-scrim"></div><div class="hm-hero-body">${body}</div>`;
    mosaic = a ? { items: buildMosaic(), muted: false } : { items: idleMosaic(), muted: true };
    if (a && !mosaic.items.length) mosaic = { items: idleMosaic(), muted: true };
    ro?.disconnect();
    ro = new ResizeObserver(queuePaint);
    ro.observe(el);
    queuePaint();
  }

  function recTile(r) {
    const gone = missing.has(r.path);
    const fmt = r.format || guessFormat(r.name);
    return `<div class="hm-tile${gone ? ' missing' : ''}">
      <button class="hm-tile-main" data-act="open" data-path="${esc(r.path)}" data-tip="${esc(r.path)}">
        ${icoTile(fmt)}
        <span class="hm-tile-text">
          <span class="hm-tile-name">${esc(r.name || baseName(r.path))}</span>
          <span class="hm-tile-sub">${gone ? 'File not found' : `Opened ${esc(V.fmt.ago(r.at))}`}</span>
          <span class="hm-tile-sub faint">${esc(fmt)}, ${V.fmt.bytes(r.size)}</span>
        </span>
      </button>
      ${gone
        ? `<button class="icon-btn" data-act="remove" data-path="${esc(r.path)}" aria-label="Remove ${esc(r.name || baseName(r.path))} from the list" data-tip="Remove from list">${V.icon('trash')}</button>`
        : `<button class="icon-btn" data-act="extract" data-path="${esc(r.path)}" aria-label="Extract ${esc(r.name || baseName(r.path))}" data-tip="Extract">${V.icon('extract')}</button>`}
    </div>`;
  }
  function renderSide() {
    const el = $('#hmSide', root);
    if (!el) return;
    const list = recents();
    const tiles = list.slice(0, 2).map(recTile).join('');
    const empty = list.length ? '' : `<div class="hm-tile static"><span class="hm-ico" style="--c:var(--t-other)" aria-hidden="true">${V.icon('archive')}</span><span class="hm-tile-text"><span class="hm-tile-name">Nothing opened yet</span><span class="hm-tile-sub">Archives you open show up here.</span></span></div>`;
    el.innerHTML = `${tiles}${empty}
      <button class="hm-tile hm-tile-link" data-act="jump-recent">
        <span class="hm-ico" style="--c:var(--t-folder)" aria-hidden="true">${V.icon('folderOpen')}</span>
        <span class="hm-tile-text"><span class="hm-tile-name">Recently opened</span><span class="hm-tile-sub">${list.length ? plural(list.length, 'archive', 'archives') : 'No archives yet'}</span></span>
        <span class="hm-chev" aria-hidden="true">${V.icon('chevron')}</span>
      </button>`;
  }

  function recCard(r) {
    const gone = missing.has(r.path);
    const fmt = r.format || guessFormat(r.name);
    return `<article class="hm-card${gone ? ' missing' : ''}" data-path="${esc(r.path)}">
      <div class="hm-card-top">
        ${icoTile(fmt)}
        <div class="hm-card-text">
          <b class="hm-card-name" title="${esc(r.path)}">${esc(r.name || baseName(r.path))}</b>
          <span class="hm-card-sub">${esc(fmt)}, ${V.fmt.bytes(r.size)}</span>
          ${gone
            ? `<span class="status warning">${V.icon('warn')}<span>File not found</span></span>`
            : `<span class="hm-card-sub faint">Opened ${esc(V.fmt.ago(r.at))}</span>`}
        </div>
      </div>
      <div class="hm-card-actions">
        ${gone
          ? `<button class="btn small" data-act="remove" data-path="${esc(r.path)}">Remove from list</button>`
          : `<button class="btn small primary" data-act="open" data-path="${esc(r.path)}">Open</button>
             <button class="btn small ghost" data-act="extract" data-path="${esc(r.path)}">Extract</button>
             <button class="icon-btn" data-act="reveal" data-path="${esc(r.path)}" aria-label="Show ${esc(r.name || baseName(r.path))} in folder" data-tip="Show in folder">${V.icon('folder')}</button>`}
      </div>
    </article>`;
  }
  function renderGrid() {
    const el = $('#hmGrid', root);
    if (!el) return;
    const rest = recents().slice(2);
    el.hidden = !rest.length;
    if (!rest.length) { el.innerHTML = ''; return; }
    el.innerHTML = `<h2 class="section-title">Earlier archives</h2><div class="hm-cards">${rest.map(recCard).join('')}</div>`;
  }

  function renderShort() {
    const el = $('#hmShort', root);
    if (!el) return;
    const a = V.S.archive;
    let explorer;
    if (inst?.installed) {
      explorer = `<span class="status good">${V.icon('check')}<span>In File Explorer</span></span>
        <p>${esc(menuLine())}</p>
        <button class="btn" data-act="inst-default">Set as default</button>`;
    } else {
      explorer = `<p>Right-click any archive in File Explorer to unpack it in one step, without opening this window.</p>
        <button class="btn primary" data-act="inst-add"${instBusy || !inst ? ' disabled' : ''}>Install VaultZip</button>`;
    }
    el.innerHTML = `
      <article class="hm-short">
        <span class="hm-short-ico">${V.icon('install')}</span>
        <h3>Use VaultZip from File Explorer</h3>
        ${explorer}
      </article>
      <article class="hm-short">
        <span class="hm-short-ico">${V.icon('shield')}</span>
        <h3>Check an archive for damage</h3>
        <p>${a ? `Test every file in ${esc(a.name)} against its checksum.` : 'Test every file against its checksum before you rely on a backup.'}</p>
        <button class="btn" data-act="health">${a ? 'Check this archive' : 'Choose an archive'}</button>
      </article>
      <article class="hm-short">
        <span class="hm-short-ico">${V.icon('create')}</span>
        <h3>Make a .vzip</h3>
        <p>Add files and folders and get an archive packed on every core, with optional strong encryption.</p>
        <button class="btn" data-act="create">Create archive</button>
      </article>`;
  }

  async function openAndCheck() {
    const p = await V.call('pick_archive');
    if (p) { V.S.password = null; await V.openArchive(p, { view: 'health' }); }
  }
  function jumpRecent() {
    const panel = $('.side-recent');
    const target = panel && panel.offsetParent ? panel : $('#hmGrid', root)?.hidden === false ? $('#hmGrid', root) : null;
    if (!target) return;
    target.scrollIntoView({ block: 'nearest', behavior: 'smooth' });
    target.classList.remove('hm-flash');
    void target.offsetWidth;
    target.classList.add('hm-flash');
    setTimeout(() => target.classList.remove('hm-flash'), 1200);
  }

  function onClick(e) {
    const b = e.target.closest('[data-act]');
    if (!b || !root.contains(b)) return;
    const act = b.dataset.act, path = b.dataset.path;
    switch (act) {
      case 'open-pick': V.pickAndOpen(); break;
      case 'create': V.showView('create'); break;
      case 'extract-all': V.extractFlow(); break;
      case 'browse': V.showView('files'); break;
      case 'close-archive': V.closeArchive?.(); break;
      case 'open': openRecent(path); break;
      case 'extract': quickExtract(path); break;
      case 'reveal': if (missing.has(path)) notFound(path); else V.call('reveal', { path }); break;
      case 'remove': removeRecent(path); break;
      case 'jump-recent': jumpRecent(); break;
      case 'health':
        if (V.S.archive) { V.showView('health'); V.health?.runTest?.(); } else openAndCheck();
        break;
      default: instAct(act);
    }
  }

  function renderAll() {
    renderHero();
    renderSide();
    renderGrid();
    renderShort();
  }

  function mount(section) {
    root = section;
    section.innerHTML = `
      <div class="hm-page">
        <div class="hm-top">
          <section class="hm-hero" id="hmHero" aria-label="Current archive"></section>
          <div class="hm-side" id="hmSide"></div>
        </div>
        <section id="hmGrid" hidden></section>
        <section aria-label="Shortcuts">
          <h2 class="section-title">Shortcuts</h2>
          <div class="hm-shorts" id="hmShort"></div>
        </section>
        <section class="hm-keys" aria-label="Keyboard shortcuts">
          <span><kbd>Ctrl</kbd> <kbd>O</kbd> Open an archive</span>
          <span><kbd>Ctrl</kbd> <kbd>N</kbd> Create an archive</span>
          <span><kbd>Ctrl</kbd> <kbd>E</kbd> Extract all</span>
          <span><kbd>Ctrl</kbd> <kbd>F</kbd> Search files</span>
          <span><kbd>Alt</kbd> <kbd>Left</kbd> Go back</span>
        </section>
      </div>`;
    section.addEventListener('click', onClick);
    section.addEventListener('contextmenu', (e) => {
      const el = e.target.closest('[data-path]');
      if (el && section.contains(el)) recentMenu(e, el.dataset.path);
    });
    $('#installCard')?.addEventListener('click', (e) => {
      const b = e.target.closest('[data-act]');
      if (b) instAct(b.dataset.act);
    });
    mountSidebar();
    renderAll();
    refreshInstall();
    checkMissing(true);

    V.on('archive-opened', () => { openedAt = nowSec(); renderHero(); renderShort(); });
    V.on('archive-closed', () => { renderHero(); renderShort(); });
    V.on('recent-changed', () => { renderSidebar(); renderSide(); renderGrid(); checkMissing(false); });
    window.addEventListener('focus', () => { if (!document.body.classList.contains('compact')) { checkMissing(false); refreshInstall(); } });
  }

  function show() {
    if (!root) return;
    const ago = $('#hmAgo', root);
    if (ago) ago.textContent = V.fmt.ago(openedAt);
    renderSide();
    renderGrid();
    checkMissing(false);
    queuePaint();
  }
  V.views.home = { mount, show, hide() {} };

  /* ------------------------------------------------------------------ compact mode */
  const CLOSE_GLYPH = '<svg viewBox="0 0 10 10" width="10" height="10" fill="none" stroke="currentColor" stroke-width="1" aria-hidden="true"><path d="M.5.5l9 9M9.5.5l-9 9"/></svg>';
  let autoTimer = 0;
  let cpActive = null; // { cancelled }
  const clearAuto = () => { clearTimeout(autoTimer); autoTimer = 0; };

  function closeWindow() {
    const w = TAURI?.window?.getCurrentWindow?.();
    if (w) w.close(); else window.close();
  }
  async function leaveCompact() {
    clearAuto();
    document.body.classList.remove('compact');
    const c = $('#compact');
    if (c) c.innerHTML = '';
    const T = TAURI?.window;
    const w = T?.getCurrentWindow?.();
    try {
      await w?.setResizable(true);
      await w?.setSize(new T.LogicalSize(1320, 820));
      await w?.center();
    } catch (err) { console.error(err); }
    V.showView('home');
  }

  // o: { icon, color, title, sub, status:{kind,icon,text}, progress:bool, actions:[{label, kind, onClick}], auto:bool }
  function cpView(o) {
    clearAuto();
    const el = $('#compact');
    if (!el) return;
    const status = o.status ? `<div class="status ${o.status.kind} hm-cp-status">${V.icon(o.status.icon)}<span>${esc(o.status.text)}</span></div>` : '';
    el.innerHTML = `
      <div class="hm-cp" role="group" aria-label="${esc(o.title)}">
        <div class="hm-cp-bar" data-tauri-drag-region>
          <span class="hm-cp-brand" data-tauri-drag-region><img src="icon.png" alt="" data-tauri-drag-region><span data-tauri-drag-region>VaultZip</span></span>
          <button class="win-btn close hm-cp-x" data-cp="close" aria-label="Close">${CLOSE_GLYPH}</button>
        </div>
        <div class="hm-cp-body">
          <span class="hm-ico lg" style="--c:${o.color || 'var(--t-archive)'}" aria-hidden="true">${V.icon(o.icon || 'archive')}</span>
          <div class="hm-cp-main">
            <h1 class="hm-cp-title" title="${esc(o.title)}">${esc(o.title)}</h1>
            ${status}
            ${o.sub ? `<p class="hm-cp-sub">${esc(o.sub)}</p>` : ''}
            ${o.progress ? '<div class="progress hm-cp-prog"><i id="hmCpFill"></i></div><div class="hm-cp-line num"><span id="hmCpDetail">Preparing</span><span id="hmCpFiles"></span></div>' : ''}
          </div>
        </div>
        <div class="hm-cp-actions">${(o.actions || []).map((a, i) => `<button class="btn ${a.kind || ''}" data-i="${i}">${esc(a.label)}</button>`).join('')}</div>
      </div>`;
    $('[data-cp="close"]', el).addEventListener('click', () => {
      if (cpActive && !cpActive.finished) { cpActive.cancelled = true; V.call('cancel_job').catch(() => {}); }
      closeWindow();
    });
    for (const b of $$('[data-i]', el)) b.addEventListener('click', () => o.actions[Number(b.dataset.i)].onClick());
    const first = $('.hm-cp-actions .btn.primary, .hm-cp-actions .btn', el);
    first?.focus();
    if (o.auto) {
      const card = $('.hm-cp', el);
      const arm = () => { clearAuto(); autoTimer = setTimeout(closeWindow, 5000); };
      card.addEventListener('mouseenter', clearAuto);
      card.addEventListener('mouseleave', arm);
      arm();
    }
  }
  function cpProgress(p) {
    const fill = $('#hmCpFill');
    if (!fill || !p) return;
    const pct = p.total > 0 ? Math.min(1, p.done / p.total) : 0;
    fill.style.width = `${(pct * 100).toFixed(1)}%`;
    const secs = Math.max(0.001, (p.elapsedMs || 0) / 1000);
    const speed = p.done / secs;
    const detail = $('#hmCpDetail');
    if (p.total > 0) detail.textContent = `${V.fmt.bytes(p.done)} of ${V.fmt.bytes(p.total)}, ${V.fmt.bytes(speed)}/s`;
    else detail.textContent = 'Preparing';
    const files = $('#hmCpFiles');
    if (p.filesTotal) files.textContent = `${V.fmt.num(p.filesDone)} of ${V.fmt.num(p.filesTotal)} files`;
  }

  // Resolve (instead of reject) real errors so the card can show them; passwords and cancel still flow to V.runJob.
  const guard = (fn) => async () => {
    try { return await fn(); } catch (err) {
      const m = String(err?.message ?? err);
      if (m === 'PASSWORD_NEEDED' || m === 'WRONG_PASSWORD' || m === 'Cancelled') throw err;
      return { __error: m };
    }
  };
  const cancelButton = () => ({
    label: 'Cancel', kind: 'ghost',
    onClick: () => { if (cpActive) cpActive.cancelled = true; V.call('cancel_job').catch(() => {}); },
  });
  const closeButton = (label = 'Close') => ({ label, kind: '', onClick: closeWindow });

  function cpStopped(title, color) {
    cpActive.finished = true;
    cpView({ icon: 'archive', color, title, status: { kind: 'warning', icon: 'warn', text: 'Stopped' }, sub: 'Files already written are kept.', actions: [{ ...closeButton(), kind: 'primary' }] });
  }
  function cpFailed(title, color, msg) {
    cpActive.finished = true;
    cpView({ icon: 'archive', color, title, status: { kind: 'critical', icon: 'danger', text: 'Something went wrong' }, sub: msg, actions: [{ ...closeButton(), kind: 'primary' }] });
  }

  async function cpExtract(paths, here) {
    const color = fmtVar(guessFormat(baseName(paths[0])));
    let files = 0, ms = 0, bytes = 0, output = '', problems = [];
    cpActive.paths = paths;
    cpActive.cancelled = false; cpActive.finished = false;
    let n0 = 0; // archives finished in this window
    // The list can grow while we work (more right-clicks batched into this window).
    for (let i = 0; i < paths.length; i++) {
      const path = paths[i];
      const total = () => paths.length;
      const title = total() === 1 ? `Extracting ${baseName(path)}` : `Extracting ${baseName(path)} (${i + 1} of ${total()})`;
      cpView({ icon: 'extract', color, title, sub: dirName(path), progress: true, actions: [cancelButton()] });
      V.S.password = null;
      const r = await V.runJob('Extracting', guard(() => V.call('extract', { req: { path, here, password: V.S.password, overwrite: true, openAfter: false } })), { quietProgress: true });
      if (cpActive.cancelled || !r) { cpStopped(paths.length === 1 ? `Extracting ${baseName(path)}` : 'Extracting archives', color); return; }
      if (r.__error) { cpFailed(`Couldn't extract ${baseName(path)}`, color, `${r.__error}. Check that the file is a complete archive and that the destination has free space, then try again.`); return; }
      files += r.files || 0; ms += r.ms || 0; bytes += r.bytes || 0; output = r.output || output; n0++;
      for (const er of r.errors || []) problems.push(er);
    }
    cpActive.finished = true;
    const title = n0 === 1 ? baseName(paths[0]) : `${n0} archives`;
    const openFolder = { label: 'Open folder', kind: 'primary', onClick: () => { if (output) V.call('reveal', { path: output }); closeWindow(); } };
    if (problems.length) {
      cpView({
        icon: 'extract', color, title,
        status: { kind: 'warning', icon: 'warn', text: `${plural(problems.length, 'file', 'files')} couldn't be written` },
        sub: `${baseName(problems[0].path)}: ${problems[0].error}`,
        actions: [openFolder, closeButton()],
      });
      return;
    }
    cpView({
      icon: 'extract', color, title,
      status: { kind: 'good', icon: 'check', text: `Done in ${V.fmt.dur(ms)}` },
      sub: `${plural(files, 'file', 'files')}, ${V.fmt.bytes(bytes)}`,
      actions: [openFolder, closeButton()], auto: true,
    });
  }

  /* ---- compress to .vzip (compact window and full-window launches) */
  async function pathExists(p) {
    try { await V.call('path_info', { path: p }); return true; } catch { return false; }
  }
  const stripExt = (n) => { const i = n.lastIndexOf('.'); return i > 0 ? n.slice(0, i) : n; };
  // <first item's name>.vzip, or <parent folder name>.vzip for several items, next to the first item.
  async function vzipOutputFor(paths) {
    const first = paths[0];
    const dir = dirName(first);
    let base;
    if (paths.length === 1) {
      let isDir = true;
      try { isDir = !!(await V.call('path_info', { path: first }))?.[0]; } catch { /* keep the whole name */ }
      base = isDir ? baseName(first) : stripExt(baseName(first));
    } else {
      base = baseName(dir);
    }
    if (!base || /^[a-zA-Z]:$/.test(base)) base = 'Archive';
    const join = (n) => (/[\\/]$/.test(dir) ? dir + n : `${dir}\\${n}`);
    let out = join(`${base}.vzip`);
    for (let n = 2; n < 500 && (await pathExists(out)); n++) out = join(`${base} (${n}).vzip`);
    return out;
  }
  function vzipRequest(paths, output) {
    return { sources: paths, output, format: 'vzip', level: 'normal' };
  }
  async function cpCompress(paths) {
    const color = fmtVar('VZIP');
    cpActive.paths = paths;
    let made = 0, ms = 0, bytesIn = 0, bytesOut = 0, output = '';
    // Items that arrive while a job runs become a follow-on archive after it.
    let batch = paths.slice();
    cpActive.pending = [];
    while (batch.length) {
      let out;
      try { out = await vzipOutputFor(batch); } catch (err) { cpFailed("Couldn't start", color, `${String(err?.message ?? err)}. Try again.`); return; }
      const label = baseName(out);
      cpView({ icon: 'archive', color, title: `Creating ${label}`, sub: plural(batch.length, 'item', 'items'), progress: true, actions: [cancelButton()] });
      const r = await V.runJob('Creating', guard(() => V.call('create_archive', { req: vzipRequest(batch, out) })), { quietProgress: true });
      if (cpActive.cancelled || !r) { cpStopped(`Creating ${label}`, color); return; }
      if (r.__error) { cpFailed(`Couldn't create ${label}`, color, `${r.__error}. Check that the folder is writable and the files aren't open in another app, then try again.`); return; }
      made++; ms += r.ms || 0; bytesIn += r.bytes || 0; bytesOut += r.bytes_out || 0; output = r.output || out;
      if (r.errors?.length) {
        cpActive.finished = true;
        cpView({
          icon: 'archive', color, title: baseName(output),
          status: { kind: 'warning', icon: 'warn', text: `${plural(r.errors.length, 'item', 'items')} couldn't be added` },
          sub: `${baseName(r.errors[0].path)}: ${r.errors[0].error}`,
          actions: [{ label: 'Show in folder', kind: 'primary', onClick: () => { V.call('reveal', { path: output }); closeWindow(); } }, closeButton()],
        });
        return;
      }
      batch = cpActive.pending.splice(0);
    }
    cpActive.finished = true;
    const smaller = bytesIn > 0 && bytesOut > 0 && bytesOut < bytesIn ? `, ${V.fmt.pct(1 - bytesOut / bytesIn)} smaller` : '';
    cpView({
      icon: 'archive', color, title: made === 1 ? baseName(output) : `${made} archives`,
      status: { kind: 'good', icon: 'check', text: `Created in ${V.fmt.dur(ms)}` },
      sub: `${V.fmt.bytes(bytesIn)} packed into ${V.fmt.bytes(bytesOut)}${smaller}`,
      actions: [{ label: 'Show in folder', kind: 'primary', onClick: () => { V.call('reveal', { path: output }); closeWindow(); } }, closeButton()], auto: true,
    });
  }

  async function cpTest(paths) {
    const path = paths[0];
    const color = fmtVar(guessFormat(baseName(path)));
    const title = `Testing ${baseName(path)}`;
    cpView({ icon: 'test', color, title, sub: dirName(path), progress: true, actions: [cancelButton()] });
    V.S.password = null;
    const r = await V.runJob('Testing', guard(() => V.call('test_archive', { path, password: V.S.password })), { quietProgress: true });
    if (cpActive.cancelled || !r) { cpStopped(title, color); return; }
    if (r.__error) { cpFailed(`Couldn't test ${baseName(path)}`, color, `${r.__error}. Check that the file is a complete archive, then try again.`); return; }
    cpActive.finished = true;
    const bad = r.errors?.length || 0;
    if (bad) {
      cpView({
        icon: 'test', color, title: baseName(path),
        status: { kind: 'critical', icon: 'danger', text: plural(bad, 'damaged file', 'damaged files') },
        sub: `${baseName(r.errors[0].path)}: ${r.errors[0].error}`,
        actions: [
          { label: 'Open in VaultZip', kind: 'primary', onClick: async () => { await leaveCompact(); V.openArchive(path, { view: 'health' }); } },
          closeButton(),
        ],
      });
      return;
    }
    cpView({
      icon: 'test', color, title: baseName(path),
      status: { kind: 'good', icon: 'check', text: r.files ? `No damage found in ${plural(r.files, 'file', 'files')}` : 'No damage found' },
      sub: `Checked in ${V.fmt.dur(r.ms)}`,
      actions: [{ ...closeButton(), kind: 'primary' }], auto: true,
    });
  }

  async function cpUninstall() {
    let dir = '';
    try { dir = (await V.call('integration_status'))?.installDir || ''; } catch { /* unknown folder */ }
    const color = 'var(--t-program)';
    cpView({
      icon: 'trash', color, title: 'Remove VaultZip from this PC?',
      sub: 'This removes the File Explorer menu and the VaultZip app. Your archives and extracted files stay where they are.',
      actions: [
        { label: 'Remove', kind: 'danger', onClick: run },
        { ...closeButton('Cancel'), kind: 'ghost' },
      ],
    });
    async function run() {
      cpView({ icon: 'trash', color, title: 'Removing VaultZip', sub: dir, progress: false, actions: [] });
      try {
        await V.call('uninstall_app');
      } catch (err) {
        cpFailed('Couldn\u2019t remove VaultZip', color, `${String(err?.message ?? err)}. Close any open VaultZip windows and try again.`);
        return;
      }
      cpActive.finished = true;
      cpView({
        icon: 'trash', color, title: 'VaultZip was removed',
        status: { kind: 'good', icon: 'check', text: 'Done' },
        sub: dir ? `${dir}\nYou can delete this folder now.` : 'You can delete the VaultZip folder now.',
        actions: [
          ...(dir ? [{ label: 'Open folder', kind: 'primary', onClick: () => V.call('reveal', { path: dir }) }] : []),
          closeButton(),
        ],
      });
    }
  }

  const COMPACT_MODES = ['extract-to-folder', 'extract-here', 'test', 'compress-vzip', 'uninstall'];
  const ALIAS = { extract: 'extract-to-folder', add: 'compress-dialog' };
  const canon = (m) => ALIAS[m] || m || 'none';

  function startCompact(mode, paths) {
    document.body.classList.add('compact');
    cpActive = { cancelled: false, finished: false, mode, paths, pending: [] };
    if (!compactWired) {
      compactWired = true;
      V.on('job-progress', cpProgress);
      document.addEventListener('keydown', (e) => { if (e.key === 'Escape' && cpActive?.finished) closeWindow(); });
    }
    if (mode === 'extract-to-folder') return cpExtract(paths, false);
    if (mode === 'extract-here') return cpExtract(paths, true);
    if (mode === 'test') return cpTest(paths);
    if (mode === 'compress-vzip') return cpCompress(paths);
    if (mode === 'uninstall') return cpUninstall();
    return null;
  }
  let compactWired = false;

  /* ------------------------------------------------------------------ full-window launches */
  async function fullWindowArchive(path, view = 'files') {
    V.S.password = null;
    return V.openArchive(path, { view });
  }
  async function fullRunExtract(paths, here) {
    for (const path of paths) {
      V.S.password = null;
      const r = await V.runJob('Extracting', () => V.call('extract', { req: { path, here, password: V.S.password, overwrite: true, openAfter: false } }));
      if (r) (V.reportExtract || ((x) => V.toast(`Extracted ${V.fmt.num(x.files)} files`, 'good')))(r);
    }
  }
  async function fullRunCompress(paths) {
    const out = await vzipOutputFor(paths);
    const r = await V.runJob('Creating', () => V.call('create_archive', { req: vzipRequest(paths, out) }));
    if (!r) return;
    const target = r.output || out;
    const errs = r.errors?.length || 0;
    const msg = errs
      ? `Created ${baseName(target)}, but ${plural(errs, 'item', 'items')} couldn't be added.`
      : `Created ${baseName(target)}: ${plural(r.files, 'file', 'files')}, ${V.fmt.bytes(r.bytes_out)}`;
    V.toast(msg, errs ? 'warning' : 'good', { label: 'Show in folder', onClick: () => V.call('reveal', { path: target }) });
  }
  // Handles every mode in the full window (also used for a `launch` event that doesn't fit a compact job).
  async function runFull(mode, paths) {
    const first = paths[0];
    switch (mode) {
      case 'open': if (first) await fullWindowArchive(first); break;
      case 'extract-dialog':
        if (first && (await fullWindowArchive(first))) V.extractFlow();
        break;
      case 'inspect':
        if (first && (await fullWindowArchive(first))) {
          if (V.inspect?.open) V.inspect.open('map');
          else V.toast("The inspector isn't available in this build.", 'warning');
        }
        break;
      case 'test':
        if (first && (await fullWindowArchive(first, 'health'))) V.health?.runTest?.();
        break;
      case 'extract-to-folder': await fullRunExtract(paths, false); break;
      case 'extract-here': await fullRunExtract(paths, true); break;
      case 'compress-vzip': if (paths.length) await fullRunCompress(paths); break;
      case 'compress-dialog':
        if (paths.length && V.create?.addSources) V.create.addSources(paths); else V.showView('create');
        break;
      default: break;
    }
  }

  async function handleLaunch(la, fromEvent) {
    const mode = canon(la?.mode);
    const paths = Array.isArray(la?.paths) ? la.paths.filter(Boolean) : [];
    if (mode === 'none') return;
    const compactNow = document.body.classList.contains('compact');
    if (fromEvent && compactNow && cpActive && mode === cpActive.mode && mode !== 'uninstall') {
      // Same compact job: add to its queue.
      if (cpActive.finished) { Promise.resolve(startCompact(mode, paths)).catch(cpCrash); return; }
      if (mode === 'compress-vzip') cpActive.pending.push(...paths);
      else cpActive.paths.push(...paths.filter((p) => !cpActive.paths.includes(p)));
      return;
    }
    if (COMPACT_MODES.includes(mode) && !fromEvent) {
      if (mode !== 'uninstall' && !paths.length) return;
      // Never await the job itself: core shows the window as soon as boot returns.
      Promise.resolve(startCompact(mode, paths)).catch(cpCrash);
      return;
    }
    // Everything else runs in the full window.
    if (compactNow || (mode === 'compress-dialog' && !fromEvent)) await leaveCompact();
    if (mode === 'uninstall') { V.showView('settings'); return; }
    await runFull(mode, paths);
  }
  function cpCrash(err) {
    console.error(err);
    if (cpActive) cpFailed('Something went wrong', 'var(--t-archive)', `${String(err?.message ?? err)}. Close this window and try again.`);
  }

  /* ------------------------------------------------------------------ boot */
  V.home.boot = async () => {
    V.on('launch', (p) => { handleLaunch(p, true).catch((e) => console.error(e)); });
    let la = null;
    try { la = await V.call('launch_args'); } catch (err) { console.error(err); }
    // Design preview in a normal browser: ?launch=compress-vzip or ?compact=extract
    if (!TAURI && !(la && la.mode && la.mode !== 'none')) {
      const q = new URLSearchParams(location.search);
      const m = q.get('launch') || q.get('compact');
      if (m) la = { mode: m, paths: ['C:\\Users\\me\\Downloads\\holiday-photos.zip'] };
    }
    await handleLaunch(la, false);
  };
})();

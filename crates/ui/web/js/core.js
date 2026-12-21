/* VaultZip core: the window.V namespace, app shell, shared overlays and flows. See CONTRACT.md. */
(() => {
  'use strict';
  const TAURI = window.__TAURI__;
  const $ = (s, r = document) => r.querySelector(s);
  const $$ = (s, r = document) => Array.from(r.querySelectorAll(s));

  const V = (window.V = {
    S: { archive: null, root: null, map: new Map(), packedKnown: false, password: null, view: 'home' },
    views: {},
    files: {}, create: {}, xray: {}, health: {}, home: {},
  });

  /* ------------------------------------------------------------------ events */
  const handlers = new Map();
  V.on = (evt, fn) => { (handlers.get(evt) || handlers.set(evt, []).get(evt)).push(fn); };
  V.emit = (evt, data) => {
    for (const fn of handlers.get(evt) || []) {
      try { fn(data); } catch (e) { console.error(`[${evt}]`, e); }
    }
  };

  /* ------------------------------------------------------------------ formatting */
  const nf = new Intl.NumberFormat();
  const units = ['bytes', 'KB', 'MB', 'GB', 'TB', 'PB'];
  V.fmt = {
    num: (n) => nf.format(Math.round(n || 0)),
    bytes(n) {
      n = Number(n) || 0;
      if (n < 1024) return n === 1 ? '1 byte' : `${nf.format(n)} bytes`;
      let i = 0;
      while (n >= 1024 && i < units.length - 1) { n /= 1024; i++; }
      return `${n >= 100 ? n.toFixed(0) : n >= 10 ? n.toFixed(1) : n.toFixed(2)} ${units[i]}`;
    },
    pct(x) {
      if (x == null || !isFinite(x)) return '—';
      const p = x * 100;
      if (p > 0 && p < 1) return '<1%';
      if (p < 100 && p > 99) return '>99%';
      return `${Math.round(p)}%`;
    },
    date(t) {
      if (t == null) return '—';
      return new Date(t * 1000).toLocaleString(undefined, { year: 'numeric', month: 'short', day: 'numeric', hour: '2-digit', minute: '2-digit' });
    },
    ago(t) {
      if (t == null) return '';
      const s = Date.now() / 1000 - t;
      const abs = Math.abs(s);
      const fut = s < 0;
      const steps = [[60, 'second'], [3600, 'minute'], [86400, 'hour'], [2592000, 'day'], [31536000, 'month'], [Infinity, 'year']];
      const div = [1, 60, 3600, 86400, 2592000, 31536000];
      if (abs < 45) return fut ? 'in a moment' : 'just now';
      for (let i = 0; i < steps.length; i++) {
        if (abs < steps[i][0]) {
          const v = Math.max(1, Math.round(abs / div[i]));
          const unit = steps[i][1] + (v === 1 ? '' : 's');
          return fut ? `in ${v} ${unit}` : `${v} ${unit} ago`;
        }
      }
      return '';
    },
    dur(ms) {
      ms = Number(ms) || 0;
      if (ms < 1000) return `${Math.max(1, Math.round(ms))} ms`;
      const s = ms / 1000;
      if (s < 60) return `${s < 10 ? s.toFixed(1) : Math.round(s)} s`;
      const m = Math.floor(s / 60);
      if (m < 60) return `${m} min ${Math.round(s % 60)} s`;
      return `${Math.floor(m / 60)} h ${m % 60} min`;
    },
  };
  const escMap = { '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' };
  V.esc = (s) => String(s ?? '').replace(/[&<>"']/g, (c) => escMap[c]);

  /* ------------------------------------------------------------------ icons */
  const P = (d) => `<path d="${d}"/>`;
  const ICONS = {
    home: P('M2.5 7.2 8 2.8l5.5 4.4V13a.6.6 0 0 1-.6.6H9.6V9.8H6.4v3.8H3.1a.6.6 0 0 1-.6-.6Z'),
    files: P('M2.5 4.2c0-.6.4-1 1-1h3l1.3 1.4h4.7c.6 0 1 .4 1 1v6.9c0 .6-.4 1-1 1h-9c-.6 0-1-.4-1-1Z') + P('M2.5 6.8h11'),
    xray: '<rect x="2.5" y="2.5" width="11" height="11" rx="1.5"/>' + P('M8 2.5v11M2.5 8.6H8M8 6h5.5M10.8 6v7.5'),
    shield: P('M8 1.9 13 3.8v3.7c0 3-2.1 5.4-5 6.6-2.9-1.2-5-3.6-5-6.6V3.8Z') + P('m5.8 8 1.5 1.5 3-3.1'),
    create: '<rect x="3" y="2" width="10" height="12" rx="1.4"/>' + P('M8 5.2v5.6M5.2 8h5.6'),
    folder: P('M1.8 4.3c0-.6.5-1.1 1.1-1.1h3.3l1.4 1.5h5.5c.6 0 1.1.5 1.1 1.1v6.6c0 .6-.5 1.1-1.1 1.1H2.9c-.6 0-1.1-.5-1.1-1.1Z'),
    folderOpen: P('M1.8 12.4V4.3c0-.6.5-1.1 1.1-1.1h3.3l1.4 1.5h4.9c.6 0 1.1.5 1.1 1.1v1.3') + P('M1.8 12.4 3.6 7.4c.1-.4.5-.6.9-.6h9.3c.5 0 .8.5.7.9l-1.6 4.8c-.1.4-.5.6-.9.6H2.6'),
    file: P('M4 1.8h5.2L12.5 5v8.6c0 .3-.3.6-.6.6H4c-.3 0-.6-.3-.6-.6V2.4c0-.3.3-.6.6-.6Z') + P('M9 1.8V5h3.5'),
    image: '<rect x="2" y="2.5" width="12" height="11" rx="1.5"/><circle cx="5.6" cy="6" r="1.2"/>' + P('m2.5 12 3.6-3.4 2.4 2.2 2.2-2 3.3 3'),
    video: '<rect x="1.8" y="3.5" width="9" height="9" rx="1.4"/>' + P('m10.8 7 3.4-2v6l-3.4-2'),
    code: P('M5.6 4.4 2 8l3.6 3.6M10.4 4.4 14 8l-3.6 3.6M9 3 7 13'),
    doc: P('M4 1.8h5.2L12.5 5v8.6c0 .3-.3.6-.6.6H4c-.3 0-.6-.3-.6-.6V2.4c0-.3.3-.6.6-.6Z') + P('M5.6 8h4.8M5.6 10.4h4.8M5.6 5.6h2'),
    audio: P('M6 12.2V3.4l7-1.4v8.6') + '<circle cx="4.4" cy="12.2" r="1.7"/><circle cx="11.4" cy="10.6" r="1.7"/>',
    archive: '<rect x="2.2" y="2.2" width="11.6" height="11.6" rx="1.5"/>' + P('M8 2.2v2M8 5.2v1.2M8 7.4v1.2') + '<rect x="6.6" y="9" width="2.8" height="2.6" rx=".6"/>',
    program: '<rect x="1.8" y="2.5" width="12.4" height="11" rx="1.5"/>' + P('M1.8 5.4h12.4M4.4 8.2l2 1.6-2 1.6M7.8 11.4h3'),
    search: '<circle cx="7" cy="7" r="4.4"/>' + P('m10.3 10.3 3.6 3.6'),
    back: P('M10 3 5 8l5 5'),
    up: P('M8 13V3M3.5 7.5 8 3l4.5 4.5'),
    extract: P('M8 2v8M4.6 6.8 8 10.2l3.4-3.4') + P('M2.5 10.5v2.3c0 .4.3.7.7.7h9.6c.4 0 .7-.3.7-.7v-2.3'),
    plus: P('M8 3v10M3 8h10'),
    trash: P('M2.8 4.2h10.4M6.2 4.2V2.6h3.6v1.6M4 4.2l.7 9.2c0 .3.3.6.6.6h5.4c.3 0 .6-.3.6-.6l.7-9.2M6.6 6.6v5M9.4 6.6v5'),
    lock: '<rect x="3" y="7" width="10" height="7" rx="1.4"/>' + P('M5.2 7V5a2.8 2.8 0 0 1 5.6 0v2'),
    unlock: '<rect x="3" y="7" width="10" height="7" rx="1.4"/>' + P('M5.2 7V5a2.8 2.8 0 0 1 5.4-1'),
    check: P('m3 8.4 3.2 3.1L13 4.6'),
    warn: P('M8 2.2 14.3 13H1.7Z') + P('M8 6.4v3.2M8 11.4v.1'),
    danger: '<circle cx="8" cy="8" r="6"/>' + P('M8 4.8v3.8M8 10.9v.1'),
    info: '<circle cx="8" cy="8" r="6"/>' + P('M8 7.2v4M8 4.9v.1'),
    close: P('M3.5 3.5l9 9M12.5 3.5l-9 9'),
    min: P('M3 8h10'),
    max: '<rect x="3.2" y="3.2" width="9.6" height="9.6" rx="1"/>',
    restore: '<rect x="3" y="5" width="8" height="8" rx="1"/>' + P('M5.2 5V3.6c0-.3.3-.6.6-.6h6.6c.3 0 .6.3.6.6v6.6c0 .3-.3.6-.6.6H11'),
    chevron: P('m6 3.5 4.5 4.5L6 12.5'),
    copy: '<rect x="5" y="5" width="8.6" height="8.6" rx="1.3"/>' + P('M11 5V3.4c0-.5-.4-.9-.9-.9H3.3c-.5 0-.9.4-.9.9v6.7c0 .5.4.9.9.9H5'),
    open: P('M9 2.5h4.5V7M13.3 2.7 7.5 8.5') + P('M11.5 9.5v3.3c0 .4-.3.7-.7.7H3.2c-.4 0-.7-.3-.7-.7V5.2c0-.4.3-.7.7-.7h3.3'),
    test: P('M8 1.9 13 3.8v3.7c0 3-2.1 5.4-5 6.6-2.9-1.2-5-3.6-5-6.6V3.8Z') + P('M8 5.2v3.3M8 10.6v.1'),
    gear: '<circle cx="8" cy="8" r="2.2"/>' + P('M8 1.8v1.6M8 12.6v1.6M14.2 8h-1.6M3.4 8H1.8M12.4 3.6l-1.1 1.1M4.7 11.3l-1.1 1.1M12.4 12.4l-1.1-1.1M4.7 4.7 3.6 3.6'),
    install: P('M8 2v7.5M4.8 6.4 8 9.6l3.2-3.2') + '<rect x="2" y="11" width="12" height="3" rx="1"/>',
    cancel: '<circle cx="8" cy="8" r="6"/>' + P('m5.8 5.8 4.4 4.4M10.2 5.8l-4.4 4.4'),
    eye: P('M1.6 8S4 3.4 8 3.4 14.4 8 14.4 8 12 12.6 8 12.6 1.6 8 1.6 8Z') + '<circle cx="8" cy="8" r="2"/>',
    eyeOff: P('M2.5 2.5l11 11M6.6 3.6A6.3 6.3 0 0 1 8 3.4c4 0 6.4 4.6 6.4 4.6a11 11 0 0 1-1.9 2.5M10.2 11.9A6 6 0 0 1 8 12.6C4 12.6 1.6 8 1.6 8a11 11 0 0 1 2.6-3.1M6.6 6.6a2 2 0 0 0 2.8 2.8'),
    drop: P('M8 2v8M4.6 6.8 8 10.2l3.4-3.4') + '<rect x="2" y="11.5" width="12" height="2.5" rx="1"/>',
    sort: P('M5 3v10M2.5 10.5 5 13l2.5-2.5M11 13V3M8.5 5.5 11 3l2.5 2.5'),
    link: P('M6.8 9.2a2.6 2.6 0 0 0 3.7 0l2.1-2.1a2.6 2.6 0 0 0-3.7-3.7l-.8.8') + P('M9.2 6.8a2.6 2.6 0 0 0-3.7 0L3.4 8.9a2.6 2.6 0 0 0 3.7 3.7l.8-.8'),
    settings: '<circle cx="8" cy="8" r="2.2"/>' + P('M8 1.8v1.6M8 12.6v1.6M14.2 8h-1.6M3.4 8H1.8M12.4 3.6l-1.1 1.1M4.7 11.3l-1.1 1.1M12.4 12.4l-1.1-1.1M4.7 4.7 3.6 3.6'),
    inspect: '<rect x="2" y="2.5" width="12" height="11" rx="1.6"/>' + P('M2 10h12M5.2 7.6l1.6-2 1.8 2.6 1.4-1.6 1 1') ,
    more: '<circle cx="3.5" cy="8" r=".9"/><circle cx="8" cy="8" r=".9"/><circle cx="12.5" cy="8" r=".9"/>',
  };
  V.icon = (name) =>
    `<svg viewBox="0 0 16 16" width="16" height="16" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">${ICONS[name] || ICONS.file}</svg>`;
  // Window-control glyphs: thin 10px strokes like Windows 11.
  const winGlyph = (d) => `<svg viewBox="0 0 10 10" width="10" height="10" fill="none" stroke="currentColor" stroke-width="1" aria-hidden="true">${d}</svg>`;
  const WIN = {
    min: winGlyph('<path d="M0 5h10"/>'),
    max: winGlyph('<rect x=".5" y=".5" width="9" height="9" rx="1"/>'),
    restore: winGlyph('<rect x=".5" y="2.5" width="7" height="7" rx="1"/><path d="M2.5 2.5V1.5a1 1 0 0 1 1-1h5a1 1 0 0 1 1 1v5a1 1 0 0 1-1 1h-1"/>'),
    close: winGlyph('<path d="M.5.5l9 9M9.5.5l-9 9"/>'),
  };

  /* ------------------------------------------------------------------ file types */
  const T = (key, label, icon) => ({ key, label, icon, color: `var(--t-${key})` });
  V.types = {
    list: [
      T('image', 'Images', 'image'), T('video', 'Video', 'video'), T('code', 'Code', 'code'), T('doc', 'Documents', 'doc'),
      T('audio', 'Audio', 'audio'), T('archive', 'Archives', 'archive'), T('program', 'Programs & scripts', 'program'), T('other', 'Other', 'file'),
    ],
  };
  const extGroups = {
    image: 'png jpg jpeg gif webp bmp svg ico tif tiff heic heif avif psd raw cr2 nef arw dng jxl tga dds exr hdr',
    video: 'mp4 mkv mov avi webm m4v wmv flv mpg mpeg ts m2ts 3gp vob',
    code: 'js mjs cjs ts tsx jsx py rs c cc cpp cxx h hpp hh cs java kt kts go rb php html htm css scss sass less json jsonc xml yml yaml toml ini cfg conf lua swift m mm sql gradle cmake mk make vue svelte dart scala r pl pm sh bash zsh fish asm s glsl hlsl shader csproj sln vcxproj props targets lock',
    doc: 'pdf doc docx xls xlsx ppt pptx odt ods odp rtf txt md markdown csv tsv epub mobi tex log rst org pages numbers key one msg eml',
    audio: 'mp3 wav flac ogg opus m4a aac wma aiff aif mid midi alac ape',
    archive: 'zip 7z rar tar gz tgz xz txz bz2 tbz2 zst tzst cab iso img lz lzma z arj lzh dmg vhd vhdx wim',
    program: 'exe dll msi bat cmd ps1 psm1 vbs vbe scr com sys lnk jar apk msix msixbundle appx appxbundle reg hta cpl pif gadget wsf wsh jse msc inf drv ocx',
  };
  const extMap = new Map();
  for (const [g, list] of Object.entries(extGroups)) for (const e of list.split(' ')) extMap.set(e, g);
  const typeByKey = new Map(V.types.list.map((t) => [t.key, t]));
  const folderType = { key: 'folder', label: 'Folder', icon: 'folder', color: 'var(--t-folder)' };
  V.types.ext = (name) => {
    const i = name.lastIndexOf('.');
    return i > 0 && i < name.length - 1 ? name.slice(i + 1).toLowerCase() : '';
  };
  V.types.of = (name, isDir) => {
    if (isDir) return folderType;
    const base = name.slice(name.lastIndexOf('/') + 1);
    return typeByKey.get(extMap.get(V.types.ext(base)) || 'other');
  };
  V.types.get = (key) => typeByKey.get(key) || typeByKey.get('other');

  /* ------------------------------------------------------------------ color ramp */
  let seqStops = null;
  const hexToRgb = (h) => {
    h = h.trim().replace('#', '');
    if (h.length === 3) h = h.split('').map((c) => c + c).join('');
    const n = parseInt(h, 16);
    return [(n >> 16) & 255, (n >> 8) & 255, n & 255];
  };
  const readStops = () => {
    const cs = getComputedStyle(document.documentElement);
    seqStops = [0, 1, 2, 3, 4, 5].map((i) => hexToRgb(cs.getPropertyValue(`--seq-${i}`) || '#2f7d38'));
    seqStops.unknown = cs.getPropertyValue('--seq-unknown').trim() || '#3a3d3a';
  };
  V.seqColor = (t) => {
    if (!seqStops) readStops();
    if (t == null || !isFinite(t)) return seqStops.unknown;
    t = Math.min(1, Math.max(0, t));
    const x = t * (seqStops.length - 1);
    const i = Math.min(seqStops.length - 2, Math.floor(x));
    const f = x - i;
    const a = seqStops[i], b = seqStops[i + 1];
    return `rgb(${Math.round(a[0] + (b[0] - a[0]) * f)},${Math.round(a[1] + (b[1] - a[1]) * f)},${Math.round(a[2] + (b[2] - a[2]) * f)})`;
  };
  V.saving = (node) => {
    if (!node || !node.size) return null;
    if (node.unknown || !V.S.packedKnown) return null;
    return Math.max(0, Math.min(1, 1 - node.packed / node.size));
  };

  /* ------------------------------------------------------------------ tree */
  function buildTree(entries, solidUnknown) {
    const mk = (name, path, dir, parent) => ({ name, path, dir, e: null, kids: [], parent, size: 0, packed: 0, files: 0, folders: 0, t: null, unknown: false });
    const root = mk('', '', true, null);
    const map = new Map([['', root]]);
    const getDir = (path) => {
      let n = map.get(path);
      if (n) return n;
      const cut = path.lastIndexOf('/');
      const parent = cut < 0 ? root : getDir(path.slice(0, cut));
      n = mk(cut < 0 ? path : path.slice(cut + 1), path, true, parent);
      parent.kids.push(n);
      map.set(path, n);
      return n;
    };
    for (const e of entries) {
      const path = e.p.replace(/^\/+/, '');
      if (!path) continue;
      if (e.d) {
        const n = getDir(path);
        n.e = e;
        continue;
      }
      const existing = map.get(path);
      if (existing && !existing.dir) { existing.e = e; continue; } // duplicate name: keep last
      const cut = path.lastIndexOf('/');
      const parent = cut < 0 ? root : getDir(path.slice(0, cut));
      const n = mk(cut < 0 ? path : path.slice(cut + 1), path, false, parent);
      n.e = e;
      n.size = e.s;
      n.packed = e.c;
      n.files = 1;
      n.t = e.t ?? null;
      n.unknown = solidUnknown || (e.s > 0 && e.c === 0);
      parent.kids.push(n);
      map.set(path, n);
    }
    // Aggregate bottom-up without recursion: process folders deepest first.
    const dirs = [];
    for (const n of map.values()) if (n.dir) dirs.push(n);
    dirs.sort((a, b) => depth(b.path) - depth(a.path));
    for (const d of dirs) {
      let size = 0, packed = 0, files = 0, folders = 0, t = d.e?.t ?? null, unknown = false;
      for (const k of d.kids) {
        size += k.size; packed += k.packed; files += k.files;
        folders += k.dir ? k.folders + 1 : 0;
        if (k.t != null && (t == null || k.t > t)) t = k.t;
        if (k.unknown) unknown = true;
      }
      Object.assign(d, { size, packed, files, folders, t, unknown });
    }
    return { root, map };
  }
  const depth = (p) => { let n = 0; for (let i = 0; i < p.length; i++) if (p.charCodeAt(i) === 47) n++; return p ? n + 1 : 0; };

  function adopt(info) {
    const packedKnown = info.entries.some((e) => !e.d && e.c > 0);
    const { root, map } = buildTree(info.entries, !packedKnown);
    root.name = info.name;
    Object.assign(V.S, { archive: info, root, map, packedKnown });
  }

  /* ------------------------------------------------------------------ Tauri bridge (+ browser mock) */
  V.call = (cmd, args = {}) => (TAURI ? TAURI.core.invoke(cmd, args) : mock(cmd, args));
  const listen = (evt, fn) => (TAURI ? TAURI.event.listen(evt, (e) => fn(e.payload)) : Promise.resolve(() => {}));
  const appWindow = () => TAURI?.window?.getCurrentWindow?.();

  /* ---- MOCK (design preview in a normal browser only; never used inside the app) ---- */
  function mock(cmd, args) {
    const wait = (v, ms = 250) => new Promise((r) => setTimeout(() => r(v), ms));
    const fakeJob = (report) => new Promise((resolve) => {
      let done = 0; const total = 2.4e9; const t0 = Date.now();
      const tick = setInterval(() => {
        done = Math.min(total, done + total / 25);
        V.emit('job-progress', { done, total, filesDone: Math.round((done / total) * 1204), filesTotal: 1204, elapsedMs: Date.now() - t0, running: done < total });
        if (done >= total) { clearInterval(tick); resolve(report); }
      }, 90);
    });
    switch (cmd) {
      case 'open_archive': return wait(mockArchive(args.path || 'C:\\Users\\me\\Downloads\\project-backup.zip'));
      case 'launch_args': return wait({ mode: 'none', paths: [] }, 0);
      case 'integration_status': return wait(mockIntegration(), 120);
      case 'integration_apply': {
        const st = mockIntegration(); const set = args.settings || {};
        const want = new Set(set.exts || []);
        st.extensions.forEach((x) => { x.registered = want.has(x.ext); x.isDefault = false; x.currentDefault = x.registered ? x.currentDefault : null; });
        st.classicMenu = !!set.classicMenu; st.win11Menu = !!set.win11Menu && st.certTrusted;
        mockInt = st; return wait(structuredClone(st), 500);
      }
      case 'install_app': {
        const st = mockIntegration(); st.installed = true; st.runningFromInstall = true; st.version = '1.0.0';
        mockInt = st; return wait(structuredClone(st), 700);
      }
      case 'uninstall_app': return wait(mockIntegration().installDir, 500);
      case 'trust_certificate': { const st = mockIntegration(); st.certTrusted = true; mockInt = st; return wait(null, 600); }
      case 'open_default_apps': return wait(null, 50);
      case 'inspect_archive': return wait(null, 50);
      case 'free_space': return wait(48.2e9, 50);
      case 'default_dest': return wait(String(args.path).replace(/\.[^.\\]+$/, ''), 30);
      case 'pick_archive': return wait('C:\\Users\\me\\Downloads\\project-backup.zip');
      case 'pick_folder': return wait('C:\\Users\\me\\Desktop');
      case 'pick_files': return wait(['C:\\Users\\me\\Pictures\\Holiday', 'C:\\Users\\me\\Documents\\report.pdf']);
      case 'pick_save': return wait('C:\\Users\\me\\Desktop\\' + args.name);
      case 'path_info': if (/\.vzip$/i.test(String(args.path))) return new Promise((_, rej) => setTimeout(() => rej('Not found'), 20)); return wait([!/\.\w+$/.test(args.path), 12.6e6], 20);
      case 'hash_archive': return wait('9f2c4a1be03d7c55a8e61f0b2d94c7e3a1b5f6d2c8e9047a3b2c1d0e9f8a7b6c', 600);
      case 'extract': return fakeJob({ files: 1204, bytes: 2.4e9, bytes_out: 0, ms: 2400, output: 'C:\\Users\\me\\Downloads\\project-backup', skipped: 0, errors: [] });
      case 'test_archive': return fakeJob({ files: 1204, bytes: 2.4e9, bytes_out: 0, ms: 2100, output: '', skipped: 0, errors: [] });
      case 'create_archive': return fakeJob({ files: 312, bytes: 2.4e9, bytes_out: 0.9e9, ms: 3100, output: args.req?.output || 'C:\\out.zip', skipped: 0, errors: [] });
      default: return wait(null, 50);
    }
  }
  let mockInt = null;
  function mockIntegration() {
    if (!mockInt) {
      const exts = ['vzip', 'zip', '7z', 'rar', 'tar', 'gz', 'tgz', 'xz', 'bz2', 'zst'];
      mockInt = {
        installed: false, installDir: 'C:\\Users\\me\\AppData\\Local\\Programs\\VaultZip', runningFromInstall: false, version: null,
        classicMenu: false, win11Menu: false, win11Supported: true, packageReady: true, certTrusted: false,
        extensions: exts.map((ext, i) => ({ ext, registered: false, isDefault: false, currentDefault: ext === 'vzip' ? null : ['Windows Explorer', 'WinRAR', '7-Zip'][i % 3] })),
      };
    }
    return structuredClone(mockInt);
  }
  function mockArchive(path) {
    let seed = 7;
    const rnd = () => ((seed = (seed * 16807) % 2147483647) / 2147483647);
    const entries = [];
    const now = Date.now() / 1000;
    const add = (p, s, ratio, extra = {}) => {
      const crc = Math.floor(rnd() * 0xffffffff) >>> 0;
      entries.push({ p, d: false, s, c: Math.round(s * ratio), m: ratio > 0.97 ? 'Stored' : 'Deflated', r: crc, t: Math.floor(now - rnd() * 3.2e7 * 3), e: false, a: 0x20, h: 'Dos', o: Math.floor(rnd() * 5e8), u: false, l: false, ...extra });
    };
    const folders = ['src/app', 'src/app/components', 'src/engine', 'assets/images', 'assets/video', 'assets/audio', 'docs', 'build/release', 'vendor/libs', 'tools'];
    for (const f of folders) entries.push({ p: f, d: true, s: 0, c: 0, m: '', r: null, t: Math.floor(now - 9e6), e: false, a: 0x10, h: 'Dos', o: null, u: false, l: false });
    for (let i = 0; i < 900; i++) add(`src/${['app', 'app/components', 'engine'][i % 3]}/module_${i}.${['ts', 'rs', 'css', 'json'][i % 4]}`, Math.round(800 + rnd() * 60000), 0.18 + rnd() * 0.2);
    for (let i = 0; i < 380; i++) add(`assets/images/photo_${i}.${i % 5 ? 'jpg' : 'png'}`, Math.round(4e5 + rnd() * 6e6), 0.92 + rnd() * 0.08);
    for (let i = 0; i < 24; i++) add(`assets/video/clip_${i}.mp4`, Math.round(4e7 + rnd() * 2.6e8), 0.985 + rnd() * 0.015);
    for (let i = 0; i < 60; i++) add(`assets/audio/track_${i}.${i % 2 ? 'wav' : 'mp3'}`, Math.round(2e6 + rnd() * 3e7), i % 2 ? 0.62 : 0.98);
    for (let i = 0; i < 140; i++) add(`docs/chapter_${i}.${['md', 'pdf', 'docx', 'txt'][i % 4]}`, Math.round(4e3 + rnd() * 9e5), 0.3 + rnd() * 0.5);
    for (let i = 0; i < 18; i++) add(`build/release/${['app.exe', 'core.dll', 'setup.msi', 'run.bat', 'helper.ps1', 'updater.exe'][i % 6].replace('.', `_${i}.`)}`, Math.round(2e5 + rnd() * 4e7), 0.4 + rnd() * 0.3);
    for (let i = 0; i < 30; i++) add(`vendor/libs/lib_${i}.zip`, Math.round(1e6 + rnd() * 2e7), 0.99);
    for (let i = 0; i < 400; i++) add(`tools/data/sample_${i}.bin`, Math.round(1e3 + rnd() * 2e5), 0.5 + rnd() * 0.5);
    add('docs/invoice.pdf.exe', 184320, 0.55);
    add('../outside.txt', 1200, 0.4, { u: true });
    add('docs/readme copy.md', 4200, 0.35, { r: 0x1234abcd });
    add('docs/readme.md', 4200, 0.35, { r: 0x1234abcd });
    add('docs/secret.key', 2048, 1.0, { e: true });
    const total = entries.reduce((a, e) => a + e.c, 0);
    return { path, name: path.split(/[\\/]/).pop(), format: 'ZIP', file_size: total + 120000, entries, comment: 'Nightly backup of the project folder.', solid: false, encrypted_headers: false, multi_volume: false, recovery_record: false, can_modify: true, notes: [], list_ms: 14 };
  }
  /* ---- end MOCK ---- */

  /* ------------------------------------------------------------------ recent archives */
  const RKEY = 'vaultzip.recent';
  V.recent = {
    list() { try { return JSON.parse(localStorage.getItem(RKEY)) || []; } catch { return []; } },
    add(info) {
      const list = V.recent.list().filter((r) => r.path.toLowerCase() !== info.path.toLowerCase());
      list.unshift({ path: info.path, name: info.name, format: info.format, size: info.file_size, at: Math.floor(Date.now() / 1000) });
      localStorage.setItem(RKEY, JSON.stringify(list.slice(0, 12)));
      V.emit('recent-changed');
    },
    remove(path) {
      localStorage.setItem(RKEY, JSON.stringify(V.recent.list().filter((r) => r.path !== path)));
      V.emit('recent-changed');
    },
  };

  /* ------------------------------------------------------------------ views */
  const mounted = new Set();
  V.showView = (name) => {
    if (!V.views[name] && !document.getElementById(`view-${name}`)) return;
    const needs = ['files', 'xray', 'health'].includes(name);
    if (needs && !V.S.archive) name = 'home';
    const prev = V.S.view;
    if (prev !== name) V.views[prev]?.hide?.();
    V.S.view = name;
    for (const s of $$('.view')) s.classList.toggle('active', s.dataset.view === name);
    for (const b of $$('.nav-item')) {
      const on = b.dataset.view === name;
      b.classList.toggle('active', on);
      if (on) b.setAttribute('aria-current', 'page'); else b.removeAttribute('aria-current');
    }
    const v = V.views[name];
    if (v && !mounted.has(name)) { mounted.add(name); try { v.mount?.(document.getElementById(`view-${name}`)); } catch (e) { console.error(e); } }
    try { v?.show?.(); } catch (e) { console.error(e); }
    updateChrome();
    V.emit('view', name);
  };

  function updateChrome() {
    const has = !!V.S.archive;
    for (const b of $$('.nav-item.needs-archive')) b.disabled = !has;
    const sb = $('#searchBox');
    sb.classList.toggle('disabled', !has);
    $('#search').disabled = !has;
    $('#backBtn').disabled = !V.views[V.S.view]?.back;
    renderStatusRight();
  }

  /* ------------------------------------------------------------------ open / reload */
  V.openArchive = async (path, { view = 'files' } = {}) => {
    const info = await V.runJob('Opening', () => V.call('open_archive', { path, password: V.S.password }), { quietProgress: true, keepPassword: false, path });
    if (!info) return null;
    adopt(info);
    V.recent.add(info);
    $('#search').value = '';
    setStatus(`Opened ${info.name} in ${V.fmt.dur(info.list_ms)}`);
    V.emit('archive-opened', info);
    V.showView(view);
    return info;
  };
  V.reload = async () => {
    const a = V.S.archive;
    if (!a) return;
    const info = await V.runJob('Refreshing', () => V.call('open_archive', { path: a.path, password: V.S.password }), { quietProgress: true });
    if (!info) return;
    adopt(info);
    V.emit('archive-opened', info);
    V.showView(V.S.view);
  };
  V.closeArchive = () => {
    Object.assign(V.S, { archive: null, root: null, map: new Map(), packedKnown: false, password: null });
    V.emit('archive-closed');
    V.showView('home');
  };

  /* ------------------------------------------------------------------ jobs + passwords */
  let jobDepth = 0;
  V.runJob = async (label, fn, opts = {}) => {
    jobDepth++;
    setStatus(`${label}…`);
    if (!opts.quietProgress) showProgress(true);
    try {
      for (let attempt = 0; attempt < 6; attempt++) {
        try {
          const r = await fn();
          setStatus('Ready');
          return r;
        } catch (err) {
          const msg = String(err?.message ?? err);
          if (msg === 'PASSWORD_NEEDED' || msg === 'WRONG_PASSWORD') {
            const pw = await askPassword(msg === 'WRONG_PASSWORD' || attempt > 0);
            if (pw == null) { setStatus('Ready'); return null; }
            V.S.password = pw;
            continue;
          }
          if (msg === 'Cancelled') { setStatus('Cancelled'); V.toast('Stopped. Files already written are kept.'); return null; }
          setStatus('Ready');
          V.toast(friendlyError(label, msg), 'critical');
          return null;
        }
      }
      return null;
    } finally {
      jobDepth--;
      if (jobDepth <= 0) { jobDepth = 0; showProgress(false); V.emit('job-done', null); }
    }
  };
  function friendlyError(label, msg) {
    const what = label.toLowerCase();
    return `Couldn't finish ${what}: ${msg}`;
  }

  function askPassword(wrong) {
    return new Promise((resolve) => {
      const body = document.createElement('div');
      body.className = 'pw-body';
      body.innerHTML = `
        <p class="muted">${wrong ? 'That password didn\'t work. Check it and try again.' : 'This archive is locked. Enter its password.'}</p>
        <div class="pw-row">
          <input class="input" type="password" id="pwInput" autocomplete="off" spellcheck="false" aria-label="Password">
          <button class="icon-btn" id="pwEye" type="button" aria-label="Show password">${V.icon('eye')}</button>
        </div>`;
      let settled = false;
      const done = (v) => { if (!settled) { settled = true; resolve(v); } };
      const close = V.sheet.open({
        title: wrong ? 'Wrong password' : 'Password needed',
        icon: 'lock',
        body,
        actions: [
          { label: 'Cancel', kind: 'ghost', onClick: (c) => { done(null); c(); } },
          { label: 'Unlock', kind: 'primary', onClick: (c) => { const v = $('#pwInput', body).value; if (!v) return; done(v); c(); } },
        ],
        onClose: () => done(null),
      });
      const input = $('#pwInput', body);
      input.addEventListener('keydown', (e) => { if (e.key === 'Enter' && input.value) { done(input.value); close(); } });
      $('#pwEye', body).addEventListener('click', () => {
        const show = input.type === 'password';
        input.type = show ? 'text' : 'password';
        $('#pwEye', body).innerHTML = V.icon(show ? 'eyeOff' : 'eye');
        $('#pwEye', body).setAttribute('aria-label', show ? 'Hide password' : 'Show password');
      });
      setTimeout(() => input.focus(), 30);
    });
  }

  /* ------------------------------------------------------------------ extract flow */
  const singleTop = () => {
    const kids = V.S.root?.kids || [];
    return kids.length === 1 && kids[0].dir;
  };
  const parentDir = (p) => p.replace(/[\\/][^\\/]*$/, '');
  V.extractFlow = async ({ selection = null, base = '' } = {}) => {
    const a = V.S.archive;
    if (!a) return;
    const [smart, here] = await Promise.all([
      V.call('default_dest', { path: a.path, here: false, entriesSingleTop: singleTop() }),
      V.call('default_dest', { path: a.path, here: true, entriesSingleTop: false }),
    ]);
    let needs = 0;
    let count = 0;
    if (selection?.length) {
      for (const p of selection) { const n = V.S.map.get(p); if (n) { needs += n.size; count += n.files; } }
    } else { needs = V.S.root.size; count = V.S.root.files; }

    let choice = 'smart';
    let custom = null;
    const body = document.createElement('div');
    body.className = 'ex-body';
    const card = (key, title, path, icon) => `
      <button class="ex-dest${key === choice ? ' on' : ''}" data-key="${key}" role="radio" aria-checked="${key === choice}">
        <span class="ex-dest-ico">${V.icon(icon)}</span>
        <span class="ex-dest-text"><b>${title}</b><span class="ex-path" title="${V.esc(path || '')}">${V.esc(path || 'Choose a folder')}</span></span>
        <span class="ex-check">${V.icon('check')}</span>
      </button>`;
    const render = () => {
      body.innerHTML = `
        <p class="muted ex-lead">${selection?.length ? `${V.fmt.num(count)} ${count === 1 ? 'file' : 'files'} from ${V.esc(a.name)}` : `Everything in ${V.esc(a.name)}: ${V.fmt.num(count)} ${count === 1 ? 'file' : 'files'}`}, ${V.fmt.bytes(needs)}</p>
        <div class="ex-dests" role="radiogroup" aria-label="Where to extract">
          ${card('smart', singleTop() ? 'Next to the archive' : 'Into a folder named after the archive', smart, 'folder')}
          ${card('here', 'Right here, without a new folder', here, 'folderOpen')}
          ${card('custom', 'Somewhere else', custom, 'open')}
        </div>
        <div class="ex-opts">
          <label class="toggle"><input type="checkbox" id="exReplace" ${exPrefs.replace ? 'checked' : ''}><i></i><span>Replace files that already exist</span></label>
          <label class="toggle"><input type="checkbox" id="exOpen" ${exPrefs.open ? 'checked' : ''}><i></i><span>Open the folder when done</span></label>
        </div>
        <p class="ex-space" id="exSpace"></p>`;
      for (const b of $$('.ex-dest', body)) b.addEventListener('click', async () => {
        if (b.dataset.key === 'custom') {
          const p = await V.call('pick_folder', { start: parentDir(a.path) });
          if (!p) return;
          custom = p;
        }
        choice = b.dataset.key;
        render();
      });
      $('#exReplace', body).addEventListener('change', (e) => { exPrefs.replace = e.target.checked; saveExPrefs(); });
      $('#exOpen', body).addEventListener('change', (e) => { exPrefs.open = e.target.checked; saveExPrefs(); });
      updateSpace();
    };
    const dest = () => (choice === 'smart' ? smart : choice === 'here' ? here : custom);
    async function updateSpace() {
      const el = $('#exSpace', body);
      const d = dest();
      if (!el || !d) { if (el) el.textContent = ''; return; }
      const free = await V.call('free_space', { path: d });
      if (free == null) { el.textContent = `Needs ${V.fmt.bytes(needs)}`; el.className = 'ex-space muted'; return; }
      const fits = free > needs * 1.02;
      el.className = `ex-space ${fits ? 'muted' : 'status warning'}`;
      el.innerHTML = fits
        ? `Needs ${V.fmt.bytes(needs)}, ${V.fmt.bytes(free)} free on that drive`
        : `${V.icon('warn')} Needs ${V.fmt.bytes(needs)} but only ${V.fmt.bytes(free)} is free on that drive`;
    }
    render();
    V.sheet.open({
      title: selection?.length ? 'Extract selected items' : 'Extract all',
      icon: 'extract',
      body,
      wide: true,
      actions: [
        { label: 'Cancel', kind: 'ghost', onClick: (c) => c() },
        {
          label: 'Extract', kind: 'primary', onClick: async (c) => {
            const d = dest();
            if (!d) return;
            c();
            const req = { path: a.path, dest: d, here: false, selection: selection?.length ? selection : null, base, password: V.S.password, overwrite: exPrefs.replace, openAfter: exPrefs.open };
            const r = await V.runJob('Extracting', () => V.call('extract', { req }));
            if (r) reportExtract(r);
          },
        },
      ],
    });
  };
  const EXKEY = 'vaultzip.extract';
  const exPrefs = (() => { try { return { replace: true, open: true, ...JSON.parse(localStorage.getItem(EXKEY)) }; } catch { return { replace: true, open: true }; } })();
  const saveExPrefs = () => localStorage.setItem(EXKEY, JSON.stringify(exPrefs));
  function reportExtract(r) {
    const errs = r.errors?.length || 0;
    if (errs) {
      V.toast(`Extracted ${V.fmt.num(r.files)} files. ${V.fmt.num(errs)} couldn't be written: ${r.errors[0].path}: ${r.errors[0].error}`, 'warning');
    } else {
      const skipped = r.skipped ? `, ${V.fmt.num(r.skipped)} skipped` : '';
      V.toast(`Extracted ${V.fmt.num(r.files)} ${r.files === 1 ? 'file' : 'files'} in ${V.fmt.dur(r.ms)}${skipped}`, 'good', { label: 'Show', onClick: () => V.call('reveal', { path: r.output }) });
    }
  }
  V.reportExtract = reportExtract;

  /* ------------------------------------------------------------------ sheets */
  let sheetStack = [];
  V.sheet = {
    open({ title, body, actions = [], onClose, icon, wide } = {}) {
      const layer = $('#sheetLayer');
      const wrap = document.createElement('div');
      wrap.className = 'sheet-wrap';
      wrap.innerHTML = `
        <div class="sheet${wide ? ' wide' : ''}" role="dialog" aria-modal="true" aria-labelledby="sheetTitle${sheetStack.length}">
          <header class="sheet-head">
            ${icon ? `<span class="sheet-ico">${V.icon(icon)}</span>` : ''}
            <h2 id="sheetTitle${sheetStack.length}">${V.esc(title || '')}</h2>
            <button class="icon-btn sheet-x" aria-label="Close">${V.icon('close')}</button>
          </header>
          <div class="sheet-body"></div>
          ${actions.length ? '<footer class="sheet-actions"></footer>' : ''}
        </div>`;
      const bodyEl = $('.sheet-body', wrap);
      if (typeof body === 'string') bodyEl.innerHTML = body; else if (body) bodyEl.append(body);
      const prevFocus = document.activeElement;
      let closed = false;
      const close = () => {
        if (closed) return;
        closed = true;
        sheetStack = sheetStack.filter((s) => s !== wrap);
        wrap.classList.add('leaving');
        setTimeout(() => { wrap.remove(); if (!sheetStack.length) layer.hidden = true; }, 140);
        try { onClose?.(); } catch (e) { console.error(e); }
        prevFocus?.focus?.();
      };
      wrap._close = close;
      const foot = $('.sheet-actions', wrap);
      for (const a of actions) {
        const b = document.createElement('button');
        b.className = `btn ${a.kind || ''}`;
        b.textContent = a.label;
        b.addEventListener('click', () => a.onClick?.(close));
        foot.append(b);
      }
      $('.sheet-x', wrap).addEventListener('click', close);
      wrap.addEventListener('mousedown', (e) => { if (e.target === wrap) close(); });
      wrap.addEventListener('keydown', (e) => {
        if (e.key === 'Escape') { e.stopPropagation(); close(); }
        if (e.key === 'Tab') trapFocus(e, $('.sheet', wrap));
      });
      layer.hidden = false;
      layer.append(wrap);
      sheetStack.push(wrap);
      setTimeout(() => {
        const first = $('input, select, textarea', bodyEl) || $('.btn.primary', wrap) || $('.sheet-x', wrap);
        first?.focus();
      }, 20);
      return close;
    },
    close() { sheetStack.at(-1)?._close(); },
    get open_() { return sheetStack.length > 0; },
  };
  function trapFocus(e, root) {
    const f = $$('button:not(:disabled), input:not(:disabled), select, textarea, [tabindex]:not([tabindex="-1"])', root).filter((x) => x.offsetParent);
    if (!f.length) return;
    const first = f[0], last = f.at(-1);
    if (e.shiftKey && document.activeElement === first) { e.preventDefault(); last.focus(); }
    else if (!e.shiftKey && document.activeElement === last) { e.preventDefault(); first.focus(); }
  }
  V.confirm = ({ title, text, okLabel = 'OK', danger = false } = {}) => new Promise((resolve) => {
    let done = false;
    const finish = (v) => { if (!done) { done = true; resolve(v); } };
    V.sheet.open({
      title, icon: danger ? 'warn' : 'info',
      body: `<p class="confirm-text">${V.esc(text || '')}</p>`,
      actions: [
        { label: 'Cancel', kind: 'ghost', onClick: (c) => { finish(false); c(); } },
        { label: okLabel, kind: danger ? 'danger' : 'primary', onClick: (c) => { finish(true); c(); } },
      ],
      onClose: () => finish(false),
    });
  });

  /* ------------------------------------------------------------------ toasts */
  V.toast = (text, kind, action) => {
    const box = $('#toasts');
    const el = document.createElement('div');
    el.className = `toast${kind ? ' ' + kind : ''}`;
    const ico = { good: 'check', warning: 'warn', critical: 'danger' }[kind] || 'info';
    el.innerHTML = `<span class="toast-ico">${V.icon(ico)}</span><span class="toast-text">${V.esc(text)}</span>`;
    if (action) {
      const b = document.createElement('button');
      b.className = 'btn small ghost';
      b.textContent = action.label;
      b.addEventListener('click', () => { action.onClick(); dismiss(); });
      el.append(b);
    }
    const x = document.createElement('button');
    x.className = 'icon-btn toast-x';
    x.setAttribute('aria-label', 'Dismiss');
    x.innerHTML = V.icon('close');
    x.addEventListener('click', () => dismiss());
    el.append(x);
    box.append(el);
    let timer = setTimeout(() => dismiss(), kind === 'critical' ? 8000 : 4500);
    el.addEventListener('mouseenter', () => clearTimeout(timer));
    el.addEventListener('mouseleave', () => { timer = setTimeout(() => dismiss(), 2500); });
    function dismiss() { el.classList.add('leaving'); setTimeout(() => el.remove(), 160); }
    while (box.children.length > 4) box.firstChild.remove();
  };

  /* ------------------------------------------------------------------ tooltip */
  const tipEl = () => $('#tooltip');
  let tipOwner = null;
  const tipContent = new WeakMap();
  V.tip = (el, content) => { tipContent.set(el, content); el.classList.add('has-tip'); };
  V.showTip = (html, x, y) => {
    const t = tipEl();
    t.innerHTML = html;
    t.hidden = false;
    placeTip(x, y);
  };
  V.hideTip = () => { tipEl().hidden = true; tipOwner = null; };
  function placeTip(x, y) {
    const t = tipEl();
    const pad = 14;
    const w = t.offsetWidth, h = t.offsetHeight;
    let left = x + pad, top = y + pad;
    if (left + w > innerWidth - 8) left = x - w - pad;
    if (top + h > innerHeight - 8) top = y - h - pad;
    t.style.left = `${Math.max(8, left)}px`;
    t.style.top = `${Math.max(8, top)}px`;
  }
  document.addEventListener('mousemove', (e) => {
    const target = e.target.closest?.('[data-tip], .has-tip');
    if (!target) { if (tipOwner) V.hideTip(); return; }
    if (target !== tipOwner) {
      tipOwner = target;
      let c = tipContent.get(target);
      if (typeof c === 'function') c = c(e);
      const html = c ?? V.esc(target.getAttribute('data-tip'));
      if (!html) { V.hideTip(); return; }
      const t = tipEl();
      t.innerHTML = html;
      t.hidden = false;
    }
    placeTip(e.clientX, e.clientY);
  }, { passive: true });
  document.addEventListener('mouseleave', () => V.hideTip());

  /* ------------------------------------------------------------------ context menu */
  V.menu = (x, y, items) => {
    const m = $('#ctxMenu');
    m.innerHTML = '';
    m.setAttribute('role', 'menu');
    for (const it of items) {
      if (it === 'sep') { const s = document.createElement('div'); s.className = 'ctx-sep'; m.append(s); continue; }
      const b = document.createElement('button');
      b.className = `ctx-item${it.danger ? ' danger' : ''}`;
      b.setAttribute('role', 'menuitem');
      b.disabled = !!it.disabled;
      b.innerHTML = `<span class="ctx-ico">${it.icon ? V.icon(it.icon) : ''}</span><span>${V.esc(it.label)}</span>${it.hint ? `<span class="ctx-hint">${V.esc(it.hint)}</span>` : ''}`;
      b.addEventListener('click', () => { closeMenu(); it.onClick?.(); });
      m.append(b);
    }
    m.hidden = false;
    const w = m.offsetWidth, h = m.offsetHeight;
    m.style.left = `${Math.min(x, innerWidth - w - 8)}px`;
    m.style.top = `${Math.min(y, innerHeight - h - 8)}px`;
    $('.ctx-item:not(:disabled)', m)?.focus();
  };
  function closeMenu() { const m = $('#ctxMenu'); if (!m.hidden) m.hidden = true; }
  V.closeMenu = closeMenu;
  document.addEventListener('mousedown', (e) => { if (!e.target.closest('#ctxMenu')) closeMenu(); });
  window.addEventListener('blur', closeMenu);
  document.addEventListener('scroll', closeMenu, true);
  document.addEventListener('keydown', (e) => {
    const m = $('#ctxMenu');
    if (m.hidden) return;
    const items = $$('.ctx-item:not(:disabled)', m);
    const i = items.indexOf(document.activeElement);
    if (e.key === 'Escape') { e.preventDefault(); closeMenu(); }
    else if (e.key === 'ArrowDown') { e.preventDefault(); items[(i + 1) % items.length]?.focus(); }
    else if (e.key === 'ArrowUp') { e.preventDefault(); items[(i - 1 + items.length) % items.length]?.focus(); }
  }, true);
  // Suppress the browser's own menu everywhere except text fields.
  document.addEventListener('contextmenu', (e) => { if (!e.target.closest('input, textarea, [contenteditable]')) e.preventDefault(); });

  /* ------------------------------------------------------------------ status bar */
  let lastProg = null;
  function setStatus(text) { $('#statusMsg').textContent = text; }
  V.setStatus = setStatus;
  function showProgress(on) {
    $('#statusProgress').hidden = !on;
    $('#statusRight').hidden = on;
    if (!on) { $('#progressFill').style.width = '0'; $('#statusDetail').textContent = ''; lastProg = null; }
  }
  function onProgress(p) {
    lastProg = p;
    V.emit('job-progress', p);
    if (!jobDepth) return;
    const pct = p.total > 0 ? Math.min(1, p.done / p.total) : 0;
    $('#progressFill').style.width = `${(pct * 100).toFixed(1)}%`;
    const secs = Math.max(0.001, p.elapsedMs / 1000);
    const speed = p.done / secs;
    const left = speed > 0 && p.total > p.done ? (p.total - p.done) / speed : 0;
    const parts = [`${V.fmt.pct(pct)}`, `${V.fmt.bytes(speed)}/s`];
    if (p.filesTotal) parts.push(`${V.fmt.num(p.filesDone)} of ${V.fmt.num(p.filesTotal)} files`);
    if (left > 1.5) parts.push(`${V.fmt.dur(left * 1000)} left`);
    $('#statusDetail').textContent = parts.join(', ');
  }
  V.lastProgress = () => lastProg;
  function renderStatusRight() {
    const a = V.S.archive;
    // Text lives in its own span so other modules can add buttons to #statusRight (inspect.js does).
    const sr = $('#statusRight');
    let t = sr.querySelector('.status-right-text');
    if (!t) { t = document.createElement('span'); t.className = 'status-right-text'; sr.textContent = ''; sr.append(t); }
    t.textContent = a ? `${a.format}, ${V.fmt.num(V.S.root?.files || 0)} files, ${V.fmt.bytes(a.file_size)}` : 'VaultZip';
  }

  /* ------------------------------------------------------------------ title bar */
  function setupChrome() {
    for (const el of $$('[data-icon]')) el.innerHTML = V.icon(el.dataset.icon);
    $('#backBtn').innerHTML = V.icon('back');
    $('.search-ico').innerHTML = V.icon('search');
    $('#winMin').innerHTML = WIN.min;
    $('#winMax').innerHTML = WIN.max;
    $('#winClose').innerHTML = WIN.close;
    $('#cancelJob').addEventListener('click', () => V.call('cancel_job'));
    const w = appWindow();
    $('#winMin').addEventListener('click', () => w?.minimize());
    $('#winMax').addEventListener('click', () => w?.toggleMaximize());
    $('#winClose').addEventListener('click', () => (w ? w.close() : window.close()));
    const syncMax = async () => {
      const max = w ? await w.isMaximized() : false;
      $('#winMax').innerHTML = max ? WIN.restore : WIN.max;
      $('#winMax').setAttribute('aria-label', max ? 'Restore' : 'Maximize');
      document.body.classList.toggle('maximized', max);
    };
    if (w) { w.onResized?.(() => syncMax()); syncMax(); }
    // Double-click the empty title bar to maximize, like Windows.
    $('.topbar').addEventListener('dblclick', (e) => { if (e.target.closest('button, input, label')) return; w?.toggleMaximize(); });
    $('#backBtn').addEventListener('click', () => V.views[V.S.view]?.back?.());
    for (const b of $$('.nav-item')) b.addEventListener('click', () => V.showView(b.dataset.view));
    let st;
    $('#search').addEventListener('input', (e) => { clearTimeout(st); st = setTimeout(() => V.emit('search', e.target.value.trim()), 120); });
    $('#search').addEventListener('keydown', (e) => {
      if (e.key === 'Escape') { e.target.value = ''; V.emit('search', ''); e.target.blur(); }
      if (e.key === 'Enter' && V.S.view !== 'files') V.showView('files');
    });
    $('#search').addEventListener('focus', () => { if (V.S.archive && V.S.view !== 'files') V.showView('files'); });
  }

  /* ------------------------------------------------------------------ drag and drop */
  const ARCH_RE = /\.(vzip|zip|7z|rar|tar|gz|tgz|xz|txz|bz2|tbz2|zst|tzst|jar|apk)$/i;
  V.isArchivePath = (p) => ARCH_RE.test(p);
  function setupDrop() {
    const ov = $('#dropOverlay');
    $('.drop-ico', ov).innerHTML = V.icon('drop');
    listen('drag-enter', () => {
      if (document.body.classList.contains('compact')) return;
      $('#dropText').textContent = 'Drop an archive to open it, or files to pack them';
      ov.hidden = false;
    });
    listen('drag-leave', () => { ov.hidden = true; });
    listen('files-dropped', (paths) => {
      ov.hidden = true;
      if (!paths?.length || document.body.classList.contains('compact')) return;
      if (paths.length === 1 && ARCH_RE.test(paths[0])) { V.password = null; V.S.password = null; V.openArchive(paths[0]); }
      else if (V.create?.addSources) V.create.addSources(paths);
      else V.showView('create');
    });
  }

  /* ------------------------------------------------------------------ keyboard */
  const typing = (e) => e.target.closest?.('input, textarea, select, [contenteditable]');
  function setupKeys() {
    document.addEventListener('keydown', async (e) => {
      if (document.body.classList.contains('compact')) return;
      const ctrl = e.ctrlKey || e.metaKey;
      if (sheetStack.length) return; // sheets handle their own keys
      if (ctrl && e.key.toLowerCase() === 'o') { e.preventDefault(); V.pickAndOpen(); }
      else if (ctrl && e.key.toLowerCase() === 'f') { if (V.S.archive) { e.preventDefault(); $('#search').focus(); $('#search').select(); } }
      else if (ctrl && e.key.toLowerCase() === 'e') { if (V.S.archive) { e.preventDefault(); V.extractFlow(); } }
      else if (ctrl && e.key.toLowerCase() === 'n') { e.preventDefault(); V.showView('create'); }
      else if (e.altKey && e.key === 'ArrowLeft') { e.preventDefault(); V.views[V.S.view]?.back?.(); }
      else if (e.key === 'Backspace' && !typing(e) && V.S.view !== 'files') { V.views[V.S.view]?.back?.(); }
      else if (e.key === 'F5' || (ctrl && e.key.toLowerCase() === 'r')) { e.preventDefault(); V.reload(); }
    });
  }
  V.pickAndOpen = async () => {
    const p = await V.call('pick_archive');
    if (p) { V.S.password = null; await V.openArchive(p); }
  };

  /* ------------------------------------------------------------------ start */
  V.start = async () => {
    setupChrome();
    setupDrop();
    setupKeys();
    listen('job-progress', onProgress);
    listen('launch', (p) => V.emit('launch', p || {}));
    // Mount every registered view once so each can subscribe to events.
    for (const name of Object.keys(V.views)) {
      if (mounted.has(name)) continue;
      mounted.add(name);
      try { V.views[name].mount?.(document.getElementById(`view-${name}`)); } catch (e) { console.error(`mount ${name}`, e); }
    }
    V.showView('home');
    try { await V.home?.boot?.(); } catch (e) { console.error(e); }
    requestAnimationFrame(() => appWindow()?.show?.());
    // Safety net: never leave the window hidden.
    setTimeout(() => appWindow()?.show?.(), 1500);
  };
})();

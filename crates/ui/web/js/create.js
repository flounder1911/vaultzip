/* VaultZip Create view: pick files and folders, choose a format, make a .vzip, zip, 7z or tar archive. Class prefix cr-. */
(() => {
  'use strict';
  const $ = (s, r = document) => r.querySelector(s);
  const $$ = (s, r = document) => Array.from(r.querySelectorAll(s));
  const esc = (s) => V.esc(s);
  const SEP = /[\\/]/;
  const PREF_KEY = 'vaultzip.create';

  /* ------------------------------------------------------------------ formats */
  const FORMATS = [
    { id: 'vzip', label: 'VaultZip (.vzip)', ext: '.vzip', pw: true, desc: 'Fastest. Zstandard on every core, optional strong encryption, hidden names.' },
    { id: 'zip', label: 'ZIP', ext: '.zip', pw: true, desc: "Opens everywhere. VaultZip compresses on every core, so it zips quickly." },
    { id: '7z', label: '7z', ext: '.7z', pw: true, desc: 'Smallest files. Slower to make.' },
    { id: 'tar.zst', label: 'TAR.ZST', ext: '.tar.zst', pw: false, desc: 'Fast and small. Best for Linux and developer tools.' },
    { id: 'tar.gz', label: 'TAR.GZ', ext: '.tar.gz', pw: false, desc: 'Works with older Linux tools.' },
  ];
  const FMT = Object.fromEntries(FORMATS.map((f) => [f.id, f]));
  const LEVELS = [
    { id: 'fast', label: 'Fast' },
    { id: 'normal', label: 'Balanced' },
    { id: 'max', label: 'Smallest' },
  ];
  const CODECS = [
    { id: 'zstd', label: 'Zstandard', note: 'Small and fast. The best choice for almost everything.' },
    { id: 'lz4', label: 'LZ4', note: 'Raw speed. Files come out larger, but packing and opening are the quickest.' },
    { id: 'store', label: 'Store', note: 'No compression at all. Good for files that are already compressed.' },
  ];
  const AEADS = [
    { id: 'aes-256-gcm', label: 'AES-256-GCM', note: 'The industry standard. Very fast on any modern CPU.' },
    { id: 'xchacha20-poly1305', label: 'XChaCha20-Poly1305', note: 'A modern alternative that stays fast on older or low-power CPUs.' },
  ];
  const KDFS = [
    { id: 'standard', label: 'Standard', note: 'Uses 64 MiB of memory to turn your password into a key. Opens quickly.' },
    { id: 'strong', label: 'Strong', note: 'Uses 256 MiB, which makes password guessing much harder. Slower to open.' },
  ];
  const LEVEL_NOTE = {
    vzip: {
      fast: 'Quickest. Files come out a little larger.',
      normal: 'A good mix of speed and size.',
      max: 'Smallest .vzip. Takes noticeably longer.',
    },
    zip: {
      fast: 'Quickest. Files come out a little larger.',
      normal: 'A good mix of speed and size.',
      max: 'Smallest zip. Takes noticeably longer.',
    },
    '7z': {
      fast: 'Quick for a 7z, but still slower than a zip.',
      normal: 'Strong compression at a reasonable speed.',
      max: 'Smallest file possible. Can take a long time on big folders.',
    },
    'tar.zst': {
      fast: 'Very quick, with a decent size.',
      normal: 'Fast and small. A good default.',
      max: 'Smaller files, but much slower.',
    },
    'tar.gz': {
      fast: 'Quickest. Files come out a little larger.',
      normal: 'A good mix of speed and size.',
      max: 'Smallest gzip. Takes longer.',
    },
  };
  const EXT_RE = /\.(vzip|zip|7z|tar\.zst|tar\.gz|tgz|tzst)$/i;

  /* ------------------------------------------------------------------ state */
  const prefs = (() => {
    let p = {};
    try { p = JSON.parse(localStorage.getItem(PREF_KEY)) || {}; } catch { p = {}; }
    return {
      format: FMT[p.format] ? p.format : 'vzip',
      codec: CODECS.some((c) => c.id === p.codec) ? p.codec : 'zstd',
      aead: AEADS.some((c) => c.id === p.aead) ? p.aead : 'aes-256-gcm',
      kdf: KDFS.some((c) => c.id === p.kdf) ? p.kdf : 'standard',
      hideNames: p.hideNames !== false,
      level: LEVELS.some((l) => l.id === p.level) ? p.level : 'normal',
      smart: p.smart !== false,
    };
  })();
  const savePrefs = () => { try { localStorage.setItem(PREF_KEY, JSON.stringify(prefs)); } catch { /* storage full or blocked */ } };

  const st = {
    sources: [],      // { path, name, dir, isDir:null|bool, size:null|number, missing:bool }
    password: '',
    showPw: false,
    out: '',          // full output path as shown in the input
    outTouched: false,
    exists: false,
    busy: false,
    result: null,     // { report, name }
  };
  let root = null;
  let existsToken = 0;
  let existsTimer = 0;

  /* ------------------------------------------------------------------ path helpers */
  const trimSep = (p) => p.replace(/[\\/]+$/, '');
  const baseOf = (p) => { const t = trimSep(p); return t.slice(t.search(/[^\\/]*$/)); };
  const dirOf = (p) => {
    const t = trimSep(p);
    const i = Math.max(t.lastIndexOf('\\'), t.lastIndexOf('/'));
    if (i < 0) return '';
    let d = t.slice(0, i);
    if (/^[a-zA-Z]:$/.test(d)) d += '\\';
    return d;
  };
  const joinPath = (dir, name) => (!dir ? name : /[\\/]$/.test(dir) ? dir + name : `${dir}\\${name}`);
  const stripExt = (n) => { const i = n.lastIndexOf('.'); return i > 0 ? n.slice(0, i) : n; };
  const isAbs = (p) => /^[a-zA-Z]:[\\/]/.test(p) || /^\\\\/.test(p);
  const extOfFormat = () => FMT[prefs.format].ext;
  const swapExt = (path) => {
    const base = path.replace(EXT_RE, '');
    return base + extOfFormat();
  };

  /* ------------------------------------------------------------------ derived values */
  function defaultBase() {
    if (st.sources.length === 1) {
      const s = st.sources[0];
      const n = s.name || 'Archive';
      return s.isDir === false ? stripExt(n) || n : n;
    }
    return 'Archive';
  }
  function defaultDir() { return st.sources.length ? dirOf(st.sources[0].path) : ''; }
  function suggestedName() { return defaultBase() + extOfFormat(); }
  function autoOut() {
    if (!st.sources.length) return '';
    const dir = defaultDir();
    return joinPath(dir, suggestedName());
  }
  function outDirNow() { return st.out ? dirOf(st.out) : defaultDir(); }
  function outName() { return st.out ? baseOf(st.out) : ''; }
  function normalizedOut() {
    let p = (st.out || '').trim();
    if (!p) return '';
    if (!isAbs(p)) p = joinPath(defaultDir(), p);
    if (!EXT_RE.test(p)) p += extOfFormat();
    return p;
  }

  function strength(pw) {
    if (!pw) return null;
    let classes = 0;
    if (/[a-z]/.test(pw)) classes++;
    if (/[A-Z]/.test(pw)) classes++;
    if (/[0-9]/.test(pw)) classes++;
    if (/[^a-zA-Z0-9]/.test(pw)) classes++;
    if (pw.length < 8 || classes < 2) return { level: 1, label: 'Weak', hint: pw.length < 8 ? 'Use at least 8 characters.' : 'Mix letters, numbers and symbols.' };
    if (pw.length >= 12 && classes >= 3) return { level: 3, label: 'Strong', hint: '' };
    return { level: 2, label: 'Okay', hint: 'A longer password with more variety is safer.' };
  }

  /* ------------------------------------------------------------------ mount */
  function mount(section) {
    root = section;
    section.innerHTML = `
      <div class="cr-root">
        <header class="cr-head">
          <h1 class="cr-title">Create an archive</h1>
          <p class="cr-sub muted">Pick what to pack, choose a format and VaultZip does the rest.</p>
        </header>
        <div class="cr-grid">
          <section class="card cr-sources" id="crSources" aria-label="What to pack"></section>
          <section class="cr-side" aria-label="Archive settings">
            <div class="card cr-form" id="crForm">
              <div class="cr-block">
                <h2 class="card-title" id="crFmtTitle">Format</h2>
                <div class="cr-formats" role="radiogroup" aria-labelledby="crFmtTitle" id="crFormats">
                  ${FORMATS.map((f) => `
                    <button type="button" class="cr-fmt" role="radio" data-fmt="${f.id}" aria-checked="false" tabindex="-1">
                      <span class="cr-fmt-text"><b>${esc(f.label)}</b><span class="cr-fmt-desc">${esc(f.desc)}</span></span>
                      <span class="cr-fmt-check" aria-hidden="true">${V.icon('check')}</span>
                    </button>`).join('')}
                </div>
              </div>

              <div class="cr-block" id="crCodecBlock">
                <h2 class="card-title" id="crCodecTitle">Compression method</h2>
                <div class="seg cr-seg" id="crCodec" role="group" aria-labelledby="crCodecTitle">
                  ${CODECS.map((c) => `<button type="button" data-codec="${c.id}" aria-pressed="false">${esc(c.label)}</button>`).join('')}
                </div>
                <p class="cr-help" id="crCodecNote"></p>
              </div>

              <div class="cr-block" id="crLevelBlock">
                <h2 class="card-title" id="crLevelTitle">Compression</h2>
                <div class="seg cr-seg" id="crLevel" role="group" aria-labelledby="crLevelTitle">
                  ${LEVELS.map((l) => `<button type="button" data-level="${l.id}" aria-pressed="false">${esc(l.label)}</button>`).join('')}
                </div>
                <p class="cr-help" id="crLevelNote"></p>
              </div>

              <div class="cr-block">
                <h2 class="card-title">Password</h2>
                <div class="input-row">
                  <input class="input" id="crPw" type="password" autocomplete="new-password" spellcheck="false" placeholder="No password" aria-label="Password">
                  <button type="button" class="icon-btn" id="crEye" aria-label="Show password"></button>
                </div>
                <div class="cr-strength" id="crStrength" hidden></div>
                <p class="cr-help" id="crPwHelp"></p>
              </div>

              <div class="cr-block cr-enc" id="crEncBlock" hidden>
                <h2 class="card-title" id="crAeadTitle">Encryption</h2>
                <div class="cr-opts" id="crAead" role="radiogroup" aria-labelledby="crAeadTitle">
                  ${AEADS.map((a) => `<button type="button" class="cr-opt" role="radio" data-aead="${a.id}" aria-checked="false"><b>${esc(a.label)}</b><span>${esc(a.note)}</span></button>`).join('')}
                </div>
                <h2 class="card-title cr-sub-title" id="crKdfTitle">Key strength</h2>
                <div class="seg cr-seg" id="crKdf" role="group" aria-labelledby="crKdfTitle">
                  ${KDFS.map((k) => `<button type="button" data-kdf="${k.id}" aria-pressed="false">${esc(k.label)}</button>`).join('')}
                </div>
                <p class="cr-help" id="crKdfNote"></p>
                <label class="toggle cr-toggle cr-hide"><input type="checkbox" id="crHide"><i></i><span>Hide file names</span></label>
                <p class="cr-help cr-indent">Without the password, nobody can see what is inside, not even the file names.</p>
              </div>

              <div class="cr-block" id="crSmartBlock">
                <label class="toggle cr-toggle"><input type="checkbox" id="crSmart"><i></i><span>Don't recompress photos, videos and archives</span></label>
                <p class="cr-help cr-indent">They're already compressed, so this saves time without making the zip bigger.</p>
              </div>

              <div class="cr-block">
                <h2 class="card-title">Save as</h2>
                <div class="input-row">
                  <input class="input" id="crOut" type="text" spellcheck="false" autocomplete="off" aria-label="Archive file path" placeholder="Choose what to pack first">
                  <button type="button" class="btn" id="crBrowse">Browse</button>
                </div>
                <p class="cr-exists status warning" id="crExists" hidden>${V.icon('warn')}<span>A file with this name exists. It will be replaced.</span></p>
              </div>

              <div class="cr-actions">
                <button type="button" class="btn primary big cr-create" id="crCreate">${V.icon('create')}<span>Create archive</span></button>
                <p class="cr-help cr-center" id="crCreateHint"></p>
              </div>

              <div class="cr-run" id="crRun" hidden>
                <div class="cr-run-head"><b id="crRunTitle">Creating the archive</b><span class="muted num" id="crRunPct"></span></div>
                <div class="progress cr-progress"><i id="crRunFill"></i></div>
                <p class="cr-help num" id="crRunDetail">Starting</p>
                <button type="button" class="btn ghost small" id="crCancel">Cancel</button>
              </div>
            </div>

            <div class="card cr-result" id="crResult" hidden></div>
          </section>
        </div>
      </div>`;

    $('#crEye', root).innerHTML = V.icon('eye');
    bind();
    renderSources();
    sync();
    V.on('job-progress', onProgress);
  }

  /* ------------------------------------------------------------------ events */
  function bind() {
    const formats = $('#crFormats', root);
    formats.addEventListener('click', (e) => {
      const b = e.target.closest('.cr-fmt');
      if (!b || st.busy) return;
      setFormat(b.dataset.fmt);
    });
    formats.addEventListener('keydown', (e) => {
      const keys = { ArrowDown: 1, ArrowRight: 1, ArrowUp: -1, ArrowLeft: -1 };
      if (!(e.key in keys) || st.busy) return;
      e.preventDefault();
      const i = FORMATS.findIndex((f) => f.id === prefs.format);
      const next = FORMATS[(i + keys[e.key] + FORMATS.length) % FORMATS.length];
      setFormat(next.id);
      $(`.cr-fmt[data-fmt="${next.id}"]`, formats)?.focus();
    });

    $('#crLevel', root).addEventListener('click', (e) => {
      const b = e.target.closest('button[data-level]');
      if (!b || st.busy) return;
      prefs.level = b.dataset.level;
      savePrefs();
      sync();
    });

    $('#crCodec', root).addEventListener('click', (e) => {
      const b = e.target.closest('button[data-codec]');
      if (!b || st.busy) return;
      prefs.codec = b.dataset.codec; savePrefs(); sync();
    });
    $('#crAead', root).addEventListener('click', (e) => {
      const b = e.target.closest('[data-aead]');
      if (!b || st.busy) return;
      prefs.aead = b.dataset.aead; savePrefs(); sync();
    });
    $('#crKdf', root).addEventListener('click', (e) => {
      const b = e.target.closest('button[data-kdf]');
      if (!b || st.busy) return;
      prefs.kdf = b.dataset.kdf; savePrefs(); sync();
    });
    $('#crHide', root).addEventListener('change', (e) => { prefs.hideNames = e.target.checked; savePrefs(); });

    const pw = $('#crPw', root);
    pw.addEventListener('input', () => { st.password = pw.value; syncPassword(); });
    $('#crEye', root).addEventListener('click', () => {
      st.showPw = !st.showPw;
      syncPassword();
      pw.focus();
    });

    $('#crSmart', root).addEventListener('change', (e) => { prefs.smart = e.target.checked; savePrefs(); });

    const out = $('#crOut', root);
    out.addEventListener('input', () => {
      st.out = out.value;
      st.outTouched = true;
      scheduleExists();
      syncCreate();
    });
    $('#crBrowse', root).addEventListener('click', browse);
    $('#crCreate', root).addEventListener('click', createArchive);
    $('#crCancel', root).addEventListener('click', () => { V.call('cancel_job').catch(() => {}); });

    // Sources card: delegated clicks
    $('#crSources', root).addEventListener('click', (e) => {
      const btn = e.target.closest('[data-act]');
      if (!btn || st.busy) return;
      const act = btn.dataset.act;
      if (act === 'files') pickSources(false);
      else if (act === 'folder') pickSources(true);
      else if (act === 'clear') clearAll();
      else if (act === 'remove') removeSource(btn.dataset.path);
    });
    // Enter in the output box starts the job
    out.addEventListener('keydown', (e) => { if (e.key === 'Enter') createArchive(); });
  }

  function setFormat(id) {
    if (!FMT[id] || prefs.format === id) return;
    prefs.format = id;
    savePrefs();
    if (st.out) st.out = swapExt(st.out);
    else if (st.sources.length) st.out = autoOut();
    $('#crOut', root).value = st.out;
    scheduleExists();
    sync();
  }

  async function browse() {
    if (st.busy) return;
    const name = (outName() ? swapExt(outName()) : suggestedName());
    const p = await V.call('pick_save', { name, dir: outDirNow() || undefined }).catch(() => null);
    if (!p) return;
    st.out = EXT_RE.test(p) ? p : p + extOfFormat();
    st.outTouched = true;
    $('#crOut', root).value = st.out;
    scheduleExists();
    syncCreate();
  }

  async function pickSources(folders) {
    const paths = await V.call('pick_files', { folders }).catch(() => null);
    if (paths?.length) addSources(paths, false);
  }

  /* ------------------------------------------------------------------ sources */
  function addSources(paths, show = true) {
    if (st.busy) { V.toast('Wait for the current archive to finish, then add more.'); return; }
    const list = Array.isArray(paths) ? paths : [paths];
    const have = new Set(st.sources.map((s) => s.path.toLowerCase()));
    const fresh = [];
    for (const raw of list) {
      if (typeof raw !== 'string') continue;
      const p = raw.trim();
      if (!p || have.has(p.toLowerCase())) continue;
      have.add(p.toLowerCase());
      fresh.push({ path: p, name: baseOf(p) || p, isDir: null, size: null, missing: false });
    }
    if (st.result) { st.result = null; }
    if (show) V.showView('create');
    if (!fresh.length) { if (st.result === null) { renderSources(); sync(); } return; }
    st.sources.push(...fresh);
    applyDefaultOut();
    renderSources();
    sync();
    Promise.allSettled(fresh.map((s) => V.call('path_info', { path: s.path }).then((r) => {
      s.isDir = !!r?.[0];
      s.size = s.isDir ? null : Number(r?.[1]) || 0;
    }).catch(() => { s.missing = true; }))).then(() => {
      applyDefaultOut();
      renderSources();
      sync();
    });
  }

  function applyDefaultOut() {
    if (st.outTouched) return;
    st.out = autoOut();
    const inp = $('#crOut', root);
    if (inp) inp.value = st.out;
    scheduleExists();
  }

  function removeSource(path) {
    st.sources = st.sources.filter((s) => s.path !== path);
    if (!st.sources.length) { st.out = ''; st.outTouched = false; st.exists = false; const inp = $('#crOut', root); if (inp) inp.value = ''; }
    else applyDefaultOut();
    renderSources();
    sync();
  }

  function clearAll() {
    st.sources = [];
    st.result = null;
    st.out = '';
    st.outTouched = false;
    st.exists = false;
    st.password = '';
    st.showPw = false;
    const pw = $('#crPw', root);
    if (pw) pw.value = '';
    const inp = $('#crOut', root);
    if (inp) inp.value = '';
    renderSources();
    sync();
  }

  function renderSources() {
    const box = $('#crSources', root);
    if (!box) return;
    if (!st.sources.length) {
      box.innerHTML = `
        <h2 class="card-title">What to pack</h2>
        <div class="cr-drop">
          <span class="cr-drop-ico">${V.icon('drop')}</span>
          <h3>Drop files and folders here</h3>
          <p class="muted">Or choose them yourself. You can mix files and folders.</p>
          <div class="cr-drop-btns">
            <button type="button" class="btn primary" data-act="files">${V.icon('plus')}<span>Add files</span></button>
            <button type="button" class="btn" data-act="folder">${V.icon('folder')}<span>Add a folder</span></button>
          </div>
        </div>`;
      return;
    }
    let files = 0, folders = 0, bytes = 0, missing = 0;
    for (const s of st.sources) {
      if (s.missing) missing++;
      else if (s.isDir) folders++;
      else if (s.isDir === false) { files++; bytes += s.size || 0; }
    }
    const rows = st.sources.map((s) => {
      const t = V.types.of(s.name, !!s.isDir);
      const tint = `style="color:${t.color};background:color-mix(in srgb, ${t.color} 16%, transparent)"`;
      let meta;
      if (s.missing) meta = `<span class="status warning">${V.icon('warn')}<span>Not found</span></span>`;
      else if (s.isDir === null) meta = '<span class="faint">Checking</span>';
      else if (s.isDir) meta = '<span class="muted">Folder</span>';
      else meta = `<span class="muted num">${esc(V.fmt.bytes(s.size))}</span>`;
      return `
        <li class="cr-row" data-tip="${esc(s.path)}">
          <span class="cr-row-ico" ${tint}>${V.icon(t.icon)}</span>
          <span class="cr-row-text"><b class="cr-row-name">${esc(s.name)}</b><span class="cr-row-path">${esc(dirOf(s.path) || s.path)}</span></span>
          <span class="cr-row-meta">${meta}</span>
          <button type="button" class="icon-btn cr-row-x" data-act="remove" data-path="${esc(s.path)}" aria-label="Remove ${esc(s.name)}">${V.icon('close')}</button>
        </li>`;
    }).join('');
    const n = st.sources.length;
    let sum = `${V.fmt.num(n)} ${n === 1 ? 'item' : 'items'}`;
    if (files && !folders) sum += `, ${V.fmt.bytes(bytes)}`;
    else if (files && folders) sum += `, ${V.fmt.bytes(bytes)} not counting folders`;
    box.innerHTML = `
      <div class="cr-sources-head">
        <h2 class="card-title">What to pack</h2>
        <button type="button" class="btn ghost small" data-act="clear">Clear</button>
      </div>
      <ul class="cr-list" aria-label="Items to pack">${rows}</ul>
      <div class="cr-sources-foot">
        <span class="muted num cr-sum">${esc(sum)}</span>
        <span class="cr-foot-btns">
          <button type="button" class="btn ghost small" data-act="files">${V.icon('plus')}<span>Add files</span></button>
          <button type="button" class="btn ghost small" data-act="folder">${V.icon('folder')}<span>Add a folder</span></button>
        </span>
      </div>
      ${missing ? `<p class="status warning cr-missing">${V.icon('warn')}<span>${V.fmt.num(missing)} ${missing === 1 ? 'item was' : 'items were'} not found. Remove ${missing === 1 ? 'it' : 'them'} to continue.</span></p>` : ''}`;
  }

  /* ------------------------------------------------------------------ settings sync */
  function sync() {
    if (!root) return;
    const f = FMT[prefs.format];
    for (const b of $$('.cr-fmt', root)) {
      const on = b.dataset.fmt === prefs.format;
      b.setAttribute('aria-checked', String(on));
      b.tabIndex = on ? 0 : -1;
      b.classList.toggle('on', on);
    }
    for (const b of $$('#crLevel button', root)) {
      const on = b.dataset.level === prefs.level;
      b.classList.toggle('on', on);
      b.setAttribute('aria-pressed', String(on));
    }
    const isV = f.id === 'vzip';
    $('#crCodecBlock', root).hidden = !isV;
    $('#crLevelBlock', root).hidden = isV && prefs.codec !== 'zstd';
    for (const b of $$('#crCodec button', root)) { const on = b.dataset.codec === prefs.codec; b.classList.toggle('on', on); b.setAttribute('aria-pressed', String(on)); }
    $('#crCodecNote', root).textContent = CODECS.find((c) => c.id === prefs.codec).note;
    const enc = isV && !!st.password;
    $('#crEncBlock', root).hidden = !enc;
    for (const b of $$('#crAead [data-aead]', root)) { const on = b.dataset.aead === prefs.aead; b.classList.toggle('on', on); b.setAttribute('aria-checked', String(on)); }
    for (const b of $$('#crKdf button', root)) { const on = b.dataset.kdf === prefs.kdf; b.classList.toggle('on', on); b.setAttribute('aria-pressed', String(on)); }
    $('#crKdfNote', root).textContent = KDFS.find((k) => k.id === prefs.kdf).note;
    $('#crHide', root).checked = prefs.hideNames;
    $('#crLevelNote', root).textContent = LEVEL_NOTE[f.id][prefs.level];
    $('#crSmartBlock', root).hidden = f.id !== 'zip';
    $('#crSmart', root).checked = prefs.smart;
    syncPassword();
    syncCreate();
    $('#crForm', root).classList.toggle('cr-busy', st.busy);
    $('#crSources', root).classList.toggle('cr-busy', st.busy);
    $('#crForm', root).hidden = !!st.result;
    $('#crResult', root).hidden = !st.result;
    if (st.result) renderResult();
  }

  function syncPassword() {
    const f = FMT[prefs.format];
    const pw = $('#crPw', root);
    const eye = $('#crEye', root);
    pw.disabled = !f.pw;
    eye.disabled = !f.pw;
    pw.type = st.showPw ? 'text' : 'password';
    eye.innerHTML = V.icon(st.showPw ? 'eyeOff' : 'eye');
    eye.setAttribute('aria-label', st.showPw ? 'Hide password' : 'Show password');
    pw.placeholder = f.pw ? 'No password' : 'Not available for this format';
    const help = $('#crPwHelp', root);
    const bar = $('#crStrength', root);
    if (!f.pw) {
      help.textContent = "TAR archives can't have a password. Choose ZIP or 7z to protect the files.";
      bar.hidden = true;
      return;
    }
    const s = strength(st.password);
    if (s) {
      bar.hidden = false;
      const icon = s.level === 1 ? 'warn' : 'check';
      const cls = s.level === 1 ? 'warning' : s.level === 3 ? 'good' : '';
      bar.innerHTML = `
        <span class="cr-meter" aria-hidden="true">${[1, 2, 3].map((i) => `<i class="${i <= s.level ? 'on l' + s.level : ''}"></i>`).join('')}</span>
        <span class="status ${cls} cr-str-label">${V.icon(icon)}<span>${esc(s.label)}</span></span>
        <span class="muted cr-str-hint">${esc(s.hint)}</span>`;
    } else bar.hidden = true;
    $('#crEncBlock', root).hidden = !(f.id === 'vzip' && st.password);
    let t = 'Uses AES-256. Without the password nobody can open the files.';
    if (f.id === 'vzip') t = st.password ? 'Without the password nobody can open this archive. VaultZip cannot recover it for you.' : 'Add a password to lock the archive. Leave it empty for no encryption.';
    if (f.id === '7z') t += ' File contents are encrypted; file names stay visible.';
    if (f.id === 'zip' && st.password) t += ' Encrypted zips are packed one file at a time.';
    help.textContent = t;
  }

  function syncCreate() {
    const btn = $('#crCreate', root);
    const hint = $('#crCreateHint', root);
    const hasMissing = st.sources.some((s) => s.missing);
    const pending = st.sources.some((s) => s.isDir === null && !s.missing);
    btn.disabled = !st.sources.length || st.busy || hasMissing || pending || !st.out.trim();
    hint.textContent = !st.sources.length ? 'Add at least one file or folder to continue.' : hasMissing ? 'Remove the items that were not found.' : '';
    $('#crExists', root).hidden = !st.exists || !st.out.trim();
  }

  /* ------------------------------------------------------------------ output exists check */
  function scheduleExists() {
    clearTimeout(existsTimer);
    const token = ++existsToken;
    st.exists = false;
    syncCreate();
    const p = normalizedOut();
    if (!p) return;
    existsTimer = setTimeout(async () => {
      const exists = await checkExists(p);
      if (token !== existsToken) return;
      st.exists = exists;
      syncCreate();
    }, 250);
  }
  async function checkExists(p) {
    try {
      const r = await V.call('path_info', { path: p });
      return Array.isArray(r) && !r[0] && Number(r[1]) > 0;
    } catch { return false; }
  }

  /* ------------------------------------------------------------------ create */
  async function createArchive() {
    if (st.busy || !st.sources.length) return;
    const out = normalizedOut();
    if (!out) { V.toast('Choose where to save the archive.', 'warning'); return; }
    if (st.sources.some((s) => s.missing)) { V.toast('Some items were not found. Remove them and try again.', 'warning'); return; }
    const name = baseOf(out);
    if (await checkExists(out)) {
      const ok = await V.confirm({
        title: 'Replace the existing file?',
        text: `${name} already exists in that folder. Creating the archive will replace it.`,
        okLabel: 'Replace',
        danger: true,
      });
      if (!ok) return;
    }
    const f = FMT[prefs.format];
    const req = {
      sources: st.sources.map((s) => s.path),
      output: out,
      format: f.id,
      level: prefs.level,
    };
    if (f.pw && st.password) req.password = st.password;
    if (f.id === 'zip') req.smartStore = prefs.smart;
    if (f.id === 'vzip') {
      req.codec = prefs.codec;
      if (st.password) { req.aead = prefs.aead; req.kdf = prefs.kdf; req.encryptNames = prefs.hideNames; }
    }

    st.busy = true;
    showRun(true);
    sync();
    let report = null;
    try {
      report = await V.runJob('Creating', () => V.call('create_archive', { req }));
    } finally {
      st.busy = false;
      showRun(false);
    }
    if (!report) { sync(); return; }
    st.result = { report, name: baseOf(report.output || out) };
    const label = st.result.name;
    const errs = report.errors?.length || 0;
    const target = report.output || out;
    if (errs) V.toast(`Created ${label}, but ${V.fmt.num(errs)} ${errs === 1 ? 'item' : 'items'} couldn't be added.`, 'warning', { label: 'Show', onClick: () => V.call('reveal', { path: target }) });
    else V.toast(`Created ${label}: ${V.fmt.num(report.files)} ${report.files === 1 ? 'file' : 'files'}, ${V.fmt.bytes(report.bytes_out)}`, 'good', { label: 'Show', onClick: () => V.call('reveal', { path: target }) });
    sync();
  }

  function showRun(on) {
    $('#crRun', root).hidden = !on;
    $('#crCreate', root).closest('.cr-actions').hidden = on;
    if (on) {
      $('#crRunFill', root).style.width = '0';
      $('#crRunPct', root).textContent = '';
      $('#crRunDetail', root).textContent = 'Starting';
    }
  }

  function onProgress(p) {
    if (!st.busy || !root || !p) return;
    const pct = p.total > 0 ? Math.min(1, p.done / p.total) : 0;
    $('#crRunFill', root).style.width = `${(pct * 100).toFixed(1)}%`;
    $('#crRunPct', root).textContent = p.total > 0 ? V.fmt.pct(pct) : '';
    const parts = [];
    if (p.filesTotal) parts.push(`${V.fmt.num(p.filesDone)} of ${V.fmt.num(p.filesTotal)} files`);
    if (p.total > 0) parts.push(`${V.fmt.bytes(p.done)} of ${V.fmt.bytes(p.total)}`);
    const secs = Math.max(0.001, (p.elapsedMs || 0) / 1000);
    const speed = p.done / secs;
    const left = speed > 0 && p.total > p.done ? (p.total - p.done) / speed : 0;
    if (left > 1.5) parts.push(`${V.fmt.dur(left * 1000)} left`);
    $('#crRunDetail', root).textContent = parts.join(', ') || 'Working';
  }

  /* ------------------------------------------------------------------ result */
  function renderResult() {
    const { report, name } = st.result;
    const errs = report.errors || [];
    const bin = Number(report.bytes) || 0;
    const bout = Number(report.bytes_out) || 0;
    let line = `${V.fmt.bytes(bin)} packed into ${V.fmt.bytes(bout)}`;
    if (bin > 0 && bout > 0 && bout < bin) line += ` (${V.fmt.pct(1 - bout / bin)} smaller)`;
    line += ` in ${V.fmt.dur(report.ms)}`;
    const warn = errs.length || report.skipped;
    let notes = '';
    if (errs.length) {
      const first = errs[0];
      notes += `<p class="status warning cr-note">${V.icon('warn')}<span>${V.fmt.num(errs.length)} ${errs.length === 1 ? 'item' : 'items'} couldn't be added. First problem: ${esc(first.path)}: ${esc(first.error)}</span></p>`;
    }
    if (report.skipped) notes += `<p class="muted cr-note-plain">${V.fmt.num(report.skipped)} ${report.skipped === 1 ? 'item was' : 'items were'} skipped.</p>`;
    const box = $('#crResult', root);
    box.innerHTML = `
      <div class="cr-res-head">
        <span class="cr-res-ico ${warn ? 'warn' : ''}">${V.icon(warn ? 'warn' : 'check')}</span>
        <div class="cr-res-text">
          <p class="status ${warn ? 'warning' : 'good'} cr-res-status">${V.icon(warn ? 'warn' : 'check')}<span>${warn ? 'Created with problems' : 'Created'} ${esc(name)}</span></p>
          <p class="cr-res-line num">${esc(line)}</p>
          <p class="muted cr-res-path" title="${esc(report.output || '')}">${esc(report.output || '')}</p>
        </div>
      </div>
      ${notes}
      <div class="cr-res-btns">
        <button type="button" class="btn primary" id="crShow">${V.icon('folder')}<span>Show in folder</span></button>
        <button type="button" class="btn" id="crOpen">${V.icon('open')}<span>Open in VaultZip</span></button>
      </div>
      <div class="cr-res-more">
        <button type="button" class="btn ghost small" id="crAgain">Make another</button>
        <button type="button" class="btn ghost small" id="crTweak">Change settings</button>
      </div>`;
    const out = report.output;
    $('#crShow', box).addEventListener('click', () => { if (out) V.call('reveal', { path: out }); });
    $('#crOpen', box).addEventListener('click', () => { if (out) { V.S.password = st.password || null; V.openArchive(out); } });
    $('#crAgain', box).addEventListener('click', clearAll);
    $('#crTweak', box).addEventListener('click', () => { st.result = null; scheduleExists(); sync(); });
  }

  /* ------------------------------------------------------------------ view hooks */
  V.views.create = {
    mount,
    show() {
      if (!root) return;
      renderSources();
      sync();
    },
    hide() {},
  };
  V.create.addSources = (paths) => addSources(paths, true);
})();

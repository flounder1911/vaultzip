/* VaultZip Health view: verdict, findings, integrity test, SHA-256 fingerprint, properties. Class prefix hl-. */
(() => {
  'use strict';
  const $ = (s, r = document) => r.querySelector(s);
  const esc = (s) => V.esc(s);
  const CAP = 200; // rows shown per finding

  /* ------------------------------------------------------------------ constants */
  const BIDI = /[\u202a-\u202e\u2066-\u2069]/;
  const BAD_CH = /[<>:"|?*\u0000-\u001f]/;
  const RESERVED = /^(con|prn|aux|nul|com[1-9]|lpt[1-9])$/i;
  const ODD = /[\u0000-\u001f\u007f\u200e\u200f\u202a-\u202e\u2066-\u2069]/g;
  const LOCK = /PASSWORD_NEEDED|WRONG_PASSWORD/;
  const DANGER_EXT = new Set(['exe', 'scr', 'bat', 'cmd', 'com', 'js', 'vbs', 'ps1', 'lnk', 'hta', 'msi', 'jar']);
  const DECOY_TYPES = new Set(['doc', 'image', 'video', 'audio', 'archive']);
  const MB50 = 50 * 1024 * 1024;
  const GB1 = 1024 * 1024 * 1024;
  const DATE_1980 = 315532800;

  const LV = {
    critical: { icon: 'danger', label: 'Critical' },
    warning: { icon: 'warn', label: 'Warning' },
    info: { icon: 'info', label: 'Note' },
    good: { icon: 'check', label: 'Good' },
  };
  const statusCls = (lvl) => (lvl === 'info' ? 'status hl-info' : `status ${lvl}`);
  const pl = (n, one, many) => (n === 1 ? one : many);
  const num = (n) => V.fmt.num(n);

  // Show hidden direction/control characters as visible code points.
  const disp = (s) => String(s ?? '').replace(ODD, (c) => `[U+${c.charCodeAt(0).toString(16).toUpperCase().padStart(4, '0')}]`);
  const splitPath = (p) => {
    const i = p.lastIndexOf('/');
    return i < 0 ? { name: p, dir: '' } : { name: p.slice(i + 1), dir: p.slice(0, i) };
  };

  /* ------------------------------------------------------------------ finding definitions (display order) */
  const DEFS = [
    {
      id: 'unsafe', lvl: 'critical', title: 'Paths that try to leave the folder', unit: ['entry', 'entries'], list: 'entries',
      text: () => 'These entries use ".." or an absolute path, so a careless tool could write them outside the folder you extract to. VaultZip never writes outside the destination: it skips entries with ".." or a drive letter, and puts other absolute paths inside the folder you extract to.',
      advice: "If you didn't expect this, don't trust where the archive came from, and don't extract it with other tools.",
    },
    {
      id: 'doubleext', lvl: 'critical', title: 'Programs disguised as documents', unit: ['file', 'files'], list: 'files',
      text: () => 'These names end like a document, picture or archive but really finish with a program extension, such as invoice.pdf.exe. Windows can hide the last part and show only invoice.pdf.',
      advice: "Don't open them. Extract only the files you need, or delete the archive if you don't know who sent it.",
    },
    {
      id: 'bidi', lvl: 'critical', title: 'Names that hide their real ending', unit: ['entry', 'entries'], list: 'entries',
      text: () => 'These names contain invisible direction-control characters that can reverse part of the name, so a program can look like a harmless file. They are shown here with their code points, for example [U+202E].',
      advice: "Don't open them. Ask whoever sent the archive why the names are built this way.",
    },
    {
      id: 'programs', lvl: 'warning', title: 'Programs and scripts', unit: ['file', 'files'], list: 'files',
      text: () => 'These run code when you open them. Only open them if you trust where this archive came from.',
      advice: "If you're unsure, scan them with Windows Security before you run anything.",
    },
    {
      id: 'bomb', lvl: 'warning', title: 'Could unpack to far more than it looks', unit: ['file', 'files'], list: 'files',
      text: (f, c) => {
        const parts = [];
        if (f.count) parts.push(`${num(f.count)} ${pl(f.count, 'file unpacks', 'files unpack')} to more than 1,000 times ${pl(f.count, 'its', 'their')} packed size and over 50 MB.`);
        if (f.whole) parts.push(`The archive is ${V.fmt.bytes(c.fileSize)} but unpacks to ${V.fmt.bytes(c.unpacked)}.`);
        return parts.join(' ');
      },
      advice: 'Check that the drive has room before you extract everything, or extract only the files you need.',
    },
    {
      id: 'links', lvl: 'warning', title: 'Symbolic links', unit: ['link', 'links'], list: 'links',
      text: () => "These point to another location instead of holding data. VaultZip doesn't create links when extracting, so it skips them and nothing is written outside the destination.",
    },
    {
      id: 'winnames', lvl: 'warning', title: "Names Windows can't use", unit: ['name', 'names'], list: 'entries',
      text: () => "Windows can't use these names as they are. VaultZip renames these when extracting. The contents are not changed.",
      advice: 'Check the extracted names if another program expects the originals.',
    },
    {
      id: 'encrypted', lvl: 'info', title: 'Password protected files', unit: ['file', 'files'], list: 'files',
      text: () => 'These files are encrypted. VaultZip asks for the password when you open, extract or test them.',
    },
    {
      id: 'dupes', lvl: 'info', title: 'Duplicate files', unit: ['copy', 'copies'], list: 'copies',
      text: (f) => `${num(f.count)} ${pl(f.count, 'file repeats', 'files repeat')} the content of another file (same size and checksum). The extra ${pl(f.count, 'copy takes', 'copies take')} ${V.fmt.bytes(f.wasted || 0)} once extracted.`,
      advice: 'Pick only the copies you need when you extract to save that space.',
    },
    {
      id: 'nested', lvl: 'info', title: 'Archives inside this archive', unit: ['archive', 'archives'], list: 'archives',
      text: () => "VaultZip doesn't unpack these automatically, and they aren't checked here.",
      advice: 'Open each one on its own to check it.',
    },
    {
      id: 'longpaths', lvl: 'info', title: 'Very long paths', unit: ['path', 'paths'], list: 'paths',
      text: () => 'Many Windows programs fail on paths longer than 260 characters, and the destination folder adds to these.',
      advice: 'Extract close to the top of a drive, for example C:\\Files, to leave room.',
    },
    {
      id: 'hidden', lvl: 'info', title: 'Hidden or system files', unit: ['file', 'files'], list: 'files',
      text: () => "These are marked hidden or system. Explorer won't show them unless you turn on hidden items.",
    },
    {
      id: 'dates', lvl: 'info', title: 'Dates that look wrong', unit: ['file', 'files'], list: 'files',
      text: () => 'These files have a date before 1980 or in the future. Some archive tools store placeholder dates.',
    },
    {
      id: 'empty', lvl: 'info', title: 'Empty files', unit: ['file', 'files'], list: 'files',
      text: () => 'These files have no content. They are often placeholders, such as .gitkeep or empty logs.',
    },
    {
      id: 'hosts', lvl: 'info', title: 'Made on several systems', unit: ['system', 'systems'], list: 'systems',
      text: () => 'The entries were created on different systems. That is normal for archives that were repacked, but permissions and names can differ between them.',
    },
  ];

  /* ------------------------------------------------------------------ analysis (one pass) */
  const winIssue = (name) => {
    if (BAD_CH.test(name)) return "Has a character Windows can't use";
    const last = name.charCodeAt(name.length - 1);
    if (last === 46 || last === 32) return 'Ends with a dot or space';
    const dot = name.indexOf('.');
    const stem = dot < 0 ? name : name.slice(0, dot);
    if (stem.length <= 9 && RESERVED.test(stem.trimEnd())) return 'Reserved Windows name';
    return '';
  };

  const hasHiddenEnding = (name) => {
    // "invoice.pdf.exe", also "invoice.pdf   .exe" and a trailing dot or space after the real extension.
    let end = name.length;
    while (end > 0 && (name.charCodeAt(end - 1) === 46 || name.charCodeAt(end - 1) === 32)) end--;
    const i = name.lastIndexOf('.', end - 1);
    if (i < 1) return false;
    if (!DANGER_EXT.has(name.slice(i + 1, end).toLowerCase())) return false;
    let rest = name.slice(0, i);
    rest = rest.trimEnd();
    const j = rest.lastIndexOf('.');
    if (j < 0) return false;
    const prev = rest.slice(j + 1).trim().toLowerCase();
    if (!prev) return false;
    return DECOY_TYPES.has(V.types.of(`x.${prev}`, false).key);
  };

  function analyze(a) {
    const t0 = performance.now();
    const now = Date.now() / 1000;
    const F = {};
    for (const d of DEFS) F[d.id] = { ...d, count: 0, items: [], wasted: 0, whole: false };
    const hit = (f, p, d) => {
      f.count++;
      if (f.items.length < CAP) f.items.push([p, typeof d === 'function' ? d() : d || '']);
    };
    const hosts = new Map();
    const methods = new Map();
    const seen = new Set();
    const ents = a.entries || [];
    let files = 0, dirs = 0, unpacked = 0, oldest = null, newest = null;

    for (let i = 0; i < ents.length; i++) {
      const e = ents[i];
      const p = e.p;
      const isDir = !!e.d;
      const hostKey = !e.h ? 'Unknown' : e.h === 'Dos' ? 'Windows' : e.h;
      hosts.set(hostKey, (hosts.get(hostKey) || 0) + 1);

      if (e.u) hit(F.unsafe, p);
      if (BIDI.test(p)) hit(F.bidi, p);
      const slash = p.lastIndexOf('/');
      const name = slash < 0 ? p : p.slice(slash + 1);
      if (!e.u) {
        const why = winIssue(name);
        if (why) hit(F.winnames, p, why);
      }
      if (p.length > 240) hit(F.longpaths, p, () => `${num(p.length)} characters`);

      if (isDir) { dirs++; continue; }
      files++;
      const size = e.s || 0;
      unpacked += size;

      if (e.l) { hit(F.links, p); continue; }
      if (e.e) hit(F.encrypted, p);
      const ty = V.types.of(name, false).key;
      if (ty === 'program') hit(F.programs, p);
      else if (ty === 'archive') hit(F.nested, p);
      if (hasHiddenEnding(name)) hit(F.doubleext, p);

      if (e.c > 0 && size > MB50 && size / e.c > 1000) hit(F.bomb, p, () => `${num(Math.round(size / e.c))} times its packed size`);

      if (size > 0 && e.r != null) {
        const key = `${size}:${e.r}`;
        if (seen.has(key)) { hit(F.dupes, p, () => V.fmt.bytes(size)); F.dupes.wasted += size; } else seen.add(key);
      }
      if (size === 0) hit(F.empty, p);

      const hs = (e.h || '').toLowerCase();
      if ((hs === 'dos' || hs === 'windows') && ((e.a || 0) & 6)) {
        const at = e.a || 0;
        hit(F.hidden, p, (at & 2) && (at & 4) ? 'Hidden and system' : (at & 2) ? 'Hidden' : 'System');
      }
      if (e.t != null) {
        if (oldest == null || e.t < oldest) oldest = e.t;
        if (newest == null || e.t > newest) newest = e.t;
        if (e.t > now + 172800 || e.t < DATE_1980) hit(F.dates, p, () => V.fmt.date(e.t));
      }
      if (e.m) methods.set(e.m, (methods.get(e.m) || 0) + 1);
    }

    const fileSize = a.file_size || 0;
    if (fileSize > 0 && unpacked / fileSize > 100 && unpacked > GB1) F.bomb.whole = true;
    if (hosts.size > 1) {
      const rows = [...hosts.entries()].sort((x, y) => y[1] - x[1]);
      F.hosts.count = rows.length;
      F.hosts.items = rows.map(([k, c]) => [k, `${num(c)} ${pl(c, 'entry', 'entries')}`, 'text']);
    }

    const ctx = { fileSize, unpacked };
    const findings = [];
    for (const d of DEFS) {
      const f = F[d.id];
      if (f.count > 0 || f.whole) {
        f.textOut = f.text(f, ctx);
        if (f.id === 'bomb' && !f.count) f.countText = 'Whole archive';
        findings.push(f);
      }
    }
    const level = findings.some((f) => f.lvl === 'critical') ? 'critical' : findings.some((f) => f.lvl === 'warning') ? 'warning' : 'good';
    return {
      ms: performance.now() - t0, entries: ents.length, files, dirs, unpacked, oldest, newest,
      methods: [...methods.entries()].sort((x, y) => y[1] - x[1]),
      hosts: [...hosts.keys()], findings, level,
    };
  }

  /* ------------------------------------------------------------------ state */
  const st = {
    root: null, arch: null, analysis: null, pending: false, timer: 0, gen: 0,
    test: { state: 'idle' }, hash: null, hashBusy: false, hashErr: '',
  };

  /* ------------------------------------------------------------------ rendering: empty + verdict */
  function renderNoArchive() {
    const r = st.root;
    r.classList.add('hl-noarch');
    $('#hlVerdict', r).innerHTML = `<div class="empty card"><h3>No archive open</h3><p>Open an archive to check it for unsafe paths, disguised files and damage.</p><button class="btn primary" id="hlOpen" type="button">Open an archive</button></div>`;
    $('#hlFindings', r).innerHTML = '';
  }

  function renderVerdictLoading() {
    $('#hlVerdict', st.root).innerHTML = `<section class="hl-verdict card good" aria-busy="true"><div class="hl-vicon">${V.icon('shield')}</div><div class="hl-vtext"><h2 class="hl-vhead">Checking this archive</h2><p class="hl-vsub muted">Looking at every entry.</p></div></section>`;
    $('#hlFindings', st.root).innerHTML = '';
  }

  const VERDICT = {
    critical: ['Be careful with this archive', 'It contains files built to trick you or to write outside the folder.'],
    warning: ['A few things to check', 'Nothing is necessarily wrong, but look at these before opening files.'],
    good: ['Looks clean', 'No disguised files, unsafe paths or oddities found.'],
  };

  function renderVerdict() {
    const an = st.analysis;
    const lvl = an.level;
    const [head, sub0] = VERDICT[lvl];
    const sub = an.entries === 0 ? 'This archive is empty, so there is nothing to check.' : sub0;
    const counts = ['critical', 'warning', 'info']
      .map((k) => [k, an.findings.filter((f) => f.lvl === k).length])
      .filter((x) => x[1] > 0)
      .map(([k, n]) => `<span class="chip">${n} ${k === 'info' ? pl(n, 'note', 'notes') : k}</span>`)
      .join('');
    $('#hlVerdict', st.root).innerHTML = `
      <section class="hl-verdict card ${lvl}" aria-labelledby="hlVhead">
        <div class="hl-vicon">${V.icon(LV[lvl].icon)}</div>
        <div class="hl-vtext">
          <div class="${statusCls(lvl)}">${V.icon(LV[lvl].icon)}<span>${LV[lvl].label}</span></div>
          <h2 class="hl-vhead" id="hlVhead">${esc(head)}</h2>
          <p class="hl-vsub">${esc(sub)}</p>
          <p class="hl-vmeta faint">Checked ${num(an.entries)} ${pl(an.entries, 'entry', 'entries')} in ${V.fmt.dur(an.ms)}.</p>
          ${counts ? `<div class="hl-chips">${counts}</div>` : ''}
        </div>
      </section>`;
  }

  /* ------------------------------------------------------------------ rendering: findings */
  function rowHtml(fid, i, it) {
    if (it[2] === 'text') {
      return `<div class="hl-row static"><span class="hl-pname">${esc(it[0])}</span><span class="hl-det">${esc(it[1])}</span></div>`;
    }
    const { name, dir } = splitPath(it[0]);
    const full = disp(it[0]);
    return `<button type="button" class="hl-row" data-f="${fid}" data-i="${i}" data-tip="${esc(full)}" aria-label="Show ${esc(disp(name))} in the file list">
      <span class="hl-pname">${esc(disp(name))}</span><span class="hl-pdir">${dir ? esc(disp(dir)) : ''}</span>${it[1] ? `<span class="hl-det">${esc(it[1])}</span>` : ''}</button>`;
  }

  function listHtml(f) {
    const rows = f.items.map((it, i) => rowHtml(f.id, i, it)).join('');
    const more = f.count > f.items.length && f.items[0] && f.items[0][2] !== 'text'
      ? `<div class="hl-more">and ${num(f.count - f.items.length)} more</div>` : '';
    return `<div class="hl-list" role="list">${rows}${more}</div>`;
  }

  function findingHtml(f) {
    const lv = LV[f.lvl];
    const open = f.lvl === 'critical' && f.items.length > 0;
    const cnt = f.countText || `${num(f.count)} ${pl(f.count, f.unit[0], f.unit[1])}`;
    const hasList = f.items.length > 0;
    return `
      <article class="card hl-find ${f.lvl}" data-id="${f.id}">
        <div class="hl-fhead">
          <span class="hl-ficon">${V.icon(lv.icon)}</span>
          <div class="hl-fmain">
            <div class="${statusCls(f.lvl)}"><span>${lv.label}</span></div>
            <h3 class="hl-ftitle">${esc(f.title)}</h3>
          </div>
          <span class="chip hl-count">${esc(cnt)}</span>
        </div>
        <p class="hl-ftext">${esc(f.textOut)}</p>
        ${f.advice ? `<p class="hl-fadvice muted">${esc(f.advice)}</p>` : ''}
        ${hasList ? `<button type="button" class="btn small hl-toggle" aria-expanded="${open}" aria-controls="hl-list-${f.id}"><span class="hl-chev">${V.icon('chevron')}</span><span class="hl-tlabel">${open ? 'Hide' : 'Show'} ${esc(f.list)}</span></button>` : ''}
        <div class="hl-listbox" id="hl-list-${f.id}">${open ? listHtml(f) : ''}</div>
      </article>`;
  }

  function renderFindings() {
    const an = st.analysis;
    const box = $('#hlFindings', st.root);
    if (!an.findings.length) {
      box.innerHTML = `<h2 class="section-title">Findings</h2>
        <article class="card hl-find good"><div class="hl-fhead"><span class="hl-ficon">${V.icon('check')}</span><div class="hl-fmain"><div class="status good"><span>Good</span></div><h3 class="hl-ftitle">Nothing suspicious found</h3></div></div>
        <p class="hl-ftext">${an.entries === 0 ? 'There are no entries in this archive.' : 'Every path, name and file type looked ordinary.'}</p></article>`;
      return;
    }
    box.innerHTML = `<h2 class="section-title">Findings</h2>${an.findings.map(findingHtml).join('')}`;
  }

  /* ------------------------------------------------------------------ integrity test */
  const reveal = (p) => { V.files?.reveal?.(p); };

  function resultHtml(rep) {
    const errs = rep.errors || [];
    const locked = errs.filter((e) => LOCK.test(String(e.error || '')));
    const bad = errs.filter((e) => !LOCK.test(String(e.error || '')));
    st.test.bad = bad;
    let out = '';
    const took = V.fmt.dur(rep.ms);
    const checked = rep.bytes > 0 ? `Checked ${V.fmt.bytes(rep.bytes)} in ${took}.` : `Finished in ${took}.`;
    const skipped = rep.skipped > 0 ? ` ${num(rep.skipped)} skipped.` : '';

    if (bad.length) {
      const n = bad.length;
      const rows = bad.slice(0, CAP).map((e, i) => {
        const { name, dir } = splitPath(String(e.path || ''));
        return `<button type="button" class="hl-row" data-t="${i}" data-tip="${esc(disp(e.path))}" aria-label="Show ${esc(disp(name))} in the file list">
          <span class="hl-pname">${esc(disp(name))}</span><span class="hl-pdir">${esc(disp(dir))}</span><span class="hl-det">${esc(disp(e.error || 'Unreadable'))}</span></button>`;
      }).join('');
      out += `<div class="hl-result">
        <div class="status critical hl-rhead">${V.icon('danger')}<span>${num(n)} ${pl(n, 'file is', 'files are')} damaged</span></div>
        <p class="muted hl-p">Their contents don't match the checksums stored in the archive, or the data can't be read. Download or copy the archive again, and compare its fingerprint with the original below. ${esc(checked)}${esc(skipped)}</p>
        <div class="hl-list" role="list">${rows}${n > CAP ? `<div class="hl-more">and ${num(n - CAP)} more</div>` : ''}</div>
      </div>`;
    }
    if (locked.length) {
      const n = locked.length;
      const wrong = locked.some((e) => /WRONG_PASSWORD/.test(String(e.error)));
      out += `<div class="hl-result">
        <div class="status warning hl-rhead">${V.icon('lock')}<span>${num(n)} ${pl(n, 'file is', 'files are')} locked</span></div>
        <p class="muted hl-p">${wrong ? "The password you entered didn't work for " + pl(n, 'this file', 'these files') + '.' : 'VaultZip needs the password to check ' + pl(n, 'this file', 'these files') + '.'} ${pl(n, 'It was', 'They were')} not tested. ${bad.length ? '' : 'Everything else was checked. '}${bad.length ? '' : esc(checked) + esc(skipped)}</p>
        <button type="button" class="btn small" id="hlUnlock" data-wrong="${wrong ? 1 : 0}">${V.icon('unlock')}<span>${wrong ? 'Try another password' : 'Enter password'}</span></button>
      </div>`;
    }
    if (!bad.length && !locked.length) {
      const files = rep.files || V.S.root?.files || 0;
      const head = files === 0 ? 'There are no files to check' : files === 1 ? '1 file is intact' : `All ${num(files)} files are intact`;
      out += `<div class="hl-result">
        <div class="status good hl-rhead">${V.icon('check')}<span>${head}</span></div>
        <p class="muted hl-p">${esc(checked)}${esc(skipped)} Every file matched its stored checksum.</p>
      </div>`;
    }
    return out;
  }

  function renderTest() {
    const el = $('#hlTest', st.root);
    if (!el) return;
    const t = st.test;
    let h = `<h2 class="card-title">Check for damage</h2>
      <p class="muted hl-p">Reads every file and compares it with its stored checksum. Nothing is written to disk.</p>`;
    if (t.state === 'running') {
      h += `<div class="hl-run">
        <div class="progress" role="progressbar" aria-label="Test progress" aria-valuemin="0" aria-valuemax="100" aria-valuenow="0" id="hlProg"><i id="hlProgFill"></i></div>
        <div class="hl-runrow"><span class="muted" id="hlProgText">Starting</span><button type="button" class="btn ghost small" id="hlCancel">Cancel</button></div>
      </div>`;
    } else {
      h += `<div class="hl-actions"><button type="button" class="btn primary" id="hlRun">${V.icon('test')}<span>${t.state === 'done' ? 'Run test again' : 'Run test'}</span></button></div>`;
      if (t.note) h += `<p class="muted hl-p">${esc(t.note)}</p>`;
      if (t.state === 'done') h += `<div aria-live="polite">${resultHtml(t.report)}</div>`;
    }
    el.innerHTML = h;
  }

  async function runTest(opts = {}) {
    const a = V.S.archive;
    if (!a || st.test.state === 'running') return null;
    const gen = st.gen;
    const prev = st.test;
    st.test = { state: 'running' };
    renderTest();
    let prompt = opts.prompt || null;
    let report = null;
    try {
      report = await V.runJob('Checking for damage', async () => {
        if (prompt) { const m = prompt; prompt = null; throw m; } // makes core ask for the password first
        return V.call('test_archive', { path: a.path, password: V.S.password });
      });
    } catch (err) {
      report = null;
    }
    if (gen !== st.gen) return null;
    if (!report) {
      st.test = prev.state === 'done' ? prev : { state: 'idle', note: "The test didn't finish. Nothing was changed. Run it again when you're ready." };
      renderTest();
      return null;
    }
    st.test = { state: 'done', report };
    renderTest();
    $('#hlRun', st.root)?.focus({ preventScroll: true });
    return report;
  }

  function onProgress(p) {
    if (st.test.state !== 'running' || !p) return;
    const fill = $('#hlProgFill', st.root);
    if (!fill) return;
    const pct = p.total > 0 ? Math.min(1, p.done / p.total) : 0;
    fill.style.width = `${(pct * 100).toFixed(1)}%`;
    $('#hlProg', st.root)?.setAttribute('aria-valuenow', String(Math.round(pct * 100)));
    const parts = [V.fmt.pct(pct)];
    if (p.filesTotal) parts.push(`${num(p.filesDone)} of ${num(p.filesTotal)} files`);
    const txt = $('#hlProgText', st.root);
    if (txt) txt.textContent = parts.join(', ');
  }

  /* ------------------------------------------------------------------ fingerprint */
  function renderHashShell() {
    const el = $('#hlHash', st.root);
    el.innerHTML = `
      <h2 class="card-title">Fingerprint</h2>
      <p class="muted hl-p">The SHA-256 of the archive file. If the place you downloaded it from lists a hash, compare it to confirm the file wasn't changed or damaged.</p>
      <div class="hl-hashbox">
        <div class="hl-hash hl-sel" id="hlHashOut"></div>
        <div class="hl-actions">
          <button type="button" class="btn primary" id="hlCompute">Compute</button>
          <button type="button" class="btn" id="hlCopy" disabled>${V.icon('copy')}<span>Copy</span></button>
        </div>
      </div>
      <label class="field hl-cmp"><span>Paste a hash to compare</span>
        <input class="input mono" id="hlCmp" type="text" spellcheck="false" autocomplete="off" placeholder="Paste the SHA-256 from the download page"></label>
      <div class="hl-cmpstat" id="hlCmpStat" aria-live="polite"></div>`;
    updateHash();
  }

  const normHash = (s) => s.replace(/^\s*sha-?256\s*[:=]?\s*/i, '').replace(/[\s:-]/g, '').toLowerCase();

  function updateHash() {
    const root = st.root;
    const out = $('#hlHashOut', root);
    if (!out) return;
    const btn = $('#hlCompute', root);
    const copy = $('#hlCopy', root);
    if (st.hash) {
      const groups = st.hash.toLowerCase().match(/.{1,8}/g) || [st.hash];
      out.innerHTML = groups.map((g) => `<span class="hl-hg mono">${esc(g)}</span>`).join('');
      out.setAttribute('aria-label', `SHA-256 ${st.hash}`);
      btn.textContent = 'Compute again';
      copy.disabled = false;
    } else if (st.hashBusy) {
      out.innerHTML = '<span class="muted">Reading the whole file. This can take a while for large archives.</span>';
      copy.disabled = true;
    } else {
      out.innerHTML = `<span class="faint">${esc(st.hashErr || 'Not computed yet. This reads the whole file once.')}</span>`;
      btn.textContent = 'Compute';
      copy.disabled = true;
    }
    if (st.hashBusy) btn.textContent = 'Computing';
    btn.disabled = st.hashBusy;
    updateCompare();
  }

  function updateCompare() {
    const stat = $('#hlCmpStat', st.root);
    const inp = $('#hlCmp', st.root);
    if (!stat || !inp) return;
    const n = normHash(inp.value);
    if (!n) { stat.innerHTML = ''; return; }
    if (!st.hash) { stat.innerHTML = '<span class="muted">Compute the fingerprint first. It is compared as you type.</span>'; return; }
    const h = st.hash.toLowerCase();
    if (n === h) {
      stat.innerHTML = `<div class="status good hl-cres">${V.icon('check')}<span>Matches</span></div><p class="muted hl-p">The file is exactly the one that hash describes.</p>`;
    } else if (n.length < h.length && h.startsWith(n)) {
      stat.innerHTML = `<span class="muted">Matches so far, ${num(n.length)} of ${num(h.length)} characters.</span>`;
    } else {
      stat.innerHTML = `<div class="status critical hl-cres">${V.icon('danger')}<span>Doesn't match</span></div><p class="muted hl-p">The file differs from that hash. Download it again from the original source.</p>`;
    }
  }

  async function computeHash() {
    const a = V.S.archive;
    if (!a || st.hashBusy) return;
    const gen = st.gen;
    st.hashBusy = true; st.hashErr = '';
    updateHash();
    const h = await V.runJob('Computing fingerprint', () => V.call('hash_archive', { path: a.path }), { quietProgress: true });
    if (gen !== st.gen) return;
    st.hashBusy = false;
    if (h) st.hash = String(h).trim(); else st.hashErr = "The fingerprint wasn't computed. Try again.";
    updateHash();
  }

  async function copyText(t) {
    try { await navigator.clipboard.writeText(t); return true; } catch (e) { /* fall through */ }
    try {
      const ta = document.createElement('textarea');
      ta.value = t; ta.style.cssText = 'position:fixed;opacity:0;left:-999px';
      document.body.append(ta); ta.select();
      const ok = document.execCommand('copy');
      ta.remove();
      return ok;
    } catch (e) { return false; }
  }

  /* ------------------------------------------------------------------ properties */
  function renderProps() {
    const el = $('#hlProps', st.root);
    const a = V.S.archive;
    const an = st.analysis;
    const root = V.S.root;
    const yn = (b) => (b ? 'Yes' : 'No');
    const row = (k, v) => `<dt>${esc(k)}</dt><dd>${v}</dd>`;
    const dash = '<span class="faint">—</span>';
    const size = a.file_size || 0;
    const sizeTxt = size < 1024 ? V.fmt.bytes(size) : `${V.fmt.bytes(size)} (${num(size)} bytes)`;
    const known = V.S.packedKnown;
    let packed, saved = dash;
    if (!known) packed = '<span class="muted">Not stored for this format</span>';
    else if (root.unknown) packed = `At least ${V.fmt.bytes(root.packed)} <span class="faint">(some files don't store it)</span>`;
    else {
      packed = V.fmt.bytes(root.packed);
      if (root.size > 0) saved = `${V.fmt.pct(Math.max(0, 1 - root.packed / root.size))} (${V.fmt.bytes(Math.max(0, root.size - root.packed))})`;
    }
    const methods = an.methods.length
      ? an.methods.slice(0, 6).map(([m, c]) => `${esc(m)} (${num(c)})`).join(', ') + (an.methods.length > 6 ? `, and ${an.methods.length - 6} more` : '')
      : dash;
    const comment = (a.comment || '').trim();
    const notes = a.notes || [];
    el.innerHTML = `
      <h2 class="card-title">Properties</h2>
      <dl class="kv hl-kv">
        ${row('Format', esc(a.format))}
        ${row('File', `<span class="hl-filerow"><span class="hl-filepath" data-tip="${esc(a.path)}">${esc(a.path)}</span><button type="button" class="btn small" id="hlShow">${V.icon('folder')}<span>Show in folder</span></button></span>`)}
        ${row('Archive size', esc(sizeTxt))}
        ${row('Entries', num(an.entries))}
        ${row('Files', num(root.files))}
        ${row('Folders', num(root.folders))}
        ${row('Unpacked', V.fmt.bytes(root.size))}
        ${row('Packed', packed)}
        ${row('Saved', saved)}
        ${row('Solid', yn(a.solid))}
        ${row('Encrypted names', yn(a.encrypted_headers))}
        ${row('Multi-part', yn(a.multi_volume))}
        ${row('Recovery record', yn(a.recovery_record))}
        ${row('Made on', an.hosts.length ? esc(an.hosts.join(', ')) : dash)}
        ${row('Oldest file', an.oldest != null ? esc(V.fmt.date(an.oldest)) : dash)}
        ${row('Newest file', an.newest != null ? esc(V.fmt.date(an.newest)) : dash)}
        ${row('Methods', methods)}
        ${row('Read in', a.list_ms != null ? V.fmt.dur(a.list_ms) : dash)}
        ${row('Comment', comment ? `<div class="hl-comment hl-sel" tabindex="0" role="region" aria-label="Archive comment">${esc(comment)}</div>` : '<span class="faint">None</span>')}
      </dl>
      ${notes.length ? `<ul class="hl-notes">${notes.map((n) => `<li><span class="hl-nicon">${V.icon('info')}</span><span>${esc(n)}</span></li>`).join('')}</ul>` : ''}`;
  }

  function renderAnalysis() {
    st.pending = false;
    st.root.classList.remove('hl-noarch');
    renderVerdict();
    renderFindings();
    renderProps();
  }

  /* ------------------------------------------------------------------ lifecycle */
  function ensure() {
    const r = st.root;
    if (!r) return;
    const a = V.S.archive;
    if (!a) {
      st.gen++; st.arch = null; st.analysis = null; st.pending = false;
      clearTimeout(st.timer);
      st.test = { state: 'idle' }; st.hash = null; st.hashBusy = false; st.hashErr = '';
      renderNoArchive();
      return;
    }
    if (st.arch === a && (st.analysis || st.pending)) return;
    st.gen++;
    st.arch = a; st.analysis = null; st.pending = true;
    st.test = { state: 'idle' }; st.hash = null; st.hashBusy = false; st.hashErr = '';
    r.classList.remove('hl-noarch');
    renderVerdictLoading();
    $('#hlProps', r).innerHTML = '';
    renderTest();
    renderHashShell();
    const gen = st.gen;
    clearTimeout(st.timer);
    st.timer = setTimeout(() => {
      if (gen !== st.gen || V.S.archive !== a) return;
      try {
        st.analysis = analyze(a);
        renderAnalysis();
      } catch (e) {
        console.error('health analyze', e);
        st.pending = false;
        $('#hlVerdict', r).innerHTML = `<div class="empty card"><h3>Couldn't check this archive</h3><p>Something unexpected went wrong while reading its entries. Close the archive and open it again.</p></div>`;
      }
    }, 20);
  }

  function mount(section) {
    section.innerHTML = `
      <div class="hl-root hl-noarch">
        <div id="hlVerdict"></div>
        <section id="hlFindings" class="hl-findings" aria-label="Findings"></section>
        <div class="hl-pair">
          <section class="card hl-card" id="hlTest" aria-label="Check for damage"></section>
          <section class="card hl-card" id="hlHash" aria-label="Fingerprint"></section>
        </div>
        <section class="card hl-card hl-props" id="hlProps" aria-label="Properties"></section>
      </div>`;
    st.root = $('.hl-root', section);
    const r = st.root;

    r.addEventListener('click', (e) => {
      const t = e.target;
      let b;
      if ((b = t.closest('.hl-row[data-f]'))) {
        const f = st.analysis?.findings.find((x) => x.id === b.dataset.f);
        const it = f?.items[Number(b.dataset.i)];
        if (it) reveal(it[0]);
      } else if ((b = t.closest('.hl-row[data-t]'))) {
        const er = st.test.bad?.[Number(b.dataset.t)];
        if (er) reveal(er.path);
      } else if ((b = t.closest('.hl-toggle'))) {
        const card = b.closest('.hl-find');
        const f = st.analysis?.findings.find((x) => x.id === card.dataset.id);
        const box = $('.hl-listbox', card);
        const open = b.getAttribute('aria-expanded') === 'true';
        if (open) box.innerHTML = ''; else if (f) box.innerHTML = listHtml(f);
        b.setAttribute('aria-expanded', String(!open));
        $('.hl-tlabel', b).textContent = `${open ? 'Show' : 'Hide'} ${f ? f.list : ''}`;
      } else if (t.closest('#hlRun')) runTest();
      else if (t.closest('#hlCancel')) V.call('cancel_job');
      else if ((b = t.closest('#hlUnlock'))) runTest({ prompt: b.dataset.wrong === '1' ? 'WRONG_PASSWORD' : 'PASSWORD_NEEDED' });
      else if (t.closest('#hlCompute')) computeHash();
      else if (t.closest('#hlCopy')) {
        if (st.hash) copyText(st.hash.toLowerCase()).then((ok) => V.toast(ok ? 'Fingerprint copied' : "Couldn't copy. Select the hash and copy it by hand.", ok ? 'good' : 'warning'));
      } else if (t.closest('#hlShow')) {
        if (V.S.archive) V.call('reveal', { path: V.S.archive.path });
      } else if (t.closest('#hlOpen')) V.pickAndOpen?.();
    });
    r.addEventListener('input', (e) => { if (e.target.id === 'hlCmp') updateCompare(); });

    V.on('job-progress', onProgress);
    V.on('archive-opened', () => {
      st.arch = null; st.analysis = null; st.pending = false;
      if (V.S.view === 'health') ensure();
    });
    V.on('archive-closed', () => ensure());
    renderNoArchive();
  }

  V.views.health = {
    mount,
    show() { ensure(); },
    hide() {},
  };

  Object.assign(V.health, {
    async runTest() {
      if (!V.S.archive) return null;
      if (V.S.view !== 'health') V.showView('health');
      ensure();
      const reduce = window.matchMedia?.('(prefers-reduced-motion: reduce)').matches;
      $('#hlTest', st.root)?.scrollIntoView({ behavior: reduce ? 'auto' : 'smooth', block: 'center' });
      return runTest();
    },
  });
})();

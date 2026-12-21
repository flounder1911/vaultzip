/* VaultZip Settings view: Integration and default apps, About. Class prefix st-. */
(() => {
  'use strict';
  const V = window.V;
  const $ = (s, r = document) => r.querySelector(s);
  const $$ = (s, r = document) => Array.from(r.querySelectorAll(s));
  const esc = (s) => V.esc(s);
  const errText = (e) => String(e?.message ?? e ?? 'Unknown error');

  let root = null;
  let status = null;         // last IntegrationStatus from Rust
  let draft = null;          // { exts:Set, classic:bool, win11:bool }: what the checkboxes show
  let busy = '';             // '' | 'apply' | 'install' | 'remove' | 'default'
  let loadError = '';
  let token = 0;

  /* ------------------------------------------------------------------ state */
  const draftFrom = (s) => ({
    exts: new Set((s?.extensions || []).filter((x) => x.registered).map((x) => x.ext)),
    classic: !!s?.classicMenu,
    win11: !!s?.win11Menu,
  });
  const settingsOf = (d) => ({ exts: Array.from(d.exts), classicMenu: d.classic, win11Menu: d.win11 });
  function isDirty() {
    if (!status || !draft) return false;
    const base = draftFrom(status);
    if (base.classic !== draft.classic || base.win11 !== draft.win11 || base.exts.size !== draft.exts.size) return true;
    for (const e of draft.exts) if (!base.exts.has(e)) return true;
    return false;
  }
  const win11Block = () => {
    if (!status) return 'Checking this PC.';
    if (!status.win11Supported) return 'This needs Windows 11. On Windows 10 the classic menu already shows VaultZip.';
    if (!status.packageReady) return "VaultZip can't find its menu package next to the app. Reinstall VaultZip to restore it.";
    return '';
  };

  async function refresh({ keepDraft = false } = {}) {
    const mine = ++token;
    try {
      const s = await V.call('integration_status');
      if (mine !== token) return;
      const wasDirty = isDirty();
      status = s;
      loadError = '';
      if (!keepDraft || !wasDirty || !draft) draft = draftFrom(s);
    } catch (e) {
      if (mine !== token) return;
      loadError = errText(e);
    }
    render();
  }

  /* ------------------------------------------------------------------ rendering */
  function badge(x) {
    if (x.isDefault) return `<span class="status good st-badge">${V.icon('check')}<span>Default</span></span>`;
    if (x.registered) {
      const who = x.currentDefault ? `Registered. Opens with ${esc(x.currentDefault)}` : 'Registered';
      return `<span class="status st-badge st-reg">${V.icon('info')}<span>${who}</span></span>`;
    }
    return `<span class="status st-badge st-none">${V.icon('cancel')}<span>Not registered</span></span>`;
  }

  function installBlock() {
    const s = status;
    const dir = esc(s.installDir || '');
    if (s.installed) {
      return `
        <div class="st-install">
          <span class="st-install-ico good">${V.icon('check')}</span>
          <div class="st-install-text">
            <b>Installed in ${dir}</b>
            <span class="muted">${s.version ? `Version ${esc(s.version)}. ` : ''}${s.runningFromInstall ? 'You are running the installed copy.' : 'You are running a different copy than the installed one.'}</span>
          </div>
          <button class="btn ghost danger-ghost" data-act="remove"${busy ? ' disabled' : ''}>Remove VaultZip</button>
        </div>`;
    }
    return `
      <div class="st-install">
        <span class="st-install-ico">${V.icon('install')}</span>
        <div class="st-install-text">
          <b>Not installed</b>
          <span class="muted">Running from ${dir || 'this folder'}. Install copies VaultZip to your user folder so the right-click menu keeps working if you move or delete this copy.</span>
        </div>
        <button class="btn primary" data-act="install"${busy ? ' disabled' : ''}>${busy === 'install' ? 'Installing' : 'Install VaultZip'}</button>
      </div>`;
  }

  function render() {
    if (!root) return;
    const body = $('#stIntegration', root);
    if (!body) return;
    if (!status) {
      body.innerHTML = loadError
        ? `<div class="empty st-empty"><h3>Couldn't read the Windows settings</h3><p>${esc(loadError)}</p><button class="btn" data-act="retry">Try again</button></div>`
        : '<p class="muted st-loading">Checking this PC</p>';
      return;
    }
    const ae = document.activeElement;
    const keep = ae && body.contains(ae) ? (ae.dataset.ext ? `[data-ext="${ae.dataset.ext}"]` : ae.dataset.menu ? `[data-menu="${ae.dataset.menu}"]` : ae.dataset.act ? `[data-act="${ae.dataset.act}"]` : '') : '';
    const s = status;
    const dirty = isDirty();
    const blockedReason = win11Block();
    const needsTrust = draft.win11 && !s.certTrusted && !blockedReason;
    const rows = s.extensions.map((x) => `
      <li class="st-ext">
        <label class="st-ext-main">
          <input type="checkbox" class="st-check" data-ext="${esc(x.ext)}"${draft.exts.has(x.ext) ? ' checked' : ''}${busy ? ' disabled' : ''}>
          <span class="st-ext-name">Use VaultZip for <b>.${esc(x.ext)}</b></span>
        </label>
        ${badge(x)}
      </li>`).join('');
    const nOn = draft.exts.size;
    body.innerHTML = `
      ${installBlock()}
      ${loadError ? `<p class="status warning st-warn">${V.icon('warn')}<span>Couldn't refresh: ${esc(loadError)}. Showing the last known state.</span></p>` : ''}

      <div class="st-default">
        <div class="st-default-text">
          <h3>Make VaultZip your default archiver</h3>
          <p class="muted">Windows asks you to choose default apps yourself, so this opens its Settings page for VaultZip. Pick VaultZip next to the file types you want.</p>
        </div>
        <button class="btn primary big" data-act="default"${busy ? ' disabled' : ''}>${V.icon('open')}<span>Set as default archiver</span></button>
      </div>

      <div class="st-cols">
        <section class="st-col" aria-labelledby="stTypesTitle">
          <div class="st-col-head">
            <h3 id="stTypesTitle">File types</h3>
            <span class="st-col-tools">
              <button class="btn ghost small" data-act="all"${busy ? ' disabled' : ''}>Select all</button>
              <button class="btn ghost small" data-act="none"${busy ? ' disabled' : ''}>Clear</button>
            </span>
          </div>
          <ul class="st-exts">${rows}</ul>
          <p class="muted st-note">${V.fmt.num(nOn)} of ${V.fmt.num(s.extensions.length)} selected. Registered means VaultZip is listed as an option in Windows. Default means it opens the file when you double-click.</p>
        </section>

        <section class="st-col" aria-labelledby="stMenuTitle">
          <div class="st-col-head"><h3 id="stMenuTitle">File Explorer right-click menu</h3></div>
          <div class="st-menu">
            <label class="toggle st-toggle"><input type="checkbox" data-menu="classic"${draft.classic ? ' checked' : ''}${busy ? ' disabled' : ''}><i></i><span>Right-click menu (classic)</span></label>
            <p class="st-help muted">Adds VaultZip to the classic menu. On Windows 11 it appears under Show more options.</p>
          </div>
          <div class="st-menu">
            <label class="toggle st-toggle"><input type="checkbox" data-menu="win11"${draft.win11 && !blockedReason ? ' checked' : ''}${busy || blockedReason ? ' disabled' : ''}><i></i><span>Windows 11 menu</span></label>
            <p class="st-help muted">${blockedReason ? esc(blockedReason) : 'Puts VaultZip in the first right-click menu, with its own icon and Extract here, Add to .vzip and Inspect.'}</p>
            ${needsTrust ? `<p class="st-help st-trust">${V.icon('info')}<span>Windows will ask for permission once to trust VaultZip's menu. Choose Yes when it appears.</span></p>` : ''}
          </div>
        </section>
      </div>

      <div class="st-apply${dirty ? ' dirty' : ''}">
        <span class="st-apply-msg">${dirty ? 'You have changes that aren\'t applied yet.' : 'Everything shown is applied.'}</span>
        <span class="st-apply-btns">
          <button class="btn ghost" data-act="revert"${dirty && !busy ? '' : ' disabled'}>Undo changes</button>
          <button class="btn primary" data-act="apply"${dirty && !busy ? '' : ' disabled'}>${busy === 'apply' ? 'Applying' : 'Apply'}</button>
        </span>
      </div>`;
    if (keep) $(keep, body)?.focus();
  }

  function renderAbout() {
    const el = $('#stAbout', root);
    if (!el) return;
    const ver = status?.version;
    el.innerHTML = `
      <dl class="kv st-kv">
        <dt>Version</dt><dd>${ver ? esc(ver) : 'Not installed, running from a folder'}</dd>
        <dt>Archive format</dt><dd>.vzip packs with Zstandard or LZ4 frames on every core. A password adds Argon2id key derivation with AES-256-GCM or XChaCha20-Poly1305, file names can be hidden, and BLAKE3 checks every chunk.</dd>
        <dt>Also opens</dt><dd>zip, 7z, rar, tar, gz, xz, bz2 and zst</dd>
        <dt>Privacy</dt><dd>Everything happens on this PC. VaultZip makes no network connections and has no way to recover a lost password.</dd>
      </dl>`;
  }

  /* ------------------------------------------------------------------ actions */
  async function applyChanges() {
    if (busy || !isDirty()) return;
    const wants = settingsOf(draft);
    busy = 'apply'; render();
    try {
      if (wants.win11Menu && !status.certTrusted) {
        try { await V.call('trust_certificate'); } catch (e) {
          V.toast(`VaultZip's menu wasn't trusted: ${errText(e)}. Apply again and choose Yes at the Windows prompt, or leave the Windows 11 menu off.`, 'critical');
          busy = ''; await refresh({ keepDraft: true }); return;
        }
      }
      const next = await V.call('integration_apply', { settings: wants });
      if (next && next.extensions) { status = next; draft = draftFrom(next); }
      V.toast('Saved. Windows now uses these settings.', 'good');
    } catch (e) {
      V.toast(`Couldn't apply the changes: ${errText(e)}. Close other VaultZip windows and try again.`, 'critical');
    }
    busy = '';
    await refresh();
    V.home?.refreshInstall?.();
  }

  async function install() {
    if (busy) return;
    busy = 'install'; render();
    try {
      const next = await V.call('install_app', { settings: settingsOf(draft || draftFrom(status)) });
      if (next && next.extensions) { status = next; draft = draftFrom(next); }
      V.toast('VaultZip is installed.', 'good');
    } catch (e) {
      V.toast(`Couldn't install VaultZip: ${errText(e)}. Make sure your user folder has free space, then try again.`, 'critical');
    }
    busy = '';
    await refresh();
    V.home?.refreshInstall?.();
  }

  async function remove() {
    if (busy) return;
    const ok = await V.confirm({
      title: 'Remove VaultZip?',
      text: 'This removes the right-click menus, the file type registrations and the installed app. Your archives and extracted files stay where they are.',
      okLabel: 'Remove VaultZip', danger: true,
    });
    if (!ok) return;
    busy = 'remove'; render();
    try {
      const dir = await V.call('uninstall_app');
      V.toast(dir ? `VaultZip is removed. You can delete ${dir} after VaultZip closes.` : 'VaultZip is removed.', 'good');
    } catch (e) {
      V.toast(`Couldn't remove VaultZip: ${errText(e)}. Close other VaultZip windows and try again.`, 'critical');
    }
    busy = '';
    await refresh();
    V.home?.refreshInstall?.();
  }

  async function setDefault() {
    if (busy) return;
    try { await V.call('open_default_apps'); V.toast('Windows Settings is open. Choose VaultZip for the file types you want.'); }
    catch (e) { V.toast(`Couldn't open Windows Settings: ${errText(e)}. Open Settings, then Apps, then Default apps, and search for VaultZip.`, 'critical'); }
  }

  /* ------------------------------------------------------------------ mount */
  function mount(section) {
    root = section;
    section.innerHTML = `
      <div class="st-root">
        <header class="st-head">
          <h1 class="st-title">Settings</h1>
          <p class="st-sub muted">Choose how VaultZip fits into Windows.</p>
        </header>
        <section class="card st-card" aria-labelledby="stIntTitle">
          <h2 class="section-title" id="stIntTitle">Integration and default apps</h2>
          <div id="stIntegration"></div>
        </section>
        <section class="card st-card" aria-labelledby="stAboutTitle">
          <h2 class="section-title" id="stAboutTitle">About VaultZip</h2>
          <div id="stAbout"></div>
        </section>
      </div>`;
    section.addEventListener('click', (e) => {
      const b = e.target.closest('[data-act]');
      if (!b || !section.contains(b)) return;
      switch (b.dataset.act) {
        case 'apply': applyChanges(); break;
        case 'revert': draft = draftFrom(status); render(); break;
        case 'install': install(); break;
        case 'remove': remove(); break;
        case 'default': setDefault(); break;
        case 'retry': refresh(); break;
        case 'all': draft.exts = new Set(status.extensions.map((x) => x.ext)); render(); break;
        case 'none': draft.exts = new Set(); render(); break;
        default: break;
      }
    });
    section.addEventListener('change', (e) => {
      const t = e.target;
      if (!draft) return;
      if (t.dataset.ext) { if (t.checked) draft.exts.add(t.dataset.ext); else draft.exts.delete(t.dataset.ext); render(); }
      else if (t.dataset.menu === 'classic') { draft.classic = t.checked; render(); }
      else if (t.dataset.menu === 'win11') { draft.win11 = t.checked; render(); }
    });
    render();
    renderAbout();
    // Windows can change defaults while we are away; look again when the window regains focus.
    window.addEventListener('focus', () => { if (V.S.view === 'settings' && !busy) refresh({ keepDraft: true }); });
  }

  async function show() {
    if (!root) return;
    await refresh({ keepDraft: true });
    renderAbout();
  }

  V.views.settings = { mount, show, hide() {} };
})();

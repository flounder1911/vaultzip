# VaultZip UI contract

VaultZip is a fast archive manager for Windows 11 (Rust + Tauri 2, WebView2). The UI is
plain HTML/CSS/JS: **no frameworks, no build step, no network, no external fonts**.
Every script is a classic `<script>` (not a module) sharing one global: `window.V`.
Load order (index.html): `core.js`, `home.js`, `files.js`, `xray.js`, `health.js`, `create.js`, `inspect.js`, `settings.js`, then `V.start()`.

## Look and feel
Dark style: near-black page with a soft green glow at the top, rounded `.panel`
cards (16px radius), a pill search in the title bar, solid green primary buttons,
Segoe UI Variable. Use ONLY the tokens and shared components in `css/tokens.css`
(`.btn`, `.btn.primary`, `.btn.ghost`, `.btn.danger`, `.btn.small`, `.btn.big`,
`.icon-btn`, `.input`, `.field`, `.seg`, `.toggle`, `.chip`, `.status.good|warning|serious|critical`,
`.progress`, `.kv`, `.empty`, `.card`, `.card-title`, `.section-title`, `.mono`, `.muted`, `.faint`, `.num`).
Each module owns its own CSS file and must prefix its classes (`files-`, `xr-`, `hl-`, `cr-`, `hm-`, `in-` for inspect, `st-` for settings; core uses none).

Writing rules: sentence case, plain verbs, no ALL-CAPS labels, no middle-dot (·) separators,
no "→" in button text, no numbered 01/02 markers, no exclamation marks. Errors say what happened and what to do.
Motion only in answer to an action (open/expand/confirm); respect reduced motion.
Mono font only for real hex data (CRC32, offsets, SHA-256).

## Data from Rust (all via `V.call(cmd, args)` → Promise)
Errors reject with a string. Special strings: `"PASSWORD_NEEDED"`, `"WRONG_PASSWORD"`, `"Cancelled"`.

```
open_archive {path, password?}            -> ArchiveInfo
extract {req:{path, dest?, here?, selection?:[archivePath], base?:string, password?, overwrite?:bool, openAfter?:bool}} -> JobReport
test_archive {path, password?}            -> JobReport          (checks every file's checksum)
open_entry {path, entry, password?}       -> string (temp file opened with its default app)
create_archive {req:{sources:[abs paths], output, format:"vzip"|"zip"|"7z"|"tar.zst"|"tar.gz", level:"fast"|"normal"|"max", password?, smartStore?:bool,
                codec?:"zstd"|"lz4"|"store", aead?:"aes-256-gcm"|"xchacha20-poly1305", kdf?:"standard"|"strong", encryptNames?:bool}} -> JobReport
                                          (codec/aead/kdf/encryptNames only matter for vzip)
zip_delete {path, paths:[archivePath]}    -> JobReport (zip only; folders delete their contents)
zip_add {path, sources:[abs], folder:"archive/folder/path" or "", level, password?} -> JobReport (zip only)
hash_archive {path}                       -> string (sha-256 hex)
free_space {path}                         -> number|null (bytes free on that drive)
default_dest {path, here:bool, entriesSingleTop:bool} -> string
pick_archive {}                           -> string|null
pick_files {folders:bool}                 -> [string]
pick_folder {start?}                      -> string|null
pick_save {name, dir?}                    -> string|null
reveal {path}                             (opens Explorer at it)
path_info {path}                          -> [isDir, sizeBytes]   (rejects "Not found" when the path is gone)
cancel_job {}
inspect_archive {path, password?}         -> InspectReport (any format; see below)
telemetry_recent {}                       -> [string]   (last 2000 JSONL lines, oldest first)
integration_status {}                     -> IntegrationStatus
integration_apply {settings:{exts:[ext without dot], classicMenu:bool, win11Menu:bool}} -> IntegrationStatus
install_app {settings?}                   -> IntegrationStatus   (copies to %LOCALAPPDATA%\Programs\VaultZip, then applies settings)
uninstall_app {}                          -> string (the folder that will be removed after exit)
trust_certificate {}                      -> null   (one UAC prompt; needed once per PC for the Windows 11 menu)
open_default_apps {}                      (Settings > Default apps on VaultZip's page)
launch_args {} -> {mode, paths:[string]}
  mode: "none" | "open" | "extract-to-folder" | "extract-here" | "extract-dialog" | "test"
        | "compress-vzip" | "compress-dialog" | "inspect" | "uninstall"
  (compact window: extract-to-folder, extract-here, test, compress-vzip, uninstall;
   full window: open, extract-dialog (open + extract sheet), compress-dialog (Create view with paths), inspect (open + drawer))
```

```
ArchiveInfo { path, name, format:"VZIP"|"ZIP"|"7z"|"RAR"|"TAR"|"TAR.GZ"|"TAR.XZ"|"TAR.BZ2"|"TAR.ZST"|"GZIP"|"XZ"|"BZIP2"|"ZSTD",
  file_size, entries:[EntryInfo], comment, solid, encrypted_headers, multi_volume, recovery_record,
  can_modify (zip only), notes:[string], list_ms }
EntryInfo { p:path '/'-separated no trailing slash, d:isDir, s:size, c:packed (0 = unknown),
  m:method, r:crc32|null, t:modified unix secs UTC|null, e:encrypted, a:attributes (DOS attrs in low byte
  when h is "Dos"/"Windows"; unix mode in high 16 bits when h is "Unix"), h:host system, o:header offset|null,
  u:unsafe path (absolute or ..), l:symlink }
JobReport { files, bytes, bytes_out, ms, output, skipped, errors:[{path, error}] }
```
Progress: core listens to the Rust event `job-progress` `{done,total,filesDone,filesTotal,elapsedMs,running}`
and re-emits `V.emit('job-progress', p)`.

## The V namespace (core.js provides; others consume)
```
V.call(cmd, args)                 invoke wrapper
V.S                               state: { archive: ArchiveInfo|null, root: Node|null, map: Map<path,Node>,
                                    packedKnown: bool, password: string|null, view: string }
Node = { name, path, dir:bool, e:EntryInfo|null, kids:Node[], parent:Node|null,
         size, packed, files, folders, t (newest mtime), unknown:bool (packed size unknown) }
         Folders that appear only implicitly in paths are real Nodes with e:null.
V.fmt.bytes(n) "1.2 GB" ; V.fmt.num(n) "66,278" ; V.fmt.pct(x 0..1) "61%" ; V.fmt.date(unix) local date+time ;
V.fmt.ago(unix) "3 days ago" ; V.fmt.dur(ms) "2.4 s" ; V.esc(str) HTML-escape
V.types.of(name, isDir) -> {key, label, color (css var string e.g. 'var(--t-image)'), icon}
V.types.list -> [{key,label,color,icon}] in fixed order:
   image Images, video Video, code Code, doc Documents, audio Audio, archive Archives, program Programs & scripts, other Other
V.saving(node) -> 0..1 | null (null when unknown or size 0)
V.seqColor(t 0..1 | null) -> css color from the --seq ramp (null -> --seq-unknown)
V.icon(name) -> inline SVG string (16x16 viewBox, stroke=currentColor, 1.6 stroke). Names:
   home files xray shield create folder file image video code doc audio archive program search back
   extract plus trash lock unlock check warn danger info close min max restore chevron copy open test gear
   install cancel eye eyeOff drop up sort
V.on(evt, fn) / V.emit(evt, data)  events: 'archive-opened' (info), 'archive-closed', 'view' (name),
   'search' (text), 'job-progress' (p), 'job-done' (report|null), 'selection' (Set)
V.showView(name)                  'home'|'files'|'xray'|'health'|'create'
V.views[name] = { mount(sectionEl), show(), hide() }   each module registers its view; core calls mount once
   at start (section is #view-<name>) and show/hide on navigation.
V.sheet.open({title, body: string|Node, actions:[{label, kind:'primary'|'ghost'|'danger', onClick(close)}], onClose}) -> close()
V.confirm({title, text, okLabel, danger}) -> Promise<bool>
V.toast(text, kind 'good'|'warning'|'critical'|undefined)
V.tip(el, htmlOrFn)               attach hover tooltip; also any element with data-tip="text" gets one automatically
V.menu(x, y, items:[{label, icon, onClick, danger, disabled} | 'sep'])   context menu
V.runJob(label, fn)               fn() -> Promise; shows the status bar progress, handles PASSWORD_NEEDED /
                                  WRONG_PASSWORD (asks for the password, stores V.S.password, retries),
                                  'Cancelled' (quiet), other errors (toast). Resolves to the result or null.
V.openArchive(path)               lists it (with password flow), builds the tree, emits 'archive-opened', shows Files
V.reload()                        re-list the current archive (after zip add/delete), keep the current view
V.extractFlow({selection?, base?}) opens the extract sheet (destination choice, replace toggle, free space)
V.files.reveal(path)              (files.js provides) go to Files, open the containing folder, select + scroll to it
V.create.addSources(paths)        (create.js provides) add paths to the Create view's list and show it
```
Topbar `#search` input: core emits `'search'` on input; files.js shows matches.
`#backBtn`: core calls `V.views[V.S.view].back?.()` (files.js implements `back()` = go up a folder).

## Module ownership
- core.js + css/core.css: V namespace above, shell, nav, topbar, window buttons, status bar, sheets,
  toasts, tooltips, context menu, drag-and-drop overlay, keyboard (Ctrl+O open, Ctrl+F search, Ctrl+E extract,
  Esc close), password + extract flows, recent-archives storage (V.recent.list()/add()), window show on ready.
  V.start() mounts every registered view, then calls V.home.boot() (home.js) which handles launch_args.
- home.js + css/home.css (prefix hm-): Home view, the sidebar recent list (#recentList), the install card
  (#installCard), compact mode (body.compact + #compact card for right-click actions), V.home.boot().
- files.js + css/files.css: Files view (toolbar, compression strip, breadcrumb, virtual table, selection,
  context menu, inspector, search results, zip add/delete).
- xray.js + css/xray.css: X-ray view (stat tiles, treemap, type breakdown, saving histogram, timeline,
  largest files, methods).
- health.js + css/health.css (prefix hl-): Health view (verdict, findings, integrity test, SHA-256, properties).
- create.js + css/create.css: Create view.


## Events from Rust
```
job-progress   {done,total,filesDone,filesTotal,elapsedMs,running}       every 90 ms while a job runs
telemetry      [string]   JSONL lines (Telemetry records), batched every 90 ms, at most 500 per batch
launch         {mode, paths}   another right-click arrived while this window is open (same verb batching)
drag-enter, drag-leave, files-dropped [paths]
```

Telemetry record (one JSON object per line, tagged by `ev`; every record has `job` and `ts_ms`):
```
{"ev":"job_start","job","ts_ms","threads","chunk_size","detail"}
{"ev":"chunk","job","ts_ms","stream","index","thread","raw","packed","micros","codec","level","queue"}
{"ev":"file","job","ts_ms","path","raw","packed","micros","thread"}
{"ev":"throughput","job","ts_ms","bytes","mb_per_s","busy_threads","queue"}
{"ev":"kdf","job","ts_ms","algorithm","m_cost_kib","t_cost","p_cost","millis"}
{"ev":"job_end","job","ts_ms","bytes_in","bytes_out","millis","ok"}
{"ev":"note","job","ts_ms","level":"info"|"warn"|"error","msg"}
```

## InspectReport (camelCase; defined in crates/format/src/inspect.rs, read that file)
```
{ format, path, fileSize, magicHex:"56 5A ...", magicAscii, version|null,
  fields:[{group, label, value, offset|null}],
  encryption: null | {kdf, mCostKib|null, tCost|null, pCost|null, saltHex|null, aead, nonceHex|null,
                      keyCheckHex|null, namesEncrypted, unlocked},
  regions:[{kind:"magic"|"header"|"kdf"|"data"|"index"|"trailer"|"padding"|"gap", offset, len, label}],  // covers the file, in order
  chunks:[{index, entry|null, offset|null, headerLen, packed, raw, codec, level|null, dictId|null, hash|null ("blake3:.."/"crc32:.."), encrypted}],
  chunksTruncated, totals:{entries, files, dirs, raw, packed, ratio, overhead}, warnings:[string] }
```

## IntegrationStatus (camelCase; crates/os-integration/src/lib.rs)
```
{ installed, installDir, runningFromInstall, version|null, classicMenu, win11Menu, win11Supported,
  packageReady, certTrusted, extensions:[{ext, registered, isDefault, currentDefault|null}] }
```

'use strict';
const { invoke } = window.__TAURI__.core;
const { listen } = window.__TAURI__.event;

const SECTIONS = ['Language', 'Appearance', 'Apps', 'Privacy', 'Performance', 'Typing', 'Region', 'Carry', 'Updates'];
const EXTRA = ['undo', 'fixes'];

const state = {
  ui: { lang: 'ar', rtl: true, catalog: {} },
  tweaks: [],
  selected: new Set(),
  params: {},
  page: 'Language',
  info: null,
  tz: null,
  warnings: [],
  search: { query: '', hits: null, busy: false, error: '' },
};

const $ = (id) => document.getElementById(id);
const esc = (s) => String(s ?? '').replace(/[&<>"']/g, (c) => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' }[c]));
/** Keeps a left-to-right name, such as "Notepad++", whole inside Arabic text. */
const iso = (s) => '\u2068' + s + '\u2069';
const errText = (e) => (typeof e === 'string' ? e : (e && e.message) || String(e));

/** Catalog text in the current language; `{name}` placeholders are filled from `args`. */
function t(key, args = {}) {
  const text = state.ui.catalog[key] ?? key;
  return text.replace(/\{(\w+)\}/g, (m, name) => (name in args ? String(args[name]) : m));
}

/** Fills every element marked with `data-i18n` (text) or `data-i18n-title` (tooltip). */
function translateStatic() {
  const root = document.documentElement;
  root.lang = state.ui.lang;
  root.dir = state.ui.rtl ? 'rtl' : 'ltr';
  for (const el of document.querySelectorAll('[data-i18n]')) el.textContent = t(el.dataset.i18n);
  for (const el of document.querySelectorAll('[data-i18n-title]')) el.title = t(el.dataset.i18nTitle);
  const other = state.ui.lang === 'ar' ? 'en' : 'ar';
  $('btn-lang').textContent = t('lang.name.' + other);
  $('btn-lang').dataset.lang = other;
}

function toast(msg) {
  const el = $('toast');
  el.textContent = msg;
  el.hidden = false;
  clearTimeout(toast.timer);
  toast.timer = setTimeout(() => (el.hidden = true), 3200);
}

// ---------- modal ----------
function openActions(actions) {
  const box = $('modal-actions');
  box.innerHTML = '';
  for (const a of actions) {
    const b = document.createElement('button');
    b.className = 'btn ' + (a.cls || '');
    b.textContent = a.label;
    b.onclick = a.onClick;
    box.appendChild(b);
  }
}

function openModal(title, bodyHtml, actions) {
  $('modal-title').textContent = title;
  $('modal-body').innerHTML = bodyHtml;
  openActions(actions);
  $('modal').hidden = false;
}
const closeModal = () => ($('modal').hidden = true);

function confirmBox(title, text, ok = t('ui.continue'), cancel = t('ui.cancel'), danger = false) {
  return new Promise((resolve) => {
    openModal(title, `<p class="confirm-text">${esc(text)}</p>`, [
      { label: ok, cls: danger ? 'danger' : 'primary', onClick: () => { closeModal(); resolve(true); } },
      { label: cancel, onClick: () => { closeModal(); resolve(false); } },
    ]);
  });
}

// ---------- params ----------
function paramValue(tw, spec) {
  const p = state.params[tw.id] || {};
  if (p[spec.key] !== undefined) return p[spec.key];
  if (spec.key === 'tz' && state.tz) return state.tz.current;
  return spec.default;
}

function setParam(id, key, value) {
  (state.params[id] ||= {})[key] = value;
}

function paramsForRun() {
  const out = {};
  for (const tw of state.tweaks) {
    if (!tw.params.length) continue;
    out[tw.id] = {};
    // Hidden options are not part of the run.
    for (const spec of tw.params) if (!hiddenParam(tw, spec)) out[tw.id][spec.key] = paramValue(tw, spec);
  }
  return out;
}

// ---------- shortcut capture ----------
const CODE_KEYS = {
  Space: 'Space', Pause: 'Pause', Insert: 'Insert', Delete: 'Delete', Home: 'Home', End: 'End', PageUp: 'PageUp',
  PageDown: 'PageDown', ArrowLeft: 'Left', ArrowUp: 'Up', ArrowRight: 'Right', ArrowDown: 'Down', Tab: 'Tab', Enter: 'Enter',
  Escape: 'Esc', Backspace: 'Backspace', ScrollLock: 'ScrollLock', ContextMenu: 'Apps', Backquote: '`', Minus: '-', Equal: '=',
  BracketLeft: '[', BracketRight: ']', Backslash: '\\', Semicolon: ';', Quote: "'", Comma: ',', Period: '.', Slash: '/',
};

function keyFromCode(code) {
  if (/^Key[A-Z]$/.test(code)) return code.slice(3);
  if (/^Digit[0-9]$/.test(code)) return code.slice(5);
  if (/^F([1-9]|1[0-9]|2[0-4])$/.test(code)) return code;
  return CODE_KEYS[code] || null;
}

/** Same rules as KeyFlip, which checks again before saving. */
function hotkeyProblem(combo) {
  const parts = combo.split('+');
  const key = parts[parts.length - 1];
  const strong = parts.some((p) => p === 'Ctrl' || p === 'Alt' || p === 'Win');
  const nonTyping = /^F\d+$/.test(key) || ['Pause', 'ScrollLock', 'Insert', 'Apps'].includes(key);
  if (!strong && !nonTyping) return t('keyflip.err.types_text');
  if (combo === 'Ctrl+C' || combo === 'Ctrl+V') return t('keyflip.err.copy_paste');
  return '';
}

/** Allowed, but known to misbehave on some machines. */
function hotkeyWarning(combo) {
  const key = combo.split('+').pop();
  return /^F([1-9]|1[0-2])$/.test(key) ? t('keyflip.warn.fkey') : '';
}

/** The format a regional-format run would use: the chosen one, or this PC's current one. */
function chosenCulture(tw) {
  const v = paramValue(tw, tw.params.find((p) => p.key === 'culture'));
  return v === 'current' ? (state.info && state.info.culture) || '' : v;
}

/** Hijri and Arabic digits only make sense with an Arabic format. */
function hiddenParam(tw, spec) {
  return tw.id === 'region.format' && ['calendar', 'digits'].includes(spec.key) && !/^ar-/i.test(chosenCulture(tw));
}

function optionText(tw, spec, val, text) {
  const current = tw.id === 'region.format' && spec.key === 'culture' && val === 'current' && state.info && state.info.culture;
  return current ? `${text} (${iso(state.info.culture)})` : text;
}

function renderParam(tw, spec) {
  if (hiddenParam(tw, spec)) return '';
  const v = paramValue(tw, spec);
  const label = `<span>${esc(spec.label)}</span>`;
  if (spec.kind === 'choice') {
    let opts = spec.options;
    if (spec.key === 'tz') opts = state.tz ? state.tz.list : [[v, v || '…']];
    const o = opts
      .map(([val, text]) => `<option value="${esc(val)}" ${val === v ? 'selected' : ''}>${esc(optionText(tw, spec, val, text))}</option>`)
      .join('');
    return `<label>${label}<select data-t="${esc(tw.id)}" data-k="${esc(spec.key)}">${o}</select></label>`;
  }
  if (spec.kind === 'hotkey') {
    const err = hotkeyProblem(v);
    return `<label>${label}<input type="text" dir="ltr" class="hotkey" readonly data-hk-t="${esc(tw.id)}" data-hk-k="${esc(spec.key)}" value="${esc(v)}" title="${esc(t('ui.hotkey_hint'))}"></label>
      <div class="note-red" data-hk-err="${esc(tw.id)}">${esc(err)}</div>
      <div class="note-warn" data-hk-warn="${esc(tw.id)}">${esc(err ? '' : hotkeyWarning(v))}</div>`;
  }
  const ph = tw.id === 'carry.rename' && state.info ? state.info.computer_name : '';
  return `<label>${label}<input type="text" dir="ltr" data-t="${esc(tw.id)}" data-k="${esc(spec.key)}" value="${esc(v)}" placeholder="${esc(ph)}"></label>`;
}

// ---------- rendering ----------
function unsupported(tw) {
  return tw.min_build && state.info && state.info.os_build && state.info.os_build < tw.min_build;
}

const needsBadge = (needs) => (needs === 'None' ? '' : `<span class="badge">${esc(t('ui.needs.' + needs))}</span>`);

function renderNav() {
  const counts = {};
  for (const tw of state.tweaks) if (state.selected.has(tw.id)) counts[tw.section] = (counts[tw.section] || 0) + 1;
  const link = (id) => {
    const c = counts[id] || 0;
    const cnt = SECTIONS.includes(id) ? `<span class="count ${c ? 'on' : ''}">${c || ''}</span>` : '';
    return `<a data-page="${id}" class="${state.page === id ? 'active' : ''}"><span>${esc(t('section.' + id))}</span>${cnt}</a>`;
  };
  $('nav').innerHTML = SECTIONS.map(link).join('') + '<div class="sep"></div>' + EXTRA.map(link).join('');
  $('sel-count').textContent = t('ui.selected_count', { count: state.selected.size });
}

function card(tw) {
  const off = unsupported(tw);
  const checked = state.selected.has(tw.id) && !off;
  const badges = [];
  if (tw.applied === true) badges.push(`<span class="badge ok">${esc(t('ui.badge.applied'))}</span>`);
  badges.push(needsBadge(tw.needs));
  if (!tw.reversible) badges.push(`<span class="badge warn">${esc(t('ui.badge.irreversible'))}</span>`);
  if (off) badges.push(`<span class="badge warn">${esc(t('ui.badge.unsupported'))}</span>`);
  const params = tw.params.length ? `<div class="params">${tw.params.map((p) => renderParam(tw, p)).join('')}</div>` : '';
  const remove =
    tw.section === 'Apps' ? `<button class="icon-btn" data-remove-app="${esc(appId(tw))}" title="${esc(t('ui.app.remove'))}">×</button>` : '';
  return `<div class="card ${checked ? 'checked' : ''} ${off ? 'disabled' : ''}">
    <input type="checkbox" data-id="${esc(tw.id)}" ${checked ? 'checked' : ''} ${off ? 'disabled' : ''}>
    <div class="card-body">
      <div class="card-title">${esc(tw.title)} ${badges.join('')}</div>
      <div class="card-desc">${esc(tw.desc)}</div>
      ${params}
    </div>
    ${remove}
  </div>`;
}

function renderSection(section) {
  const list = state.tweaks.filter((tw) => tw.section === section);
  let html = '';
  if (section === 'Carry') {
    html += `<div class="card"><div class="card-body">
      <div class="row"><div>
        <div class="card-title">${esc(t('ui.wifi_export.title'))}</div>
        <div class="card-desc">${esc(t('ui.wifi_export.desc'))}</div>
        <div class="note-red">${esc(t('ui.wifi_export.warn'))}</div>
      </div><button class="btn small" id="btn-export-wifi">${esc(t('ui.wifi_export.button'))}</button></div>
    </div></div>`;
  }
  if (section === 'Apps') {
    html += searchCard();
    if (!list.length) html += `<div class="empty">${esc(t('ui.apps_empty'))}</div>`;
  }
  html += list.map(card).join('');
  $('page').innerHTML = html;
  if (section === 'Apps') renderHits();
  const enabled = list.filter((tw) => !unsupported(tw));
  $('select-all').checked = enabled.length > 0 && enabled.every((tw) => state.selected.has(tw.id));
  const ex = $('btn-export-wifi');
  if (ex) ex.onclick = exportWifi;
}

// ---------- app search ----------
const appId = (tw) => tw.id.slice('app.'.length);
const listed = (id) => state.tweaks.some((tw) => tw.section === 'Apps' && appId(tw).toLowerCase() === id.toLowerCase());

function searchCard() {
  return `<div class="card search-card"><div class="card-body">
    <div class="card-title">${esc(t('ui.search.title'))}</div>
    <div class="card-desc">${esc(t('ui.search.desc'))}</div>
    <form class="search-row" id="app-search">
      <input type="search" id="app-query" value="${esc(state.search.query)}" placeholder="${esc(t('ui.search.placeholder'))}">
      <button class="btn primary small" type="submit">${esc(t('ui.search.button'))}</button>
    </form>
    <div id="app-hits"></div>
  </div></div>`;
}

function renderHits() {
  const box = $('app-hits');
  if (!box) return;
  const s = state.search;
  if (s.busy) box.innerHTML = `<div class="card-desc spaced"><span class="spinner"></span> ${esc(t('ui.search.searching'))}</div>`;
  else if (s.error) box.innerHTML = `<div class="note-red">${esc(s.error)}</div>`;
  else if (s.hits && !s.hits.length) box.innerHTML = `<div class="card-desc spaced">${esc(t('ui.search.none'))}</div>`;
  else if (s.hits) {
    box.innerHTML = `<ul class="hits">${s.hits
      .map((h, i) => {
        const action = listed(h.id)
          ? `<span class="badge ok">${esc(t('ui.search.added'))}</span>`
          : `<button class="btn small" data-add-app="${i}">${esc(t('ui.search.add'))}</button>`;
        return `<li><div class="hit-text"><b><bdi>${esc(h.name)}</bdi></b>
          <span class="hit-meta"><bdi>${esc(h.id)}</bdi> · <bdi>${esc(h.version)}</bdi></span></div>
          <span class="badge">${esc(h.source)}</span>${action}</li>`;
      })
      .join('')}</ul>`;
  } else box.innerHTML = '';
}

async function searchApps(query) {
  // Each search fills its own object, so a slow earlier search can't replace a newer one.
  const search = { query, hits: null, busy: true, error: '' };
  state.search = search;
  renderHits();
  try {
    search.hits = await invoke('search_apps', { query });
  } catch (e) {
    search.error = errText(e);
  }
  search.busy = false;
  if (state.search === search) renderHits();
}

async function addApp(hit) {
  try {
    await invoke('add_app', { hit });
    await refreshTweaks();
    toast(t('ui.app.added', { name: iso(hit.name) }));
  } catch (e) {
    toast(errText(e));
    renderHits();
  }
}

async function removeApp(id) {
  const tw = state.tweaks.find((x) => x.section === 'Apps' && appId(x) === id);
  const name = iso((tw && tw.subject) || id);
  const ok = await confirmBox(t('ui.app.remove'), t('ui.app.remove_confirm', { name }), t('ui.app.remove'), t('ui.cancel'), true);
  if (!ok) return;
  try {
    await invoke('remove_app', { id });
    if (tw) state.selected.delete(tw.id);
    await refreshTweaks();
    toast(t('ui.app.removed', { name }));
  } catch (e) {
    toast(errText(e));
  }
}

async function renderUndo() {
  $('page').innerHTML = '<div class="empty"><span class="spinner"></span></div>';
  const entries = await invoke('list_undo');
  if (!entries.length) {
    $('page').innerHTML = `<div class="empty">${esc(t('ui.undo.empty'))}</div>`;
    return;
  }
  $('page').innerHTML =
    `<div class="row page-intro"><div class="card-desc">${esc(t('ui.undo.intro'))}</div>
     <button class="btn small danger" id="btn-undo-all">${esc(t('ui.undo.all'))}</button></div>` +
    entries
      .map(
        (e) => `<div class="card"><div class="card-body"><div class="row">
          <div><div class="card-title">${esc(e.title)}</div><div class="card-desc ltr-value">${esc(e.applied_at)}</div>
          <div class="card-desc error-text" id="undo-err-${esc(e.tweak_id)}"></div></div>
          <button class="btn small" data-undo="${esc(e.tweak_id)}">${esc(t('ui.undo.one'))}</button></div></div></div>`,
      )
      .join('');
  $('btn-undo-all').onclick = undoAll;
}

async function renderFixes() {
  const fixes = await invoke('list_fixes');
  $('page').innerHTML = fixes
    .map(
      (f) => `<div class="card"><div class="card-body">
        <div class="row"><div>
          <div class="card-title">${esc(f.title)} ${needsBadge(f.needs)}<span class="badge warn">${esc(t('ui.badge.irreversible'))}</span></div>
          <div class="card-desc">${esc(f.desc)}</div>
        </div><button class="btn small" data-fix="${esc(f.id)}">${esc(t('ui.fix.run'))}</button></div>
        <pre class="out" id="fix-out-${esc(f.id)}" hidden></pre>
      </div></div>`,
    )
    .join('');
}

function render() {
  renderNav();
  const isSection = SECTIONS.includes(state.page);
  $('page-title').textContent = t('section.' + state.page);
  $('select-all-wrap').style.visibility = isSection ? 'visible' : 'hidden';
  if (isSection) renderSection(state.page);
  else if (state.page === 'undo') renderUndo().catch((e) => toast(errText(e)));
  else renderFixes().catch((e) => toast(errText(e)));
}

function renderWarnings() {
  $('warnings').innerHTML = state.warnings.map((w) => `<div class="banner">${esc(w)}</div>`).join('');
}

function renderPcName() {
  if (!state.info) return;
  $('pc-name').textContent = t('ui.pc_accounts', { name: iso(state.info.computer_name), count: state.info.users.length });
}

// ---------- actions ----------
async function refreshTweaks() {
  const [tweaks, warnings] = await invoke('list_tweaks');
  state.tweaks = tweaks;
  state.warnings = warnings;
  renderWarnings();
  render();
}

async function switchLanguage(lang) {
  try {
    state.ui = await invoke('set_language', { lang });
  } catch (e) {
    toast(errText(e));
    state.ui = await invoke('get_ui');
  }
  translateStatic();
  renderPcName();
  state.search.error = '';
  await refreshTweaks();
}

const ICON = { Ok: '✓', Skipped: '⏭', Cancelled: '⏹', Failed: '✗' };

/** `[kind, reason]` from a serialized `Status`. */
function statusOf(s) {
  if (s === 'Ok') return ['Ok', ''];
  if (s === 'Cancelled') return ['Cancelled', t('ui.cancelled')];
  const [kind, reason] = Object.entries(s)[0];
  return [kind, reason];
}

function progressList(items) {
  return `<ul class="items">${items
    .map((it) => `<li id="pi-${esc(it.id)}"><span class="icon"><span class="spinner"></span></span><div><div>${esc(it.title)}</div><div class="reason"></div></div></li>`)
    .join('')}</ul><div id="progress-summary"></div>`;
}

function markItem(item) {
  const li = document.getElementById('pi-' + item.id);
  if (!li) return;
  const [kind, reason] = statusOf(item.status);
  li.className = 'st-' + kind;
  li.querySelector('.icon').textContent = ICON[kind];
  li.querySelector('.reason').textContent = [reason, ...(item.notes || [])].filter(Boolean).join(' — ');
}

let cancelRequested = false;

/** "Cancel" for the progress window: the run stops after the setting in progress. */
function cancelButton() {
  return {
    label: t('ui.cancel_run'),
    cls: 'danger',
    onClick: async (e) => {
      cancelRequested = true;
      e.target.disabled = true;
      e.target.textContent = t('ui.cancel_pending');
      try {
        await invoke('cancel_run');
      } catch {}
    },
  };
}

function summarize(report, doneKey) {
  const n = { Ok: 0, Skipped: 0, Cancelled: 0, Failed: 0 };
  for (const it of report.items) n[statusOf(it.status)[0]]++;
  let html = `<div class="summary">${esc(t('ui.summary.counts', { done: t(doneKey), ok: n.Ok, skipped: n.Skipped, failed: n.Failed }))}`;
  if (n.Cancelled) html += `<br><b>${esc(t('ui.summary.cancelled', { count: n.Cancelled }))}</b>`;
  if (report.needs !== 'None') html += `<br><b>${esc(t('ui.needs_summary.' + report.needs))}</b>`;
  html += '</div>';
  html += report.warnings.map((w) => `<div class="banner spaced">${esc(w)}</div>`).join('');
  if (state.info && state.info.log_path) {
    html += `<div class="card-desc spaced">${esc(t('ui.log'))} <span dir="ltr">${esc(state.info.log_path)}</span></div>`;
  }
  return html;
}

/** Asks before a run: what will be applied, what is already applied, and whether to make a restore point. */
function applyConfirm(pending, applied) {
  const titles = (ids) => ids.map((id) => iso(state.tweaks.find((tw) => tw.id === id).title)).join(t('list.sep'));
  let body = `<p class="confirm-text">${esc(t('ui.apply.confirm', { count: pending.length }))}</p>`;
  if (applied.length) body += `<p class="card-desc">${esc(t('ui.apply.already', { names: titles(applied) }))}</p>`;
  body += `<label class="clear-after spaced"><input type="checkbox" id="make-restore-point" checked> ${esc(t('ui.apply.restore_point'))}</label>`;
  return new Promise((resolve) => {
    const answer = (ok) => () => {
      const restore = $('make-restore-point').checked;
      closeModal();
      resolve({ ok, restore });
    };
    openModal(t('ui.apply'), body, [
      { label: t('ui.continue'), cls: 'primary', onClick: answer(true) },
      { label: t('ui.cancel'), onClick: answer(false) },
    ]);
  });
}

async function applyFlow(selected) {
  selected = selected.filter((id) => {
    const tw = state.tweaks.find((x) => x.id === id);
    return tw && !unsupported(tw);
  });
  if (!selected.length) return toast(t('ui.pick_one'));
  const params = paramsForRun();
  const applied = await invoke('check_selection', { selected, params }).catch(() => []);
  const pending = selected.filter((id) => !applied.includes(id));
  if (!pending.length) {
    openModal(t('ui.apply'), `<p class="confirm-text">${esc(t('ui.apply.all_applied'))}</p>`, [
      { label: t('ui.close'), cls: 'primary', onClick: closeModal },
    ]);
    return;
  }
  const answer = await applyConfirm(pending, applied);
  if (!answer.ok) return;
  const items = pending.map((id) => state.tweaks.find((tw) => tw.id === id));
  cancelRequested = false;
  await invoke('begin_run');
  const stoppedBeforeStart = () => {
    closeModal();
    toast(t('ui.cancelled_before_start'));
  };
  if (answer.restore) {
    openModal(t('ui.running'), `<p><span class="spinner"></span> ${esc(t('ui.restore_point'))}</p>`, [cancelButton()]);
    try {
      const notes = await invoke('create_restore_point');
      if (notes.length) toast(notes.join(' — '));
    } catch (e) {
      if (cancelRequested) return stoppedBeforeStart();
      const go = await confirmBox(t('ui.restore_failed.title'), t('ui.restore_failed.ask', { error: errText(e) }), t('ui.go_on'), t('ui.stop'));
      if (!go) return;
    }
    if (cancelRequested) return stoppedBeforeStart();
  }
  openModal(t('ui.running'), progressList(items), [cancelButton()]);
  const unlisten = await listen('progress', (ev) => markItem(ev.payload));
  try {
    const report = await invoke('apply', { selected: pending, params });
    report.items.forEach(markItem);
    $('modal-title').textContent = t('ui.done');
    $('progress-summary').innerHTML = summarize(report, 'ui.summary.done');
    if ($('clear-after').checked) {
      // Failed items stay ticked so they can be retried with one click.
      for (const it of report.items) if (statusOf(it.status)[0] !== 'Failed') state.selected.delete(it.id);
    }
  } catch (e) {
    $('modal-title').textContent = t('ui.error');
    $('progress-summary').innerHTML = `<div class="banner bad">${esc(errText(e))}</div>`;
  } finally {
    unlisten();
    openActions([{ label: t('ui.close'), cls: 'primary', onClick: closeModal }]);
    refreshTweaks().catch(() => {});
  }
}

async function undoOne(id, btn) {
  const name = btn.closest('.card').querySelector('.card-title').textContent;
  if (!(await confirmBox(t('ui.undo.one'), t('ui.undo.confirm', { name })))) return;
  btn.disabled = true;
  btn.innerHTML = '<span class="spinner"></span>';
  try {
    await invoke('undo', { tweakId: id });
    toast(t('ui.summary.undone'));
  } catch (e) {
    const el = document.getElementById('undo-err-' + id);
    if (el) el.textContent = errText(e);
    toast(t('ui.undo.partial'));
  }
  await refreshTweaks();
}

async function undoAll() {
  const entries = await invoke('list_undo');
  const ok = await confirmBox(t('ui.undo.all'), t('ui.undo.all_confirm', { count: entries.length }), t('ui.undo.all'), t('ui.cancel'), true);
  if (!ok) return;
  cancelRequested = false;
  await invoke('begin_run');
  openModal(t('ui.undoing'), progressList(entries.map((e) => ({ id: e.tweak_id, title: e.title }))), [cancelButton()]);
  const unlisten = await listen('progress', (ev) => markItem(ev.payload));
  try {
    const report = await invoke('undo_all');
    report.items.forEach(markItem);
    $('modal-title').textContent = t('ui.undo.finished');
    $('progress-summary').innerHTML = summarize(report, 'ui.summary.undone');
  } catch (e) {
    $('progress-summary').innerHTML = `<div class="banner bad">${esc(errText(e))}</div>`;
  } finally {
    unlisten();
    openActions([{ label: t('ui.close'), cls: 'primary', onClick: closeModal }]);
    refreshTweaks().catch(() => {});
  }
}

async function runFix(id, btn) {
  const title = btn.closest('.card').querySelector('.card-title').firstChild.textContent.trim();
  if (!(await confirmBox(title, t('ui.fix.confirm')))) return;
  const out = document.getElementById('fix-out-' + id);
  btn.disabled = true;
  btn.innerHTML = '<span class="spinner"></span>';
  out.hidden = false;
  out.textContent = t('ui.fix.running');
  try {
    out.textContent = await invoke('run_fix', { id });
  } catch (e) {
    out.textContent = errText(e);
  }
  btn.disabled = false;
  btn.textContent = t('ui.fix.run');
}

async function exportWifi() {
  if (!(await confirmBox(t('ui.wifi_export.confirm_title'), t('ui.wifi_export.confirm')))) return;
  try {
    const count = await invoke('export_wifi');
    toast(t('ui.wifi_export.done', { count }));
  } catch (e) {
    toast(errText(e));
  }
}

function currentProfile() {
  return { selected: [...state.selected], params: paramsForRun() };
}

async function loadSaved() {
  const p = await invoke('load_profile');
  if (!p.selected.length) {
    toast(t('ui.saved_none'));
    return false;
  }
  const ids = new Set(state.tweaks.map((tw) => tw.id));
  state.selected = new Set(p.selected.filter((id) => ids.has(id)));
  for (const [id, kv] of Object.entries(p.params || {})) for (const [k, v] of Object.entries(kv)) setParam(id, k, v);
  render();
  return true;
}

// ---------- events ----------
document.addEventListener('click', (e) => {
  const nav = e.target.closest('nav a[data-page]');
  if (nav) {
    state.page = nav.dataset.page;
    render();
    $('page').scrollTop = 0;
    return;
  }
  const u = e.target.closest('[data-undo]');
  if (u) return undoOne(u.dataset.undo, u);
  const f = e.target.closest('[data-fix]');
  if (f) return runFix(f.dataset.fix, f);
  const add = e.target.closest('[data-add-app]');
  if (add) {
    add.disabled = true;
    return addApp(state.search.hits[Number(add.dataset.addApp)]);
  }
  const rm = e.target.closest('[data-remove-app]');
  if (rm) return removeApp(rm.dataset.removeApp);
});

document.addEventListener('input', (e) => {
  if (e.target.id === 'app-query') state.search.query = e.target.value;
});

document.addEventListener('submit', (e) => {
  if (e.target.id !== 'app-search') return;
  e.preventDefault();
  searchApps($('app-query').value.trim());
});

document.addEventListener('change', (e) => {
  const el = e.target;
  if (el.matches('.card input[type=checkbox][data-id]')) {
    el.checked ? state.selected.add(el.dataset.id) : state.selected.delete(el.dataset.id);
    el.closest('.card').classList.toggle('checked', el.checked);
    renderNav();
    renderSection(state.page);
  } else if (el.matches('[data-t][data-k]')) {
    setParam(el.dataset.t, el.dataset.k, el.value.trim());
    if (el.dataset.t === 'region.format' && el.dataset.k === 'culture') renderSection(state.page);
  } else if (el.id === 'select-all') {
    for (const tw of state.tweaks.filter((x) => x.section === state.page && !unsupported(x))) {
      el.checked ? state.selected.add(tw.id) : state.selected.delete(tw.id);
    }
    render();
  }
});

document.addEventListener('keydown', (e) => {
  const el = document.activeElement;
  if (!el || !el.matches('input.hotkey')) return;
  e.preventDefault();
  e.stopPropagation();
  const key = keyFromCode(e.code);
  const mods = [];
  if (e.ctrlKey) mods.push('Ctrl');
  if (e.altKey) mods.push('Alt');
  if (e.shiftKey) mods.push('Shift');
  if (e.metaKey) mods.push('Win');
  if (!key) {
    el.value = mods.length ? mods.join('+') + '+…' : el.value; // still holding modifiers
    return;
  }
  const combo = [...mods, key].join('+');
  el.value = combo;
  setParam(el.dataset.hkT, el.dataset.hkK, combo);
  const problem = hotkeyProblem(combo);
  const err = document.querySelector(`[data-hk-err="${CSS.escape(el.dataset.hkT)}"]`);
  if (err) err.textContent = problem;
  const warn = document.querySelector(`[data-hk-warn="${CSS.escape(el.dataset.hkT)}"]`);
  if (warn) warn.textContent = problem ? '' : hotkeyWarning(combo);
});

document.addEventListener('focusout', (e) => {
  const el = e.target;
  if (el.matches && el.matches('input.hotkey') && el.value.endsWith('…')) {
    const tw = state.tweaks.find((x) => x.id === el.dataset.hkT);
    if (tw) el.value = paramValue(tw, tw.params.find((p) => p.key === el.dataset.hkK));
  }
});

$('btn-lang').onclick = (e) => switchLanguage(e.currentTarget.dataset.lang);
$('btn-select-all').onclick = () => {
  for (const tw of state.tweaks) if (!unsupported(tw)) state.selected.add(tw.id);
  render();
  toast(t('ui.selected_everywhere', { count: state.selected.size }));
};
$('btn-clear-all').onclick = () => {
  state.selected.clear();
  render();
};
try {
  $('clear-after').checked = localStorage.getItem('clearAfterApply') === '1';
} catch {}
$('clear-after').onchange = (e) => {
  try {
    localStorage.setItem('clearAfterApply', e.target.checked ? '1' : '0');
  } catch {}
};

$('btn-apply').onclick = () => applyFlow([...state.selected]);
$('btn-save').onclick = async () => {
  try {
    await invoke('save_profile', { profile: currentProfile() });
    toast(t('ui.saved_to'));
  } catch (e) {
    toast(errText(e));
  }
};
$('btn-load').onclick = () => loadSaved().then((ok) => ok && toast(t('ui.loaded'))).catch((e) => toast(errText(e)));
$('btn-run-saved').onclick = async () => {
  try {
    if (await loadSaved()) await applyFlow([...state.selected]);
  } catch (e) {
    toast(errText(e));
  }
};

listen('close-blocked', () => toast(t('ui.close_blocked')));

// ---------- start ----------
(async () => {
  try {
    state.ui = await invoke('get_ui');
    translateStatic();
    state.info = await invoke('system_info');
    renderPcName();
    $('dry-banner').hidden = !state.info.dry_run;
    await refreshTweaks();
    invoke('list_timezones')
      .then(([list, current]) => {
        state.tz = { list, current };
        if (state.page === 'Region') render();
      })
      .catch(() => {});
  } catch (e) {
    $('page').innerHTML = `<div class="banner bad">${esc(errText(e))}</div>`;
  }
})();

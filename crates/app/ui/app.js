'use strict';
const { invoke } = window.__TAURI__.core;
const { listen } = window.__TAURI__.event;

const SECTIONS = [
  ['Language', 'اللغة والكيبورد'],
  ['Appearance', 'المظهر'],
  ['Apps', 'البرامج'],
  ['Privacy', 'التنظيف والخصوصية'],
  ['Performance', 'الأداء والشبكة'],
  ['Typing', 'راحة الكتابة'],
  ['Region', 'المنطقة والوقت'],
  ['Carry', 'من الفلاش'],
  ['Updates', 'التحديثات'],
];
const EXTRA = [['undo', 'التراجع'], ['fixes', 'الإصلاحات']];
const NEEDS = { Logoff: 'يحتاج تسجيل خروج', Reboot: 'يحتاج إعادة تشغيل' };
const NEEDS_SUMMARY = { Logoff: 'سجّل الخروج ثم الدخول ليكتمل التطبيق.', Reboot: 'أعد تشغيل الجهاز ليكتمل التطبيق.' };

const state = {
  tweaks: [],
  selected: new Set(),
  params: {},
  page: 'Language',
  info: null,
  tz: null,
  warnings: [],
};

const $ = (id) => document.getElementById(id);
const esc = (s) => String(s ?? '').replace(/[&<>"']/g, (c) => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' }[c]));
const errText = (e) => (typeof e === 'string' ? e : (e && e.message) || String(e));

function toast(msg) {
  const t = $('toast');
  t.textContent = msg;
  t.hidden = false;
  clearTimeout(toast.timer);
  toast.timer = setTimeout(() => (t.hidden = true), 3200);
}

// ---------- modal ----------
function openModal(title, bodyHtml, actions) {
  $('modal-title').textContent = title;
  $('modal-body').innerHTML = bodyHtml;
  const box = $('modal-actions');
  box.innerHTML = '';
  for (const a of actions) {
    const b = document.createElement('button');
    b.className = 'btn ' + (a.cls || '');
    b.textContent = a.label;
    b.onclick = a.onClick;
    box.appendChild(b);
  }
  $('modal').hidden = false;
}
const closeModal = () => ($('modal').hidden = true);

function confirmBox(title, text, ok = 'متابعة', cancel = 'إلغاء', danger = false) {
  return new Promise((resolve) => {
    openModal(title, `<p style="white-space:pre-line;line-height:1.7">${esc(text)}</p>`, [
      { label: ok, cls: danger ? 'danger' : 'primary', onClick: () => { closeModal(); resolve(true); } },
      { label: cancel, onClick: () => { closeModal(); resolve(false); } },
    ]);
  });
}

// ---------- params ----------
function paramValue(t, spec) {
  const p = state.params[t.id] || {};
  if (p[spec.key] !== undefined) return p[spec.key];
  if (spec.key === 'tz' && state.tz) return state.tz.current;
  const k = spec.kind.Choice || spec.kind.Text || spec.kind.Hotkey;
  return k.default;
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
// Same rules as KeyFlip (the program checks again before saving).
function hotkeyProblem(combo) {
  const parts = combo.split('+');
  const key = parts[parts.length - 1];
  const strong = parts.some((p) => p === 'Ctrl' || p === 'Alt' || p === 'Win');
  const nonTyping = /^F\d+$/.test(key) || ['Pause', 'ScrollLock', 'Insert', 'Apps'].includes(key);
  if (!strong && !nonTyping) return 'هذا الاختصار سيعمل أثناء الكتابة العادية. أضف Ctrl أو Alt أو Win';
  if (combo === 'Ctrl+C' || combo === 'Ctrl+V') return 'Ctrl+C وCtrl+V يستخدمهما البرنامج نفسه';
  return '';
}
// Allowed, but known to misbehave on some machines (same text as KeyFlip).
function hotkeyWarning(combo) {
  const key = combo.split('+').pop();
  return /^F([1-9]|1[0-2])$/.test(key)
    ? 'تنبيه: بعض الأجهزة والبرامج تستخدم مفاتيح F1 إلى F12 لوظائفها الخاصة، وقد يحذف ذلك النص المحدد قبل أن يصل الاختصار. إن لاحظت ذلك فاختر اختصاراً آخر مثل Ctrl+Shift+Space.'
    : '';
}
function setParam(id, key, value) {
  (state.params[id] ||= {})[key] = value;
}
function paramsForRun() {
  const out = {};
  for (const t of state.tweaks) {
    if (!t.params.length) continue;
    out[t.id] = {};
    for (const spec of t.params) out[t.id][spec.key] = paramValue(t, spec);
  }
  return out;
}

function renderParam(t, spec) {
  const v = paramValue(t, spec);
  if (spec.kind.Choice) {
    let opts = spec.kind.Choice.options;
    if (spec.key === 'tz') opts = state.tz ? state.tz.list : [[v, v || '…']];
    const o = opts.map(([val, label]) => `<option value="${esc(val)}" ${val === v ? 'selected' : ''}>${esc(label)}</option>`).join('');
    return `<label>${esc(spec.label_ar)}<select data-t="${esc(t.id)}" data-k="${esc(spec.key)}">${o}</select></label>`;
  }
  if (spec.kind.Hotkey) {
    const err = hotkeyProblem(v);
    return `<label>${esc(spec.label_ar)}<input type="text" dir="ltr" class="hotkey" readonly data-hk-t="${esc(t.id)}" data-hk-k="${esc(spec.key)}" value="${esc(v)}" title="انقر هنا ثم اضغط الاختصار"></label>
      <div class="note-red" data-hk-err="${esc(t.id)}">${esc(err)}</div>
      <div class="note-warn" data-hk-warn="${esc(t.id)}">${esc(err ? '' : hotkeyWarning(v))}</div>`;
  }
  const ph = t.id === 'carry.rename' && state.info ? state.info.computer_name : '';
  return `<label>${esc(spec.label_ar)}<input type="text" dir="ltr" data-t="${esc(t.id)}" data-k="${esc(spec.key)}" value="${esc(v)}" placeholder="${esc(ph)}"></label>`;
}

// ---------- rendering ----------
function unsupported(t) {
  return t.min_build && state.info && state.info.os_build && state.info.os_build < t.min_build;
}

function renderNav() {
  const counts = {};
  for (const t of state.tweaks) if (state.selected.has(t.id)) counts[t.section] = (counts[t.section] || 0) + 1;
  const link = ([id, label]) => {
    const c = counts[id] || 0;
    const cnt = SECTIONS.some((s) => s[0] === id) ? `<span class="count ${c ? 'on' : ''}">${c || ''}</span>` : '';
    return `<a data-page="${id}" class="${state.page === id ? 'active' : ''}"><span>${label}</span>${cnt}</a>`;
  };
  $('nav').innerHTML = SECTIONS.map(link).join('') + '<div class="sep"></div>' + EXTRA.map(link).join('');
  $('sel-count').textContent = state.selected.size;
}

function card(t) {
  const off = unsupported(t);
  const checked = state.selected.has(t.id) && !off;
  const badges = [];
  if (t.applied === true) badges.push('<span class="badge ok">مطبّق ✓</span>');
  if (NEEDS[t.needs]) badges.push(`<span class="badge">${NEEDS[t.needs]}</span>`);
  if (!t.reversible) badges.push('<span class="badge warn">لا يمكن التراجع</span>');
  if (off) badges.push('<span class="badge warn">غير مدعوم على هذا الإصدار</span>');
  const params = t.params.length ? `<div class="params">${t.params.map((p) => renderParam(t, p)).join('')}</div>` : '';
  return `<div class="card ${checked ? 'checked' : ''} ${off ? 'disabled' : ''}">
    <input type="checkbox" data-id="${esc(t.id)}" ${checked ? 'checked' : ''} ${off ? 'disabled' : ''}>
    <div class="card-body">
      <div class="card-title">${esc(t.title_ar)} ${badges.join('')}</div>
      <div class="card-desc">${esc(t.desc_ar)}</div>
      ${params}
    </div>
  </div>`;
}

function renderSection(section) {
  const list = state.tweaks.filter((t) => t.section === section);
  let html = '';
  if (section === 'Carry') {
    html += `<div class="card"><div class="card-body">
      <div class="row"><div>
        <div class="card-title">تصدير شبكات Wi-Fi من هذا الجهاز إلى الفلاش</div>
        <div class="card-desc">يحفظ الشبكات المحفوظة هنا في مجلد assets\\wifi لتضيفها لاحقاً على أجهزتك الأخرى.</div>
        <div class="note-red">تنبيه: كلمات مرور الشبكات تُحفظ في الفلاش بنص واضح.</div>
      </div><button class="btn small" id="btn-export-wifi">تصدير</button></div>
    </div></div>`;
  }
  if (section === 'Apps' && !list.length) html += '<div class="empty">لا توجد برامج. تأكد من وجود ملف config\\apps.json بجانب البرنامج.</div>';
  html += list.map(card).join('');
  $('page').innerHTML = html;
  const enabled = list.filter((t) => !unsupported(t));
  $('select-all').checked = enabled.length > 0 && enabled.every((t) => state.selected.has(t.id));
  const ex = $('btn-export-wifi');
  if (ex) ex.onclick = exportWifi;
}

async function renderUndo() {
  $('page').innerHTML = '<div class="empty"><span class="spinner"></span></div>';
  const entries = await invoke('list_undo');
  if (!entries.length) {
    $('page').innerHTML = '<div class="empty">لا توجد تغييرات للتراجع عنها على هذا الجهاز.</div>';
    return;
  }
  $('page').innerHTML =
    `<div class="row" style="margin-bottom:12px"><div class="card-desc">التغييرات التي طبّقتها الأداة على هذا الجهاز، الأحدث أولاً.</div>
     <button class="btn small danger" id="btn-undo-all">تراجع عن الكل</button></div>` +
    entries
      .map(
        (e) => `<div class="card"><div class="card-body"><div class="row">
          <div><div class="card-title">${esc(e.title_ar)}</div><div class="card-desc" dir="ltr" style="text-align:right">${esc(e.applied_at)}</div>
          <div class="card-desc" id="undo-err-${esc(e.tweak_id)}" style="color:var(--bad)"></div></div>
          <button class="btn small" data-undo="${esc(e.tweak_id)}">تراجع</button></div></div></div>`,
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
          <div class="card-title">${esc(f.title_ar)} ${NEEDS[f.needs] ? `<span class="badge">${NEEDS[f.needs]}</span>` : ''}<span class="badge warn">لا يمكن التراجع عنه</span></div>
          <div class="card-desc">${esc(f.desc_ar)}</div>
        </div><button class="btn small" data-fix="${esc(f.id)}">تشغيل</button></div>
        <pre class="out" id="fix-out-${esc(f.id)}" hidden></pre>
      </div></div>`,
    )
    .join('');
}

function render() {
  renderNav();
  const sec = SECTIONS.find((s) => s[0] === state.page);
  const extra = EXTRA.find((s) => s[0] === state.page);
  $('page-title').textContent = (sec || extra)[1];
  $('select-all-wrap').style.visibility = sec ? 'visible' : 'hidden';
  if (sec) renderSection(state.page);
  else if (state.page === 'undo') renderUndo().catch((e) => toast(errText(e)));
  else renderFixes().catch((e) => toast(errText(e)));
}

function renderWarnings() {
  $('warnings').innerHTML = state.warnings.map((w) => `<div class="banner">${esc(w)}</div>`).join('');
}

// ---------- actions ----------
async function refreshTweaks() {
  const [tweaks, warnings] = await invoke('list_tweaks');
  state.tweaks = tweaks;
  state.warnings = warnings;
  renderWarnings();
  render();
}

const ICON = { Ok: '✓', Skipped: '⏭', Failed: '✗' };
function statusOf(s) {
  if (s === 'Ok') return ['Ok', ''];
  const [k, v] = Object.entries(s)[0];
  return [k, v];
}

function progressList(items) {
  return `<ul class="items">${items
    .map((t) => `<li id="pi-${esc(t.id)}"><span class="icon"><span class="spinner"></span></span><div><div>${esc(t.title_ar)}</div><div class="reason"></div></div></li>`)
    .join('')}</ul><div id="progress-summary"></div>`;
}

function markItem(item) {
  const li = document.getElementById('pi-' + item.id);
  if (!li) return;
  const [kind, reason] = statusOf(item.status);
  li.className = 'st-' + kind;
  li.querySelector('.icon').textContent = ICON[kind];
  const extra = [reason, ...(item.notes || [])].filter(Boolean).join(' — ');
  li.querySelector('.reason').textContent = extra;
}

const CANCELLED = 'أُلغي';
let cancelRequested = false;

/// "Cancel" for the progress window: the run stops after the setting in progress.
function cancelButton() {
  return {
    label: 'إلغاء العملية',
    cls: 'danger',
    onClick: async (e) => {
      cancelRequested = true;
      e.target.disabled = true;
      e.target.textContent = 'سيتوقف بعد الإعداد الحالي…';
      try {
        await invoke('cancel_run');
      } catch {}
    },
  };
}

function summarize(report, verb) {
  const n = { Ok: 0, Skipped: 0, Failed: 0 };
  for (const it of report.items) n[statusOf(it.status)[0]]++;
  const cancelled = report.items.filter((it) => statusOf(it.status)[1] === CANCELLED).length;
  let html = `<div class="summary">${verb}: ${n.Ok} ✓ · تخطّي: ${n.Skipped} · فشل: ${n.Failed}`;
  if (cancelled) html += `<br><b>أُلغيت العملية: لم يُنفَّذ ${cancelled} من الإعدادات المختارة.</b>`;
  if (NEEDS_SUMMARY[report.needs]) html += `<br><b>${NEEDS_SUMMARY[report.needs]}</b>`;
  html += '</div>';
  if (report.warnings.length) html += report.warnings.map((w) => `<div class="banner" style="margin-top:8px">${esc(w)}</div>`).join('');
  if (state.info && state.info.log_path) html += `<div class="card-desc" style="margin-top:8px">السجل: <span dir="ltr">${esc(state.info.log_path)}</span></div>`;
  return html;
}

async function applyFlow(selected) {
  selected = selected.filter((id) => {
    const t = state.tweaks.find((x) => x.id === id);
    return t && !unsupported(t);
  });
  if (!selected.length) return toast('اختر إعداداً واحداً على الأقل');
  const ok = await confirmBox('تنفيذ', `سيُطبَّق ${selected.length} إعداد على هذا الجهاز وعلى كل حساباته.\nستُنشأ نقطة استعادة أولاً.`);
  if (!ok) return;
  const items = selected.map((id) => state.tweaks.find((t) => t.id === id));
  cancelRequested = false;
  await invoke('begin_run');
  openModal('جارٍ التنفيذ…', '<p><span class="spinner"></span> إنشاء نقطة استعادة…</p>', [cancelButton()]);
  const stoppedBeforeStart = () => {
    closeModal();
    toast('أُلغيت العملية، ولم يُطبَّق أي إعداد');
  };
  try {
    const notes = await invoke('create_restore_point');
    if (notes.length) toast(notes.join(' — '));
  } catch (e) {
    if (cancelRequested) return stoppedBeforeStart();
    const go = await confirmBox('تعذّر إنشاء نقطة استعادة', `${errText(e)}\n\nأكمل أم توقف؟`, 'أكمل', 'توقف');
    if (!go) return;
  }
  if (cancelRequested) return stoppedBeforeStart();
  openModal('جارٍ التنفيذ…', progressList(items), [cancelButton()]);
  const unlisten = await listen('progress', (ev) => markItem(ev.payload));
  try {
    const report = await invoke('apply', { selected, params: paramsForRun() });
    report.items.forEach(markItem);
    $('modal-title').textContent = 'انتهى التنفيذ';
    $('progress-summary').innerHTML = summarize(report, 'تم');
    if ($('clear-after').checked) {
      // Failed items stay ticked so they can be retried with one click.
      for (const it of report.items) if (statusOf(it.status)[0] !== 'Failed') state.selected.delete(it.id);
    }
  } catch (e) {
    $('modal-title').textContent = 'حدث خطأ';
    $('progress-summary').innerHTML = `<div class="banner bad">${esc(errText(e))}</div>`;
  } finally {
    unlisten();
    openActions([{ label: 'إغلاق', cls: 'primary', onClick: closeModal }]);
    refreshTweaks().catch(() => {});
  }
}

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

async function undoOne(id, btn) {
  const entry = btn.closest('.card').querySelector('.card-title').textContent;
  if (!(await confirmBox('تراجع', `سيُرجَع "${entry}" إلى ما كان عليه قبل الأداة.`))) return;
  btn.disabled = true;
  btn.innerHTML = '<span class="spinner"></span>';
  try {
    await invoke('undo', { tweakId: id });
    toast('تم التراجع');
  } catch (e) {
    const el = document.getElementById('undo-err-' + id);
    if (el) el.textContent = errText(e);
    toast('فشل جزء من التراجع');
  }
  await refreshTweaks();
}

async function undoAll() {
  const entries = await invoke('list_undo');
  if (!(await confirmBox('تراجع عن الكل', `سيُرجَع ${entries.length} تغيير إلى ما كان عليه.`, 'تراجع عن الكل', 'إلغاء', true))) return;
  cancelRequested = false;
  await invoke('begin_run');
  openModal('جارٍ التراجع…', progressList(entries.map((e) => ({ id: e.tweak_id, title_ar: e.title_ar }))), [cancelButton()]);
  const unlisten = await listen('progress', (ev) => markItem(ev.payload));
  try {
    const report = await invoke('undo_all');
    report.items.forEach(markItem);
    $('modal-title').textContent = 'انتهى التراجع';
    $('progress-summary').innerHTML = summarize(report, 'تم التراجع');
  } catch (e) {
    $('progress-summary').innerHTML = `<div class="banner bad">${esc(errText(e))}</div>`;
  } finally {
    unlisten();
    openActions([{ label: 'إغلاق', cls: 'primary', onClick: closeModal }]);
    refreshTweaks().catch(() => {});
  }
}

async function runFix(id, btn) {
  const title = btn.closest('.card').querySelector('.card-title').firstChild.textContent.trim();
  if (!(await confirmBox(title, 'هذا الإصلاح لا يمكن التراجع عنه، وقد يستغرق بعض الوقت. متابعة؟'))) return;
  const out = document.getElementById('fix-out-' + id);
  btn.disabled = true;
  btn.innerHTML = '<span class="spinner"></span>';
  out.hidden = false;
  out.textContent = 'جارٍ التشغيل…';
  try {
    out.textContent = await invoke('run_fix', { id });
  } catch (e) {
    out.textContent = errText(e);
  }
  btn.disabled = false;
  btn.textContent = 'تشغيل';
}

async function exportWifi() {
  const ok = await confirmBox('تصدير الشبكات', 'ستُحفظ كل شبكات Wi-Fi في هذا الجهاز مع كلمات مرورها بنص واضح في الفلاش. متابعة؟');
  if (!ok) return;
  try {
    const n = await invoke('export_wifi');
    toast(`في الفلاش الآن ${n} شبكة`);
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
    toast('لا توجد اختيارات محفوظة');
    return false;
  }
  const ids = new Set(state.tweaks.map((t) => t.id));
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
  } else if (el.id === 'select-all') {
    for (const t of state.tweaks.filter((x) => x.section === state.page && !unsupported(x))) {
      el.checked ? state.selected.add(t.id) : state.selected.delete(t.id);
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
  const err = document.querySelector(`[data-hk-err="${CSS.escape(el.dataset.hkT)}"]`);
  const problem = hotkeyProblem(combo);
  if (err) err.textContent = problem;
  const warn = document.querySelector(`[data-hk-warn="${CSS.escape(el.dataset.hkT)}"]`);
  if (warn) warn.textContent = problem ? '' : hotkeyWarning(combo);
});
document.addEventListener('focusout', (e) => {
  const el = e.target;
  if (el.matches && el.matches('input.hotkey') && el.value.endsWith('…')) {
    const t = state.tweaks.find((x) => x.id === el.dataset.hkT);
    if (t) el.value = paramValue(t, t.params.find((p) => p.key === el.dataset.hkK));
  }
});

$('btn-select-all').onclick = () => {
  for (const t of state.tweaks) if (!unsupported(t)) state.selected.add(t.id);
  render();
  toast(`تم تحديد ${state.selected.size} إعداد في كل الأقسام`);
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
    toast('تم حفظ الاختيارات في config\\profile.json');
  } catch (e) {
    toast(errText(e));
  }
};
$('btn-load').onclick = () => loadSaved().then((ok) => ok && toast('تم تحميل الاختيارات المحفوظة')).catch((e) => toast(errText(e)));
$('btn-run-saved').onclick = async () => {
  try {
    if (await loadSaved()) await applyFlow([...state.selected]);
  } catch (e) {
    toast(errText(e));
  }
};

listen('close-blocked', () => toast('انتظر حتى ينتهي التنفيذ قبل إغلاق البرنامج'));

// ---------- start ----------
(async () => {
  try {
    state.info = await invoke('system_info');
    $('pc-name').textContent = `${state.info.computer_name} · ${state.info.users.length} حساب`;
    $('dry-banner').hidden = !state.info.dry_run;
    await refreshTweaks();
    invoke('list_timezones')
      .then(([list, current]) => {
        state.tz = { list: list.map(([id, label]) => [id, label]), current };
        if (state.page === 'Region') render();
      })
      .catch(() => {});
  } catch (e) {
    $('page').innerHTML = `<div class="banner bad">${esc(errText(e))}</div>`;
  }
})();

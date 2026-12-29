import { Grid, MAX_ROW, MAX_COL, colName, cellName, rangeName, parseRange } from '/grid.js';
import { $, el, tz, toast, api, guard, closePopup, popupMenu, palette, onRefocus } from '/ui.js';
import { panel, tiles, rows, caption, note, button, upgrade, borderArt, frozenArt, ruleArt } from '/kit.js';
import { word } from '/word.js';
import { thumb } from '/thumbs.js';

// ======== 文件列表 ========
const isWord = n => /\.docx$/i.test(n);
const openDoc = name => { location.hash = '/' + encodeURIComponent(name); };
const svg = d => `<svg viewBox="0 0 16 16" aria-hidden="true"><path d="${d}"/></svg>`;
const TRASH = svg('M3 4.5h10M6.5 4.5V3h3v1.5M4.5 4.5l.5 8.5h6l.5-8.5');
// 今天、昨天只写时间，今年的不写年份
function when(t) {
  const d = new Date(t), now = new Date(), hm = d.toLocaleTimeString('zh-CN', { hour: '2-digit', minute: '2-digit', hour12: false });
  const days = Math.round((new Date(now).setHours(0, 0, 0, 0) - new Date(d).setHours(0, 0, 0, 0)) / 864e5);
  return days === 0 ? `今天 ${hm}` : days === 1 ? `昨天 ${hm}` : `${d.getFullYear() === now.getFullYear() ? '' : d.getFullYear() + '年'}${d.getMonth() + 1}月${d.getDate()}日 ${hm}`;
}
let files = [], kind = 'all';
function drawFiles() {
  const q = $('#search').value.trim().toLowerCase(), of = k => files.filter(f => k === 'all' || isWord(f.name) === (k === 'word'));
  for (const b of $('#kinds').children) { b.setAttribute('aria-current', b.dataset.kind === kind); }
  const rows = of(kind).filter(f => f.name.toLowerCase().includes(q)).map(f => {
    const word = isWord(f.name), title = f.name.replace(/\.(xlsx|docx)$/i, '');
    const del = el('button', { className: 'icon', title: '移到回收站', ariaLabel: `删除 ${title}`, innerHTML: TRASH });
    del.onclick = guard(async () => { await api('DELETE', '/api/files/' + encodeURIComponent(f.name)); toast('已移到文档目录里的“回收站”文件夹'); showHome(); });
    const link = el('a', { href: '#/' + encodeURIComponent(f.name), title: f.name }, thumb(f, word), el('b', { textContent: title }),
      f.dirty ? el('span', { textContent: '未保存', className: 'dirty' }) : el('time', { textContent: when(f.modified) }));
    return el('div', { className: 'file' }, link, del);
  });
  $('#files').replaceChildren(...rows.length ? rows : [el('div', { className: 'empty' }, el('b', { textContent: q ? '没有找到' : '桌上还是空的' }), q ? '换个词试试' : '拿一张白纸开始，或把 docx、xlsx、csv、txt 拖进来')]);
}
const showHome = guard(async () => {
  document.title = 'Rust WPS';
  $('#editor').hidden = true; $('#home').hidden = false;
  ({ files } = await api('GET', '/api/files'));
  drawFiles();
});
$('#kinds').onclick = e => { const b = e.target.closest('button'); if (b) { kind = b.dataset.kind; drawFiles(); } };
$('#search').oninput = drawFiles;
// 首页的“套用模板”：先选论文，打开后接着选模板
let wantTemplate = false;
$('#btn-tpl').onclick = () => { toast('先选你的论文，打开后再选学校的模板'); $('#paper-input').click(); };
$('#paper-input').onchange = e => { wantTemplate = e.target.files.length > 0; uploadAll([...e.target.files]).finally(() => { if (!location.hash) wantTemplate = false; }); e.target.value = ''; };
const uploadAll = guard(async list => {
  let last;
  for (const f of list) last = (await api('POST', `/api/upload?tz=${encodeURIComponent(tz)}&name=${encodeURIComponent(f.name)}`, new Blob([f]))).name;
  if (list.length === 1) openDoc(last); else showHome();
});
$('#btn-new').onclick = guard(async () => openDoc((await api('POST', '/api/files?kind=sheet')).name));
$('#btn-new-word').onclick = guard(async () => openDoc((await api('POST', '/api/files?kind=word')).name));
// 首页那句话：先建好文件，打开后交给 AI
let wantAsk = '';
const as = () => $('#start').elements.as.value;
$('#start').onchange = () => { $('#want').placeholder = as() === 'word' ? '说说要写什么，例如：一份社团招新通知，附报名方式' : '说说要一张什么表，例如：三月班费收支表，带合计和结余'; };
$('#start').onchange();
$('#want').onkeydown = e => { if (e.key === 'Enter' && !e.shiftKey && !e.isComposing) { e.preventDefault(); $('#start').requestSubmit(); } };
$('#start').onsubmit = guard(async e => {
  e.preventDefault();
  const t = $('#want').value.trim();
  if (!t) return $('#want').focus();
  const { name } = await api('POST', '/api/files?kind=' + as());
  wantAsk = t; $('#want').value = '';
  openDoc(name);
});
const askNow = () => { const t = wantAsk; wantAsk = ''; if (t) ask(t); };
$('#btn-upload').onclick = () => $('#file-input').click();
$('#file-input').onchange = e => { uploadAll([...e.target.files]); e.target.value = ''; };
addEventListener('dragover', e => { if (e.dataTransfer?.types.includes('Files')) { e.preventDefault(); document.body.classList.toggle('drop', !$('#home').hidden); } });
addEventListener('dragleave', e => { if (!e.relatedTarget) document.body.classList.remove('drop'); });
addEventListener('drop', e => { document.body.classList.remove('drop'); if (e.dataTransfer?.files.length) { e.preventDefault(); if (!$('#home').hidden) uploadAll([...e.dataTransfer.files]); } });

// ======== 文档状态 ========
const S = { name: '', sheet: 0, meta: null, clip: null, aiAbort: null, views: {} };
const base = () => '/api/doc/' + encodeURIComponent(S.name);
const sheetName = () => S.meta.sheets[S.sheet].name;

const editor = el('textarea', { className: 'idle', spellcheck: false, ariaLabel: '编辑单元格' });
const grid = new Grid($('#grid'), {
  scroll() { closePopup(); if (editing) placeEditor(); ensureLoaded(); },
  select() { syncSelection(); },
  canPoint, point: insertPoint,
  leave() { if (editing) commit(); editor.focus({ preventScroll: true }); closePopup(); },
  edit() { startEdit(); },
  fill: (s, t) => run({ op: 'auto_fill', source: rangeName(s), target: rangeName(t) }).then(ok => ok && grid.selectRange(t)),
  resize(axis, i, v) {
    const s = grid.sel;
    if (axis === 'col') run({ op: 'column_width', columns: s.r2 === MAX_ROW && i >= s.c1 && i <= s.c2 ? rangeName(s) : colName(i), width: v });
    else run({ op: 'row_height', rows: s.c2 === MAX_COL && i >= s.r1 && i <= s.r2 ? rangeName(s) : String(i), height: v });
  },
  autofit(c) {
    const s = grid.sel;
    run({ op: 'autofit_columns', columns: s.r2 === MAX_ROW && c >= s.c1 && c <= s.c2 ? rangeName(s) : colName(c) });
  },
  menu: showMenu,
});
$('#grid').append(editor);

// 可见区域四周多取一屏，滚动时不会频繁请求
function wanted() {
  return grid.panes().map(p => {
    const h = p.r2 - p.r1 + 1, w = p.c2 - p.c1 + 1, fr = p.r2 <= grid.frozen[0], fc = p.c2 <= grid.frozen[1];
    return {
      need: { r1: p.r1, c1: p.c1, r2: p.r2, c2: p.c2 },
      load: { r1: fr ? p.r1 : Math.max(1, p.r1 - h), r2: fr ? p.r2 : Math.min(MAX_ROW, p.r2 + h), c1: fc ? p.c1 : Math.max(1, p.c1 - w), c2: fc ? p.c2 : Math.min(MAX_COL, p.c2 + w) },
    };
  });
}
let seq = 0, inflight = null;
function ensureLoaded() {
  if (!S.meta || !grid.w) return;
  const w = wanted();
  if (w.every(p => grid.isLoaded(p.need))) return;
  if (inflight && w.every(p => inflight.some(l => l.r1 <= p.need.r1 && l.c1 <= p.need.c1 && l.r2 >= p.need.r2 && l.c2 >= p.need.c2))) return;
  refresh();
}
async function refresh() {
  const my = ++seq, name = S.name, areas = grid.w ? wanted().map(p => p.load) : [];
  inflight = areas;
  try {
    const v = await api('GET', `${base()}/view?tz=${encodeURIComponent(tz)}&sheet=${S.sheet}&range=${areas.map(rangeName).join(',')}`);
    if (my !== seq || name !== S.name) return;
    S.meta = v; S.sheet = v.sheet;
    grid.setMeta(v);
    grid.setCells(v, areas);
    syncAll();
  } finally { if (my === seq) inflight = null; }
  ensureLoaded(); // 冻结或行高变化后，可见范围可能变大
}

// 所有修改排队执行，保证顺序
let queue = Promise.resolve();
const later = f => (queue = queue.then(f, f));
function send(path, body) {
  return later(async () => {
    try { await api('POST', base() + path, body); return true; }
    catch (e) { toast(e.message); return false; }
    finally { await guard(refresh)(); }
  });
}
const run = (...ops) => send('/ops', { ops: ops.map(o => ({ sheet: sheetName(), ...o })) });
const save = () => { if (S.word) return guard(word.save)(); if (editing) commit(); return send('/save').then(ok => ok && syncAll()); };

// ======== 打开 ========
const route = guard(async () => {
  closePopup();
  S.aiAbort?.abort();
  if (editing) commit();
  await queue;
  if (S.word) { await guard(word.close)(); S.word = false; }
  const m = location.hash.match(/^#\/(.+)/);
  if (!m) { S.name = ''; S.meta = null; return showHome(); }
  const name = decodeURIComponent(m[1]);
  $('#home').hidden = true; $('#editor').hidden = false;
  if (name === S.name && !isWord(name)) return;
  document.body.dataset.kind = isWord(name) ? 'word' : 'sheet';
  if (isWord(name)) {
    Object.assign(S, { name, meta: null, word: true });
    $('#notice').hidden = true;
    try { await word.open(name); } catch (e) { S.word = false; toast(e.message); location.hash = ''; return; }
    document.title = name.replace(/\.docx$/i, '');
    $('#doc-name').value = document.title;
    resetChatView();
    if (wantTemplate) { wantTemplate = false; $('[data-w=tpl]').click(); }
    askNow();
    return;
  }
  Object.assign(S, { name, sheet: 0, meta: null, views: {} });
  grid.cells.clear(); grid.loaded = []; grid.scroller.scrollTo(0, 0);
  try { await refresh(); } catch (e) { toast(e.message); location.hash = ''; return; }
  document.title = name.replace(/\.xlsx$/i, '');
  $('#doc-name').value = document.title;
  const w = S.meta.warnings;
  $('#notice').hidden = !w.length;
  const ok = el('button', { textContent: '知道了' }); ok.onclick = () => { $('#notice').hidden = true; };
  if (w.length) $('#notice').replaceChildren(`这个文件里的${w.join('、')}暂不支持，在这里保存后会丢失。首次保存时会把原文件备份到“原始备份”文件夹。`, ok);
  onRefocus(() => editor.focus({ preventScroll: true }));
  resetChatView();
  askNow();
  grid.selectRange({ r1: 1, c1: 1, r2: 1, c2: 1 });
  editor.focus({ preventScroll: true });
});
addEventListener('hashchange', route);
addEventListener('beforeunload', e => { if (S.meta?.dirty) e.preventDefault(); });

$('#btn-home').onclick = () => { location.hash = ''; };
$('#btn-save').onclick = save;
$('#doc-name').onchange = guard(async e => {
  try {
    await queue;
    if (S.word) await word.flush();
    const { name } = await api('PATCH', '/api/files/' + encodeURIComponent(S.name), { to: e.target.value });
    S.name = name; document.title = name.replace(/\.(xlsx|docx)$/i, ''); if (S.word) word.renamed(name);
    history.replaceState(null, '', '#/' + encodeURIComponent(name));
  } finally { e.target.value = S.name.replace(/\.(xlsx|docx)$/i, ''); }
});
$('#doc-name').onkeydown = e => { if (e.key === 'Enter') e.target.blur(); };
$('#btn-export').onclick = e => popupMenu(e.currentTarget, S.word ? [
  ['Word 文件 (.docx)', guard(async () => { await word.flush(); location.href = `${base()}/download`; })],
  ['打印 / 存为 PDF', word.print],
] : [
  ['Excel 文件 (.xlsx)', () => { location.href = `${base()}/download`; }],
  ['当前工作表 (.csv)', () => { location.href = `${base()}/download?format=csv&sheet=${S.sheet}`; }],
]);

// ======== 界面同步 ========
function syncAll() {
  const m = S.meta;
  $('#save-state').textContent = m.dirty ? '未保存' : '已保存';
  $('[data-do=undo]').disabled = !m.can_undo;
  $('[data-do=redo]').disabled = !m.can_redo;
  $('#tabs').replaceChildren(...m.sheets.flatMap((s, i) => {
    if (s.hidden) return [];
    const b = el('button', { textContent: s.name, role: 'tab', ariaSelected: String(i === S.sheet), title: '双击改名，右键更多操作' });
    if (s.color) b.style.boxShadow = `inset 0 -3px ${s.color}`;
    b.onclick = () => { if (i !== S.sheet) gotoSheet(i); };
    b.ondblclick = () => renameSheet(b, i);
    b.oncontextmenu = e => {
      e.preventDefault();
      popupMenu(b, [
        ['重命名', () => renameSheet(b, i)],
        ['复制', () => run({ op: 'duplicate_sheet', sheet: s.name })],
        [m.grid ? '隐藏网格线' : '显示网格线', () => run({ op: 'grid_lines', sheet: s.name, show: !m.grid })],
        ['删除', () => run({ op: 'delete_sheet', sheet: s.name })],
      ]);
    };
    return [b];
  }));
  syncSelection();
}
function gotoSheet(i) {
  if (editing) commit();
  S.views[S.sheet] = [grid.sel, grid.sx, grid.sy];
  const [sel, x, y] = S.views[i] ?? [{ r1: 1, c1: 1, r2: 1, c2: 1 }, 0, 0];
  later(async () => {
    S.sheet = i; grid.cells.clear(); grid.loaded = [];
    await guard(refresh)();
    grid.selectRange(sel); grid.grow(); grid.scroller.scrollTo(x, y);
    editor.focus({ preventScroll: true });
  });
}
function renameSheet(tab, i) {
  const old = S.meta.sheets[i].name, input = el('input', { value: old });
  input.style.width = '100px';
  tab.replaceWith(input); input.select();
  let done = false;
  const end = ok => { if (done) return; done = true; if (ok && input.value.trim() && input.value !== old) run({ op: 'rename_sheet', sheet: old, name: input.value }); else syncAll(); editor.focus({ preventScroll: true }); };
  input.onblur = () => end(true);
  input.onkeydown = e => { if (e.isComposing) return; if (e.key === 'Enter' || e.key === 'Escape') { e.preventDefault(); end(e.key === 'Enter'); } };
}
// 焦点留在表格里，否则接着按回车会再次触发按钮
$('#sheet-foot').addEventListener('mousedown', e => { if (editing) commit(); if (e.target.closest('button')) e.preventDefault(); });
$('#add-sheet').onclick = () => run({ op: 'add_sheet' }).then(ok => ok && gotoSheet(S.meta.sheets.length - 1));

let statTimer;
function syncSelection() {
  if (!S.meta) return;
  const a = grid.active, cell = grid.cell(a.r, a.c), st = cell?.st ?? {}, name = rangeName(grid.sel);
  if (document.activeElement !== $('#cell-ref')) $('#cell-ref').value = name;
  if (!editing) $('#formula').value = cell?.content ?? '';
  if (!editing) placeEditor();
  for (const b of document.querySelectorAll('[data-toggle]')) b.ariaPressed = String(!!st[b.dataset.key]);
  for (const b of document.querySelectorAll('[data-align]')) b.ariaPressed = String(st.ha === b.dataset.align);
  $('#font-size').value = st.sz ?? 12;
  const nf = $('#num-fmt'); nf.value = st.nf ?? 'general'; if (nf.selectedIndex < 0) nf.value = '';
  $('#scope').textContent = `选中 ${name}`;
  clearTimeout(statTimer);
  const s = grid.sel;
  $('#stats').textContent = '';
  if (s.r1 === s.r2 && s.c1 === s.c2) return;
  statTimer = setTimeout(async () => {
    try {
      const v = await api('GET', `${base()}/stats?sheet=${S.sheet}&range=${name}`);
      if (rangeName(grid.sel) !== name) return;
      const f = n => n.toLocaleString('zh-CN', { maximumFractionDigits: 2 });
      $('#stats').textContent = v.numbers ? `求和 ${f(v.sum)}　平均 ${f(v.avg)}　计数 ${v.count}` : v.count ? `计数 ${v.count}` : '';
    } catch { /* 统计只是辅助信息 */ }
  }, 150);
}
$('#cell-ref').onfocus = e => e.target.select();
$('#cell-ref').onkeydown = e => {
  if (e.key !== 'Enter') return;
  e.preventDefault(); // 焦点马上转到编辑框，不能让这个回车跟过去
  const r = parseRange(e.target.value);
  if (!r) return toast('请输入 B5 或 A1:C10 这样的位置');
  editor.focus({ preventScroll: true });
  grid.selectRange(r); grid.reveal(r.r1, r.c1);
};

// ======== 单元格编辑 ========
// 编辑框平时透明但一直有焦点，敲键盘或用输入法时直接进入编辑。
let editing = false, origin = '', target = null, pointAt = null, overwrite = false;
const formula = $('#formula');

function placeEditor() {
  const { r, c } = editing ? target : grid.active;
  const b = grid.rect(grid.merge(r, c) ?? { r1: r, c1: c, r2: r, c2: c });
  const st = grid.cell(r, c)?.st ?? { sz: 12 };
  Object.assign(editor.style, {
    left: b.x + 'px', top: b.y + 'px', fontSize: st.sz * 4 / 3 + 'px',
    width: b.w - 1 + 'px', height: b.h - 1 + 'px', minHeight: 0,
  });
  if (!editing) return;
  editor.style.width = Math.min(Math.max(b.w - 1, measure(editor.value, st.sz * 4 / 3) + 14), Math.max(b.w, grid.w - b.x - 20)) + 'px';
  editor.style.height = Math.max(b.h - 1, editor.scrollHeight) + 'px';
}
const ctx = document.createElement('canvas').getContext('2d');
function measure(t, px) { ctx.font = `${px}px ${getComputedStyle(editor).fontFamily}`; return Math.max(...t.split('\n').map(l => ctx.measureText(l).width)); }

function startEdit(text, fromBar = false) {
  if (editing || S.aiAbort) return S.aiAbort && toast('AI 正在修改，完成后再编辑');
  editing = true;
  overwrite = text !== undefined;
  target = { ...grid.active, sheet: sheetName() };
  origin = grid.cell(target.r, target.c)?.content ?? '';
  editor.classList.remove('idle');
  if (text === undefined) { editor.value = origin; editor.setSelectionRange(origin.length, origin.length); }
  if (!fromBar) { formula.value = editor.value; editor.focus({ preventScroll: true }); }
  grid.reveal(target.r, target.c);
  placeEditor();
}
function endEdit() {
  editing = false; pointAt = null; grid.point = null;
  editor.value = ''; editor.classList.add('idle');
  editor.focus({ preventScroll: true });
  syncSelection(); grid.draw();
}
function commit() {
  const text = editor.value, t = target;
  endEdit();
  if (text === origin) return;
  if (!text.startsWith('=')) grid.preview(t.r, t.c, text.replace(/^'/, ''));
  run({ op: 'set_cells', sheet: t.sheet, start: cellName(t.r, t.c), values: [[text]] });
}
editor.addEventListener('compositionstart', () => { if (!editing) startEdit(''); });
editor.addEventListener('input', () => {
  if (!editing) startEdit(editor.value);
  if (!editing) { editor.value = ''; return; }
  pointAt = null; grid.point = null;
  formula.value = editor.value;
  placeEditor();
});
formula.onfocus = () => { if (!editing) startEdit(undefined, true); };
formula.oninput = () => { if (!editing) startEdit(undefined, true); if (editing) { editor.value = formula.value; pointAt = null; placeEditor(); } };

// 写公式时点单元格，直接填入引用
const activeInput = () => document.activeElement === formula ? formula : editor;
function canPoint() {
  if (!editing) return false;
  const i = activeInput(), before = i.value.slice(0, i.selectionStart);
  return i.value.startsWith('=') && (pointAt || /[=+\-*/^&(,:;<>]\s*$/.test(before));
}
function insertPoint(span, moving) {
  const i = activeInput();
  if (!pointAt || (!moving && i.selectionStart !== pointAt[1])) pointAt = [i.selectionStart, i.selectionStart];
  const t = rangeName(span);
  i.setRangeText(t, pointAt[0], pointAt[1], 'end');
  pointAt = [pointAt[0], pointAt[0] + t.length];
  if (i === editor) formula.value = editor.value; else editor.value = formula.value;
  placeEditor();
}

function move(dr, dc, extend, jump) {
  const from = extend ? grid.head : grid.active;
  let { r, c } = from;
  if (jump) {
    // 跳到数据边缘
    const [ur, uc] = S.meta.used;
    if (dr) r = dr > 0 ? (r < ur ? ur : r) : 1;
    if (dc) c = dc > 0 ? (c < uc ? uc : c) : 1;
  } else {
    const m = grid.merge(r, c);
    r += dr; c += dc;
    if (m && !extend) { if (dr > 0) r = m.r2 + 1; if (dc > 0) c = m.c2 + 1; }
    while (dr && r > 1 && r < MAX_ROW && !grid.rows.size(r)) r += dr;
    while (dc && c > 1 && c < MAX_COL && !grid.cols.size(c)) c += dc;
  }
  grid.select(r, c, extend);
}
function onKey(e) {
  if (e.isComposing || e.keyCode === 229) return;
  const mod = e.ctrlKey || e.metaKey, k = e.key;
  if (editing) {
    if (k === 'Escape') { e.preventDefault(); endEdit(); }
    else if (k === 'Enter' && e.altKey) { e.preventDefault(); editor.setRangeText('\n', editor.selectionStart, editor.selectionEnd, 'end'); formula.value = editor.value; placeEditor(); }
    else if (k === 'Enter') { e.preventDefault(); commit(); move(e.shiftKey ? -1 : 1, 0); }
    else if (k === 'Tab') { e.preventDefault(); commit(); move(0, e.shiftKey ? -1 : 1); }
    else if (mod && k.toLowerCase() === 's') { e.preventDefault(); save(); }
    else if (k.startsWith('Arrow') && overwrite && e.target === editor && !editor.value.startsWith('=')) {
      e.preventDefault(); commit(); arrow(e);
    }
    return;
  }
  if (e.target !== editor) return;
  const page = Math.max(1, Math.floor(grid.h / 25) - 3);
  if (mod) {
    const f = {
      z: () => e.shiftKey ? act.redo() : act.undo(), y: () => act.redo(), s: save,
      b: () => toggle('bold'), i: () => toggle('italic'), u: () => toggle('underline'),
      a: () => grid.pick({ zone: 'corner' }), Home: () => grid.select(1, 1), End: () => grid.select(...S.meta.used),
    }[k.length === 1 ? k.toLowerCase() : k];
    if (f) { e.preventDefault(); f(); return; }
    if (k.startsWith('Arrow')) { e.preventDefault(); arrow(e); }
    return;
  }
  const f = {
    Enter: () => move(e.shiftKey ? -1 : 1, 0), Tab: () => move(0, e.shiftKey ? -1 : 1), F2: () => startEdit(),
    Delete: () => run({ op: 'clear', range: rangeName(grid.sel) }), Backspace: () => run({ op: 'clear', range: rangeName(grid.sel) }),
    PageDown: () => move(page, 0, e.shiftKey), PageUp: () => move(-page, 0, e.shiftKey),
    Home: () => grid.select(grid.head.r, 1, e.shiftKey), Escape: () => { grid.marks = null; S.clip = null; grid.draw(); closePopup(); },
  }[k];
  if (f) { e.preventDefault(); f(); } else if (k.startsWith('Arrow')) { e.preventDefault(); arrow(e); }
}
function arrow(e) {
  const [dr, dc] = { ArrowUp: [-1, 0], ArrowDown: [1, 0], ArrowLeft: [0, -1], ArrowRight: [0, 1] }[e.key];
  move(dr, dc, e.shiftKey, e.ctrlKey || e.metaKey);
}
editor.addEventListener('keydown', onKey);
formula.addEventListener('keydown', onKey);

// ======== 剪贴板 ========
const clean = t => t.replace(/\r\n?/g, '\n').replace(/\n$/, '');
const quote = t => /[\t\n"]/.test(t) ? `"${t.replaceAll('"', '""')}"` : t;
function onCopy(e, cut) {
  if (editing) return;
  e.preventDefault();
  const s = { ...grid.sel }, [ur, uc] = S.meta.used;
  const a = { r1: s.r1, c1: s.c1, r2: s.r2 === MAX_ROW ? Math.max(s.r1, ur) : s.r2, c2: s.c2 === MAX_COL ? Math.max(s.c1, uc) : s.c2 };
  S.clip = { sheet: sheetName(), range: rangeName(s), cut, rows: a.r2 - a.r1 + 1, cols: a.c2 - a.c1 + 1, text: null };
  grid.marks = s; grid.draw();
  if (grid.isLoaded(a)) {
    const lines = [];
    for (let r = a.r1; r <= a.r2; r++) {
      const row = [];
      for (let c = a.c1; c <= a.c2; c++) row.push(quote(grid.cell(r, c)?.text ?? ''));
      lines.push(row.join('\t'));
    }
    S.clip.text = lines.join('\n');
    e.clipboardData.setData('text/plain', S.clip.text || ' ');
  } else {
    // 选区超出已加载范围，只能异步从服务器取完整内容
    const clip = S.clip;
    guard(async () => {
      clip.text = clean(await api('GET', `${base()}/tsv?sheet=${S.sheet}&range=${clip.range}`));
      if (!navigator.clipboard) throw new Error('选区较大，浏览器不允许复制到其他程序；在本表格内粘贴不受影响');
      await navigator.clipboard.writeText(clip.text);
    })();
    e.clipboardData.setData('text/plain', ' ');
  }
}
function parseTsv(text) {
  const rows = [[]];
  let v = '', q = false;
  for (let i = 0; i < text.length; i++) {
    const ch = text[i];
    if (q) { if (ch !== '"') v += ch; else if (text[i + 1] === '"') { v += ch; i++; } else q = false; }
    else if (ch === '"' && !v) q = true;
    else if (ch === '\t') { rows.at(-1).push(v); v = ''; }
    else if (ch === '\n') { rows.at(-1).push(v); v = ''; rows.push([]); }
    else v += ch;
  }
  rows.at(-1).push(v);
  return rows;
}
editor.addEventListener('copy', e => onCopy(e, false));
editor.addEventListener('cut', e => onCopy(e, true));
editor.addEventListener('paste', async e => {
  if (editing) return;
  e.preventDefault();
  const text = clean(e.clipboardData.getData('text/plain')), s = grid.sel, clip = S.clip;
  if (clip && (clip.text === null || clean(clip.text) === text || text === ' ')) {
    // 选区是来源的整数倍时重复填满
    const sr = s.r2 === MAX_ROW ? 1 : s.r2 - s.r1 + 1, sc = s.c2 === MAX_COL ? 1 : s.c2 - s.c1 + 1;
    let nr = sr % clip.rows ? 1 : sr / clip.rows, nc = sc % clip.cols ? 1 : sc / clip.cols;
    if (clip.cut || nr * nc > 1000) nr = nc = 1;
    const ops = [];
    for (let i = 0; i < nr; i++) for (let j = 0; j < nc; j++) {
      ops.push({ op: 'copy', sheet: clip.sheet, range: clip.range, to_sheet: sheetName(), to: cellName(s.r1 + i * clip.rows, s.c1 + j * clip.cols), cut: clip.cut });
    }
    if (clip.cut) S.clip = null;
    grid.marks = null;
    if (await run(...ops)) grid.selectRange({ r1: s.r1, c1: s.c1, r2: s.r1 + nr * clip.rows - 1, c2: s.c1 + nc * clip.cols - 1 });
  } else if (text) {
    S.clip = null; grid.marks = null;
    const rows = parseTsv(text), cols = Math.max(...rows.map(r => r.length));
    if (await run({ op: 'set_cells', start: cellName(s.r1, s.c1), values: rows })) {
      grid.selectRange({ r1: s.r1, c1: s.c1, r2: s.r1 + rows.length - 1, c2: s.c1 + cols - 1 });
    }
  }
});

// ======== 工具栏 ========
$('#font-size').append(...[9, 10, 11, 12, 14, 16, 18, 20, 24, 28, 36, 48].map(n => el('option', { value: n, textContent: n })));
const format = props => run({ op: 'format', ranges: [rangeName(grid.sel)], ...props });
const current = () => grid.cell(grid.active.r, grid.active.c)?.st ?? {};
const toggle = p => format({ [p]: !current()[$(`[data-toggle=${p}]`).dataset.key] });

function sort(descending) {
  const s = grid.sel, a = grid.active, [ur, uc] = S.meta.used;
  const single = s.r1 === s.r2 && s.c1 === s.c2 || s.r2 === MAX_ROW;
  const area = single ? { r1: 1, c1: 1, r2: ur, c2: uc } : s;
  // 首行全是文字而下一行该列不是，就当作表头
  const kinds = r => { const v = []; for (let c = area.c1; c <= area.c2; c++) { const x = grid.cell(r, c); if (x?.text) v.push(x.kind); } return v; };
  const top = kinds(area.r1), next = kinds(area.r1 + 1);
  const has_header = top.length > 0 && top.every(k => k === 't') && (single || next.some(k => k !== 't'));
  run({ op: 'sort', range: rangeName(area), by: colName(a.c), descending, has_header });
}
let lastLimit = '60';
const FUNCTIONS = [['IF', '按条件给两种结果'], ['SUMIF', '只加符合条件的'], ['COUNTIF', '数符合条件的有几个'], ['VLOOKUP', '到另一张表里查'], ['ROUND', '四舍五入'], ['RANK', '排第几名'], ['TODAY', '今天的日期'], ['LEFT', '取前几个字'], ['CONCATENATE', '把几段文字连起来']];
/** 自动计算：选了多个格子就算这些，写在下面（只选一行时写在右边）；一个格子就算上面或左边连着的数 */
const total = guard(async f => {
  const s = { ...grid.sel }, [ur, uc] = S.meta.used, one = s.r1 === s.r2 && s.c1 === s.c2, sheet = sheetName(), ops = [];
  const count = async r => (await api('GET', `${base()}/stats?sheet=${S.sheet}&range=${rangeName(r)}`)).numbers;
  const put = (r, c, range) => ops.push({ op: 'set_cells', sheet, start: cellName(r, c), values: [[`=${f}(${rangeName(range)})`]] });
  if (one) {
    // 连着的数有多长：先翻倍试到不成立，再折半找到头
    const reach = async at => {
      const ok = async n => { const r = at(n); return !!r && await count(r) === n; };
      let lo = 0, hi = 1; while (await ok(hi)) { lo = hi; hi *= 2; }
      while (hi - lo > 1) { const m = lo + hi >> 1; if (await ok(m)) lo = m; else hi = m; }
      return lo;
    };
    const { r, c } = grid.active, up = await reach(n => r - n < 1 ? null : { r1: r - n, c1: c, r2: r - 1, c2: c }), left = up ? 0 : await reach(n => c - n < 1 ? null : { r1: r, c1: c - n, r2: r, c2: c - 1 });
    if (up) put(r, c, { r1: r - up, c1: c, r2: r - 1, c2: c }); else if (left) put(r, c, { r1: r, c1: c - left, r2: r, c2: c - 1 });
  } else {
    if (s.r2 === MAX_ROW) s.r2 = ur; if (s.c2 === MAX_COL) s.c2 = uc;
    if (s.r1 === s.r2) { if (await count(s)) put(s.r1, s.c2 + 1, s); }
    else if (s.c2 - s.c1 < 60) { for (let c = s.c1; c <= s.c2; c++) { const r = { ...s, c1: c, c2: c }; if (await count(r)) put(s.r2 + 1, c, r); } }
    else return toast('一次最多算 60 列');
  }
  if (!ops.length) return toast('先选中要算的数字');
  const at = parseRange(ops[0].start), full = !one && ops.find(o => { const p = parseRange(o.start); return grid.cell(p.r1, p.c1)?.content; });
  if (full) return toast(`${full.start} 里已经有内容，先清空或者选别的地方`);
  if (await run(...ops)) grid.selectRange(at);
});
const act = {
  undo: () => send('/undo'), redo: () => send('/redo'),
  merge() {
    const s = grid.sel, on = grid.merges.some(m => m.r1 >= s.r1 && m.r2 <= s.r2 && m.c1 >= s.c1 && m.c2 <= s.c2);
    if (!on && s.r1 === s.r2 && s.c1 === s.c2) return toast('先选中要合并的多个单元格');
    run({ op: on ? 'unmerge' : 'merge', range: rangeName(s) });
  },
  'sort-asc': () => sort(false), 'sort-desc': () => sort(true),
  freeze(b) {
    const [r, c] = grid.frozen, a = grid.active, f = (rows, columns) => () => run({ op: 'freeze', rows, columns }), on = (y, x) => r === y && c === x;
    panel(b, 316, done => [caption('滚动时哪些行列不动'), tiles(4, [
      ['不冻结', frozenArt(0, 0), done(f(0, 0)), on(0, 0)], ['首行', frozenArt(1, 0), done(f(1, 0)), on(1, 0)], ['首列', frozenArt(0, 1), done(f(0, 1)), on(0, 1)],
      ['到光标处', frozenArt(2, 2), done(f(a.r - 1, a.c - 1)), false]])]);
  },
  rules(b) {
    const range = rangeName(grid.sel), add = rule => run({ op: 'conditional_format', range, rule });
    const red = { fill_color: '#FFC7CE', font_color: '#9C0006' }, green = { fill_color: '#C6EFCE', font_color: '#006100' }, yellow = { fill_color: '#FFEB9C', font_color: '#7F6000' };
    const num = el('input', { type: 'number', value: lastLimit, step: 'any', ariaLabel: '比较的数' });
    const cmp = (compare, style) => () => { if (num.value === '') return toast('先填一个数'); lastLimit = num.value; closePopup(); add({ kind: 'compare', compare, value: num.value, style }); };
    panel(b, 316, done => [caption('按数值自动上色'), tiles(3, [
      ['数据条', ruleArt([[.4, '#9ad8a8'], [.9, '#9ad8a8'], [.6, '#9ad8a8'], [.25, '#9ad8a8']]), done(() => add({ kind: 'data_bar', color: '#63BE7B' }))],
      ['红黄绿', ruleArt([[1, '#8fd0a0'], [1, '#ffeb84'], [1, '#fbb48a'], [1, '#f98f90']]), done(() => add({ kind: 'color_scale', colors: ['#F8696B', '#FFEB84', '#63BE7B'] }))],
      ['深浅色', ruleArt([[1, '#7cc992'], [1, '#a9dcb8'], [1, '#d3eedb'], [1, '#f0f9f3']]), done(() => add({ kind: 'color_scale', colors: ['#FFFFFF', '#63BE7B'] }))],
      ['高于平均', ruleArt([[1, '#c6efce'], [0], [1, '#c6efce'], [0]]), done(() => add({ kind: 'above_average', style: green }))],
      ['低于平均', ruleArt([[0], [1, '#ffc7ce'], [0], [1, '#ffc7ce']]), done(() => add({ kind: 'below_average', style: red }))],
      ['重复的值', ruleArt([[1, '#ffeb9c'], [0], [1, '#ffeb9c'], [0]]), done(() => add({ kind: 'duplicates', style: yellow }))]]),
      note(num, button('以上标绿', cmp('greater_or_equal', green)), button('以下标红', cmp('less', red))),
      button('去掉选中区域的条件格式', done(() => run({ op: 'clear_conditional_formats', range })), 'quiet')]);
  },
  sum(b) {
    panel(b, 312, done => [caption('算选中的数，结果写在旁边'),
      note(...[['求和', 'SUM'], ['平均', 'AVERAGE'], ['计数', 'COUNT'], ['最大', 'MAX'], ['最小', 'MIN']].map(([t, f]) => button(t, done(() => total(f))))),
      caption('常用函数'), rows(FUNCTIONS.map(([f, d]) => [f, d, done(() => { editor.focus({ preventScroll: true }); startEdit(`=${f}(`); if (!editing) return; formula.value = editor.value = `=${f}(`; editor.setSelectionRange(99, 99); placeEditor(); })]))]);
  },
};
// 点工具栏前先提交正在编辑的内容，并且不抢走焦点
$('#toolbar').addEventListener('mousedown', e => { if (editing) commit(); if (e.target.closest('button')) e.preventDefault(); });
$('#toolbar').addEventListener('click', e => {
  const b = e.target.closest('button');
  if (!b) return;
  const { do: d, toggle: t, align, pop } = b.dataset;
  if (d) act[d](b);
  if (t) toggle(t);
  if (align) format({ align: current().ha === align ? 'general' : align });
  if (pop === 'border') {
    const r = [rangeName(grid.sel)], f = (kind, line = 'thin') => () => run({ op: 'border', ranges: r, kind, line });
    panel(b, 316, done => [tiles(4, [['全部框线', '111111', 'all'], ['外框', '111100', 'outer'], ['内部', '000011', 'inner'], ['无框线', '000000', 'none'], ['上框线', '100000', 'top'], ['下框线', '010000', 'bottom'], ['左框线', '001000', 'left'], ['右框线', '000100', 'right']].map(([t, on, k]) => [t, borderArt(on), done(f(k))])),
      button('粗外框', done(f('outer', 'medium')))]);
  } else if (pop) palette(b, c => format({ [pop]: c }));
});
upgrade($('#num-fmt'), sel => { if (editing) commit(); panel(sel, 270, done => [rows([...sel.options].filter(o => !o.hidden).map(o => [...o.textContent.split(' '), o.value]).map(([t, eg, v]) => [t, v === undefined ? '1234.5' : eg, done(() => format({ number_format: v ?? eg })), sel.value === (v ?? eg)]))]); });
$('#num-fmt').onchange = e => { format({ number_format: e.target.value }); editor.focus({ preventScroll: true }); };
$('#font-size').onchange = e => { format({ font_size: +e.target.value }); editor.focus({ preventScroll: true }); };

function showMenu(e) {
  const s = grid.sel, nr = s.r2 - s.r1 + 1, nc = s.c2 - s.c1 + 1, items = [];
  if (s.r2 !== MAX_ROW) items.push([`在上方插入 ${nr} 行`, () => run({ op: 'insert_rows', at: s.r1, count: nr })], [`删除 ${nr} 行`, () => run({ op: 'delete_rows', at: s.r1, count: nr })]);
  if (s.c2 !== MAX_COL) items.push([`在左侧插入 ${nc} 列`, () => run({ op: 'insert_columns', at: colName(s.c1), count: nc })], [`删除 ${nc} 列`, () => run({ op: 'delete_columns', at: colName(s.c1), count: nc })]);
  if (s.c2 !== MAX_COL) items.push(['列宽适应内容', () => run({ op: 'autofit_columns', columns: `${colName(s.c1)}:${colName(s.c2)}` })]);
  const range = rangeName(s);
  items.push(null, ['清除内容', () => run({ op: 'clear', range })], ['清除格式', () => run({ op: 'clear', range, what: 'formats' }, { op: 'clear_conditional_formats', range })],
    null, ['让 AI 处理选中区域', () => $('#prompt').focus()]);
  popupMenu(null, items, { x: e.clientX, y: e.clientY });
}

// ======== AI ========
const chat = $('#chat');
const IDEAS = ['美化这张表格，商务简洁一些', '统一日期和金额的格式', '在表格下方加一行合计', '把异常或重复的数据标出来', '检查公式有没有错误'];
function resetChatView() { chat.replaceChildren(); $('#ai').hidden = true; }
function add(cls, text) {
  $('#ai').hidden = false;
  const n = el('div', { className: cls, textContent: text });
  chat.append(n); chat.scrollTop = chat.scrollHeight;
  return n;
}
function busy(on) {
  $('#send').textContent = on ? '停止' : '发送';
  $('#chat-clear').disabled = on;
}
async function ask(text) {
  if (S.aiAbort || !text.trim()) return;
  if (editing) commit();
  const abort = S.aiAbort = new AbortController(), name = S.name;
  busy(true);
  await queue;
  const W = S.word;
  if (W) try { await word.begin(); } catch (e) { S.aiAbort = null; busy(false); return toast(e.message); }
  const reload = guard(W ? word.refresh : refresh), stamp = () => W ? word.mark() : S.meta.version, before = stamp();
  add('msg user', text);
  const steps = add('steps busy', '');
  let end = null;
  try {
    const r = await fetch(base() + '/ai', {
      method: 'POST', signal: abort.signal, headers: { 'x-wps': '1', 'content-type': 'application/json' },
      body: JSON.stringify({ prompt: text, ...(W ? word.payload() : { sheet: sheetName(), selection: rangeName(grid.sel) }) }),
    });
    if (!r.ok) throw new Error((await r.json()).error);
    const reader = r.body.pipeThrough(new TextDecoderStream()).getReader();
    for (let buf = '', x; !(x = await reader.read()).done;) {
      buf += x.value;
      const lines = buf.split('\n'); buf = lines.pop();
      for (const l of lines) {
        const m = JSON.parse(l);
        if (m.type === 'step') {
          steps.append(el('div', { textContent: m.text }));
          chat.scrollTop = chat.scrollHeight;
          if (m.changed && S.name === name) await reload();
        } else end = m;
      }
    }
    end ??= { type: 'error', text: '连接中断了，已经做的修改保留着' };
  } catch (e) {
    end = { type: 'error', text: abort.signal.aborted ? '已停止，已经做的修改保留着' : e.message };
  }
  steps.classList.remove('busy');
  if (!steps.childElementCount) steps.remove();
  S.aiAbort = null; busy(false);
  if (S.name !== name) return;
  if (abort.signal.aborted) await new Promise(r => setTimeout(r, 200)); // 等服务端收尾
  await reload();
  if (W) word.end();
  add(end.type === 'done' ? 'msg' : 'msg error', end.text);
  if (stamp() !== before && (W ? word.canUndo() : S.meta.can_undo)) {
    const v = stamp(), b = el('button', { className: 'after', textContent: '撤销这次修改' });
    b.onclick = async () => {
      if (stamp() !== v) return toast('之后又有别的修改，请用 Ctrl+Z 逐步撤销');
      if (await (W ? word.undo() : act.undo())) { b.textContent = '已撤销'; b.disabled = true; }
    };
    chat.append(b); chat.scrollTop = chat.scrollHeight;
  }
}
$('#ask').onsubmit = e => {
  e.preventDefault();
  if (S.aiAbort) return S.aiAbort.abort();
  const p = $('#prompt'), t = p.value;
  if (t.trim()) { p.value = ''; ask(t); }
};
$('#prompt').onkeydown = e => { if (e.key === 'Enter' && !e.shiftKey && !e.isComposing) { e.preventDefault(); if (!S.aiAbort) $('#ask').requestSubmit(); } };
$('#chat-clear').onclick = guard(async () => { await api('DELETE', base() + '/ai'); resetChatView(); });
$('#ai-close').onclick = () => { $('#ai').hidden = true; };
$('#btn-ai').onclick = e => popupMenu(e.currentTarget, [...(S.word ? word.ideas : IDEAS).map(t => [t, () => { $('#prompt').value = t; $('#prompt').focus(); }]),
  ...(chat.childElementCount && $('#ai').hidden ? [null, ['看看之前的对话', () => { $('#ai').hidden = false; }]] : [])]);
addEventListener('keydown', e => { if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === 'k') { e.preventDefault(); $($('#editor').hidden ? '#want' : '#prompt').focus(); } });
route();

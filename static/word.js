// 文字文档编辑器：ProseMirror 负责编辑，服务端负责 docx 读写和 AI
import * as PM from '/prosemirror.js';
import { schema, sheetCss, effective, labelText, fmt, newNum, paraKeys, paste, single, LATIN, PX, runCss } from '/word-schema.js';
import { panel, tiles, rows, caption, note, button, upgrade, borderArt, lineArt, paperArt } from '/kit.js';
import { $, el, toast, api, guard, closePopup, openPopup, popupMenu, palette, onRefocus } from '/ui.js';

const { EditorState, Plugin, PluginKey, TextSelection, NodeSelection, EditorView, Decoration, DecorationSet, Slice, Fragment } = PM;
const N = schema.nodes, M = schema.marks;
let view = null, name = '', version = 0, dirty = false, synced = null, edits = 0, aiTr = null, conflict = false;
const base = () => '/api/word/' + encodeURIComponent(name);
const docBase = () => '/api/doc/' + encodeURIComponent(name);
const A = () => view.state.doc.attrs;

// ======== 与服务端同步 ========
let queue = Promise.resolve(), timer;
const later = f => (queue = queue.then(f, f));
function schedule() { clearTimeout(timer); timer = setTimeout(() => flush().catch(e => toast(e.message)), 500); }
/** 只发送变化的那一段顶层内容 */
function flush(force) {
  clearTimeout(timer);
  return later(async () => {
    const doc = view?.state.doc;
    if (!doc || (doc === synced && !force)) return;
    if (conflict && !force) throw new Error('这个文档在别处被改过，请先在上方选择保留哪一份');
    const a = synced, max = Math.min(a.childCount, doc.childCount);
    let from = 0, end = 0;
    while (from < max && a.child(from) === doc.child(from)) from++;
    while (end < max - from && a.child(a.childCount - 1 - end) === doc.child(doc.childCount - 1 - end)) end++;
    if (force) from = end = 0;
    const nodes = [];
    for (let i = from; i < doc.childCount - end; i++) nodes.push(doc.child(i).toJSON());
    try {
      const r = await api('POST', base(), { version, force: !!force, from, to: a.childCount - end, nodes, attrs: force || doc.attrs !== a.attrs ? doc.attrs : undefined });
      version = r.version; synced = doc; dirty = true; status();
    } catch (e) {
      if (e.message !== 'conflict') throw e;
      conflict = true; showConflict();
      throw new Error('这个文档在别处被改过');
    }
  });
}
function showConflict() {
  const mine = el('button', { textContent: '保留这里的内容' }), theirs = el('button', { textContent: '载入最新内容' });
  mine.onclick = guard(async () => { await flush(true); conflict = false; $('#notice').hidden = true; });
  theirs.onclick = guard(async () => { conflict = false; $('#notice').hidden = true; await load(); });
  $('#notice').replaceChildren('这个文档在另一个窗口里改过，两边内容不一样。', mine, theirs);
  $('#notice').hidden = false;
}
function status() { $('#save-state').textContent = dirty || view?.state.doc !== synced ? '未保存' : '已保存'; }

// ======== 编号、行高 ========
const labelKey = new PluginKey('labels');
function labels(doc) {
  const a = doc.attrs, counts = {}, decos = [], eff = {}, nums = new Map(a.nums.map(n => [n.id, n]));
  doc.descendants((n, pos) => {
    if (n.type !== N.para) return n.type !== N.rawblock && n.type !== N.toc;
    const st = eff[n.attrs.style ?? ''] ??= effective(a, n.attrs.style), p = n.attrs;
    let style = '', label = null, max = 0;
    const id = p.num ?? st.p.num, lvl = Math.max(0, Math.min(p.lvl ?? st.p.lvl ?? 0, 8)), num = id ? nums.get(id) : null, L = num?.levels?.[lvl];
    if (L) {
      const c = counts[num.group] ??= [];
      c[lvl] = (c[lvl] ?? L.start - 1) + 1; c.length = lvl + 1;
      for (let i = 0; i < lvl; i++) c[i] ??= num.levels[i]?.start ?? 1;
      label = labelText(num, c, lvl);
      const own = p.num == null ? st.p : {}; // 编号来自样式时，样式自己的缩进优先
      const left = p.left ?? own.left ?? L.left, first = p.firstCh == null ? p.first ?? own.first ?? L.first : null;
      if (left != null) style += `padding-left:${left}pt;`;
      if (first != null) style += `text-indent:${first}pt;`;
      if (first < 0) style += `--hang:${-first}pt;`;
    }
    // 对齐到文档网格时，行高取决于段内最大的字
    n.forEach(c => { const s = c.marks.find(m => m.type === M.size); if (c.isText) max = Math.max(max, s ? s.attrs.v : st.r.size ?? 10); });
    const base = st.r.size ?? 10, cjk = n.childCount && /[\u2e80-\uffef]/.test(n.textContent); max ||= base;
    if (!cjk || a.page.grid && max !== base) style += `--single:${single(max, a.page.grid, cjk ? undefined : LATIN)};`;
    if (label != null || style) decos.push(Decoration.node(pos, pos + n.nodeSize, { ...(label && { 'data-label': label }), ...(style && { style }) }));
    return false;
  });
  return DecorationSet.create(doc, decos);
}
const labelPlugin = new Plugin({
  key: labelKey,
  state: { init: (_, s) => labels(s.doc), apply: (tr, old, _, s) => tr.docChanged ? labels(s.doc) : old },
  props: { decorations(s) { return labelKey.getState(s); } },
});

// ======== 分页 ========
// 页面背景画在固定位置，正文里插入空白把内容推到下一页
const GAP = 24, pageKey = new PluginKey('pages');
const pagePlugin = new Plugin({
  key: pageKey,
  state: { init: () => DecorationSet.empty, apply: (tr, old) => tr.getMeta(pageKey) ?? old.map(tr.mapping, tr.doc) },
  props: { decorations(s) { return pageKey.getState(s); } },
  view: () => ({ update(v, prev) { if (v.state.doc !== prev.doc) { clearTimeout(pageTimer); pageTimer = setTimeout(paginate, 120); } }, destroy() { clearTimeout(pageTimer); } }),
});
let pageTimer, lastBreaks = '', pageCount = 1;
let pages = [], blockPage = [], gap = GAP; // 每页的节、页码、章标题；每个顶层内容所在的页

function gapDom(kind, h, cols) {
  if (kind === 'row') { const td = el('td', { colSpan: cols }); td.style.cssText = `height:${h}px;`; const tr = el('tr', { className: 'gap' }, td); tr.contentEditable = 'false'; return tr; }
  const d = el(kind === 'line' ? 'span' : 'div', { className: 'gap' }); d.style.height = h + 'px'; d.contentEditable = 'false';
  return d;
}
function paginate() {
  if (!view || view.composing) { if (view) pageTimer = setTimeout(paginate, 300); return; }
  const root = view.dom, g = A().page, ph = g.h * PX, box = $('#page-view');
  const scroll = box.scrollTop;
  $('#paper').style.width = g.w * PX + 'px';
  root.style.padding = `${g.top}pt ${g.right}pt 0 ${g.left + (g.gutter ?? 0)}pt`;
  root.classList.add('measuring'); // 先去掉旧的空白，量自然布局
  root.querySelectorAll('.toc > div').forEach(d => d.style.marginTop = '');
  const origin = root.getBoundingClientRect().top;
  const start = i => i * (ph + gap) + g.top * PX, limit = i => i * (ph + gap) + ph - g.bottom * PX;
  const breaks = [];
  let page = 0, shift = 0, fresh = true; // fresh：当前页还没有内容
  const secs = sections(); let sec = 0;
  pages = [{ sec: 0, start: true, heads: [] }]; blockPage = [];
  const mark = () => { for (let i = pages.length; i <= page; i++) pages.push({ sec, start: pages.at(-1).sec !== sec, heads: [] }); };
  const eff = {}, attrs = A();
  let head = null; // 紧挨在前面的标题，不让它单独留在页底
  const cut = (y, pos, kind, cols, keep) => { // 自然位置 y 的内容移到下一页开头
    const h0 = keep && head; if (h0) [y, pos] = head;
    head = null;
    page++; mark();
    const h = start(page) - (y + shift);
    if (h > 0) { breaks.push([pos, kind, Math.round(h * 100) / 100, cols]); shift += h; }
    fresh = !h0;
  };
  const overflow = bottom => { while (bottom + shift > limit(page) + 1 && bottom + shift > start(page + 1)) { page++; mark(); } };

  const walk = (node, pos, dom) => {
    const r = dom.getBoundingClientRect(), top = r.top - origin, bottom = r.bottom - origin;
    if (node.type === N.group) { let p = pos + 1; node.forEach((c, o) => { const d = view.nodeDOM(p + o); if (d) walk(c, p + o, d); }); return; }
    if (node.type === N.sect) {
      const next = secs[++sec]; if (!next) return;
      if (next.kind !== 'continuous') pendingBreak = true;
      else if (fresh) Object.assign(pages[page], { sec, start: pages[page].start || pages[page].sec !== sec });
      return;
    }
    const st = node.type === N.para ? (eff[node.attrs.style ?? ''] ??= effective(attrs, node.attrs.style)).p : {};
    if (pendingBreak || (node.attrs.pbb ?? st.pbb)) { pendingBreak = false; if (!fresh) cut(top, pos, 'block'); }
    if (node.type === N.para) {
      const pbs = []; node.forEach((c, o) => { if (c.type === N.br && c.attrs.page) pbs.push(pos + 1 + o + 1); });
      if (bottom + shift <= limit(page) + 1 && !pbs.length) { fresh = false; return; }
      const end = pos + node.nodeSize - 1;
      let from = pos + 1, y = p => view.coordsAtPos(p, 1);
      for (;;) {
        // 二分查找第一个超出本页的位置，再退到这一行的行首
        const pb = pbs.find(p => p > from), stop = pb ?? end;
        let lo = from, hi = stop;
        const over = p => y(p).bottom - origin + shift > limit(page) + 1;
        if (over(stop === pb ? stop - 1 : stop)) {
          while (lo < hi) { const m = (lo + hi) >> 1; if (over(m)) hi = m; else lo = m + 1; }
          const line = y(lo).top - origin;
          if (lo === from && from === pos + 1) {
            if (fresh) { overflow(bottom); break; }
            cut(top, pos, 'block', 0, true); continue;
          }
          if (lo === from && fresh) { overflow(bottom); break; }
          cut(line, lo, 'line'); fresh = false; from = lo; continue;
        }
        if (pb == null) break;
        if (pb >= end) { pendingBreak = true; break; }
        cut(y(pb).top - origin, pb, 'line'); from = pb;
      }
      fresh = false; return;
    }
    if (bottom + shift <= limit(page) + 1) { fresh = false; return; }
    if (node.type === N.toc) {
      for (const d of dom.children) {
        const b = d.getBoundingClientRect(), t = b.top - origin; // 前面的行已经推下去了，量到的就是推后的位置
        if (t + b.height + shift > limit(page) + 1 && !fresh) { page++; mark(); d.style.marginTop = Math.max(0, start(page) - t - shift) + 'px'; }
        fresh = false;
      }
      return;
    }
    if (node.type === N.table) {
      const rows = [...dom.querySelectorAll('tr:not(.gap)')].filter(t => t.closest('table') === dom.querySelector('table'));
      const cols = PM.TableMap.get(node).width;
      let p = pos + 1, busy = 0, last = null;
      node.forEach((row, _, i) => {
        const rr = rows[i]?.getBoundingClientRect();
        if (rr) {
          const t = rr.top - origin, b = rr.bottom - origin;
          if (busy <= 0) last = [t, p, i];
          if (b + shift > limit(page) + 1 && last && !(fresh && last[2] === 0)) {
            if (last[2] === 0) cut(top, pos, 'block', 0, true); else cut(last[0], last[1], 'row', cols);
            last = null;
          }
          overflow(b); fresh = false;
        }
        let span = 1; row.forEach(c => { span = Math.max(span, c.attrs.rowspan); });
        busy = Math.max(busy - 1, span - 1); p += row.nodeSize;
      });
      return;
    }
    if (!fresh) cut(top, pos, 'block', 0, true);
    overflow(bottom); fresh = false;
  };
  let pendingBreak = false;
  const heads = new Set(attrs.styles.filter(s => /^heading/i.test(s.name)).map(s => s.id));
  const tops = new Set(attrs.styles.filter(s => /^heading 1$/i.test(s.name)).map(s => s.id));
  view.state.doc.forEach((n, pos, i) => {
    const d = view.nodeDOM(pos); if (!d?.getBoundingClientRect) return;
    const first = fresh, was = page;
    walk(n, pos, d);
    blockPage[i] = page; // 跨页的内容在下面改成起始页
    if (n.type === N.para && page > was) { if (!breaks.some(b => b[0] === pos)) blockPage[i] = was; }
    if (tops.has(n.attrs.style) && n.textContent.trim()) pages[page].heads.push([d.dataset.label ?? '', n.textContent.trim()]);
    // 连续几级标题一起移动；标题本来就在页首时不用管
    head = heads.has(n.attrs.style) && !first ? head ?? [d.getBoundingClientRect().top - origin, pos] : null;
  });
  root.classList.remove('measuring');
  pageCount = page + 1; numberPages(secs);
  const key = JSON.stringify(breaks);
  if (key !== lastBreaks || pageKey.getState(view.state).find().length !== breaks.length) {
    lastBreaks = key;
    const set = DecorationSet.create(view.state.doc, breaks.map(([p, k, h, c]) => Decoration.widget(p, () => gapDom(k, h, c), { side: -1, ignoreSelection: true, key: `${k}${h}` })));
    view.dispatch(view.state.tr.setMeta(pageKey, set).setMeta('addToHistory', false));
  }
  drawPages();
  box.scrollTop = scroll;
}
/** 各节的页眉页脚设置，最后一节写在页面设置里 */
function sections() {
  const out = []; view.state.doc.forEach(n => { if (n.type === N.sect) out.push(n.attrs.sec ?? {}); });
  return [...out, A().page.sec ?? {}];
}
function numberPages(secs) {
  let n = 0, chapter = ['', ''];
  for (const p of pages) {
    const s = secs[p.sec] ?? {};
    n = p.start && s.start != null ? s.start : n + 1;
    // 奇数页开始的节，页码跳到奇数
    if (p.start && s.start == null && (s.kind === 'oddPage' && n % 2 === 0 || s.kind === 'evenPage' && n % 2)) n++;
    p.n = n; p.label = fmt(n, s.fmt);
    p.chapter = p.heads[0] ?? chapter; chapter = p.heads.at(-1) ?? chapter;
    const i = p.start && s.first ? 2 : A().page.even && n % 2 === 0 ? 1 : 0;
    const fill = t => (t ?? '').replace(/[\ue001-\ue004]/g, c => ({ '\ue001': p.label, '\ue002': pages.length, '\ue003': p.chapter[0], '\ue004': p.chapter[1] })[c]);
    p.hd = fill(s.hd?.[i]); p.ft = fill(s.ft?.[i]);
  }
}
function drawPages() {
  const g = A().page, h = g.h * PX, GAP = gap;
  $('#paper').style.height = pageCount * (h + GAP) - GAP + 'px';
  view.dom.style.minHeight = pageCount * (h + GAP) - GAP + 'px';
  $('#pages').replaceChildren(...Array.from({ length: pageCount }, (_, i) => {
    const p = el('div', { className: 'page' });
    p.style.cssText = `top:${i * (h + GAP)}px;height:${h}px`;
    const head = el('div', { className: 'hf', textContent: pages[i]?.hd ?? '' }); head.style.top = Math.max(10, g.top * PX / 2 - 8) + 'px';
    const foot = el('div', { className: 'hf', textContent: pages[i]?.ft ?? '' }); foot.style.bottom = Math.max(10, g.bottom * PX / 2 - 8) + 'px';
    for (const x of [head, foot]) { x.style.left = g.left + (g.gutter ?? 0) + 'pt'; x.style.right = g.right + 'pt'; }
    p.append(head, foot);
    return p;
  }));
  count();
}
function count() {
  const t = view.state.doc.textBetween(0, view.state.doc.content.size, ' ', n => n.type === N.raw ? n.attrs.text ?? '' : ' ');
  const words = (t.match(/[\u3400-\u9fff\uf900-\ufaff\u3001-\u303f\uff00-\uffef]|[^\s\u3400-\u9fff\uf900-\ufaff\u3001-\u303f\uff00-\uffef]+/g) ?? []).length;
  $('#word-stats').textContent = `共 ${pageCount} 页 · ${words} 字`;
}
let cssFor = null;
function applyCss() {
  const a = A();
  if (cssFor === a) return;
  cssFor = a;
  const g = a.page;
  $('#word-css').textContent = sheetCss(a);
  $('#print-css').textContent = `@page{size:${g.w}pt ${g.h}pt;margin:0}`; // 按屏幕上的分页打印
  clearTimeout(pageTimer); pageTimer = setTimeout(paginate, 0);
}
addEventListener('beforeprint', () => { if (view) { gap = 0; clearTimeout(pageTimer); paginate(); } });
addEventListener('afterprint', () => { if (gap !== GAP) { gap = GAP; if (view) paginate(); } });

// ======== 目录、模板 ========
async function updateToc(at) {
  await flush();
  for (let i = 0; i < 3; i++) { // 目录变长会把正文推后，页码要再算一遍
    clearTimeout(pageTimer); paginate();
    const before = version;
    await api('POST', base() + '/toc', { pages: blockPage.map(p => (pages[p]?.label ?? '').replace(/^- (.*) -$/, '$1')), at });
    aiTr = i ? aiTr : null; await word.refresh();
    if (version === before) break;
  }
}
const hasToc = () => { let has = false; view.state.doc.forEach(n => { has ||= n.type === N.toc; }); return has; };
function tocMenu(b) {
  if (hasToc()) return guard(async () => { await updateToc(); toast('目录和页码已更新'); })();
  guard(() => updateToc(view.state.selection.$from.index(0)))();
}
function templateForm(anchor) {
  const pick = el('button', { type: 'button', className: 'primary', textContent: '选择模板文件' }), input = el('input', { type: 'file', accept: '.docx,.dotx', hidden: true });
  const box = el('div', { className: 'tpl' }, el('b', { textContent: '套用模板' }),
    el('p', { textContent: '选一份学校或导师给的 .docx 模板。会按它的封面、标题、正文、图表、参考文献、页眉页码和目录，重新排好这篇文档。' }),
    el('p', { className: 'tip', textContent: '结果是一个新文件，现在这份不会变。全部在本机完成，不上传，也不用 AI。' }), pick, input);
  pick.onclick = () => input.click();
  input.onchange = guard(async () => {
    const f = input.files[0]; if (!f) return;
    if (!/\.do[ct]x$/i.test(f.name)) throw new Error('只认 .docx 模板。.doc、.wps 请先在 WPS 里另存为 .docx');
    pick.disabled = true; pick.textContent = '正在套用…';
    try {
      await flush();
      const r = await api('POST', base() + '/template', new Blob([f]));
      closePopup(); word.applied = { name: r.name, report: r.report }; location.hash = '/' + encodeURIComponent(r.name);
    } finally { pick.disabled = false; pick.textContent = '选择模板文件'; }
  });
  $('#popup').replaceChildren(box);
  const b = anchor.getBoundingClientRect(); openPopup('dialog', b.left, b.bottom + 4); pick.focus();
}
async function showReport() {
  const r = word.applied; if (r?.name !== name) return;
  word.applied = null;
  if (hasToc()) await updateToc();
  await word.save();
  const list = (t, a) => a.length ? [el('b', { textContent: t }), el('ul', {}, ...a.map(x => el('li', { textContent: x })))] : [];
  const ok = el('button', { textContent: '知道了' }); ok.onclick = () => { $('#notice').hidden = true; };
  $('#notice').replaceChildren(el('div', { className: 'report' }, ...list('已套用模板', r.report.done), ...list('还要你看一下', r.report.todo)), ok);
  $('#notice').hidden = false;
}

// ======== 修改命令 ========
const ranges = s => s.ranges.map(r => [r.$from.pos, r.$to.pos]);
function paras(state = view.state) {
  const out = [];
  for (const [f, t] of ranges(state.selection)) state.doc.nodesBetween(f, t, (n, p) => { if (n.type === N.para) out.push([p, n]); return n.type !== N.para; });
  return out;
}
const go = (tr, scroll = true) => { view.dispatch(scroll ? tr.scrollIntoView() : tr); view.focus(); };
/** 光标处实际生效的格式 */
function current(state = view.state) {
  const { $from, empty } = state.selection, p = $from.parent.type === N.para ? $from.parent : paras(state)[0]?.[1];
  if (!p) return { p: {}, r: {}, node: null };
  const st = effective(state.doc.attrs, p.attrs.style);
  let marks = state.storedMarks ?? $from.marks();
  if (!empty) state.doc.nodesBetween($from.pos, state.selection.to, n => { if (n.isText && marks) { marks = n.marks; return false; } });
  const r = { ...st.r };
  for (const m of marks) { if (m.type === M.font) { if (m.attrs.ascii) r.ascii = m.attrs.ascii; if (m.attrs.ea) r.ea = m.attrs.ea; } else if ('v' in m.attrs) r[m.type.name] = m.attrs.v; }
  const q = { ...st.p }; for (const k of paraKeys) if (p.attrs[k] != null) { if (k === 'line') delete q.linePt; if (k === 'linePt') delete q.line; q[k] = p.attrs[k]; }
  return { p: q, r, st, node: p };
}
/** make(节点, 该段样式) 返回标记；返回 null 表示去掉 */
function setMark(type, make) {
  const { state } = view, tr = state.tr, sel = state.selection;
  if (sel.empty) {
    const m = make(sel.$from.marks().find(m => m.type === type), effective(state.doc.attrs, sel.$from.parent.attrs.style).r);
    return go(m ? tr.addStoredMark(m) : tr.removeStoredMark(type));
  }
  for (const [f, t] of ranges(sel)) state.doc.nodesBetween(f, t, (n, p, parent) => {
    if (!n.isInline) return;
    const a = Math.max(f, p), b = Math.min(t, p + n.nodeSize), m = make(n.marks.find(m => m.type === type), effective(state.doc.attrs, parent.attrs.style).r);
    if (m) tr.addMark(a, b, m); else tr.removeMark(a, b, type);
  });
  go(tr);
}
const setRun = (k, v) => setMark(M[k], (_, st) => v == null || st[k] === v ? null : M[k].create({ v }));
const toggle = k => { const on = !current().r[k]; setMark(M[k], (_, st) => !!st[k] === on ? null : M[k].create({ v: on })); };
function setFont(f) {
  const cjk = /[\u4e00-\u9fff]/.test(f);
  setMark(M.font, old => M.font.create(cjk ? { ascii: f, ea: f } : { ascii: f, ea: old?.attrs.ea ?? null }));
}
function setPara(make, extra) {
  const { state } = view, tr = state.tr;
  if (extra) extra(tr);
  for (const [p, n] of paras(state)) tr.setNodeMarkup(p, null, { ...n.attrs, ...(typeof make === 'function' ? make(n) : make) });
  tr.setStoredMarks(state.storedMarks);
  go(tr);
}
const align = v => setPara(n => ({ align: (effective(A(), n.attrs.style).p.align ?? 'left') === v ? null : v }));
function clearFormat() {
  const { state } = view, tr = state.tr;
  for (const [p, n] of paras(state)) {
    tr.setNodeMarkup(p, null, { ...n.attrs, ...Object.fromEntries(paraKeys.filter(k => !['style', 'num', 'lvl'].includes(k)).map(k => [k, null])), x: null });
    for (const [k, t] of Object.entries(M)) if (k !== 'link' && k !== 'wrap') tr.removeMark(p + 1, p + n.nodeSize - 1, t);
  }
  go(tr);
}
function addNum(tr, kind) {
  const nums = tr.doc.attrs.nums, id = Math.max(0, ...nums.map(n => n.id)) + 1;
  tr.setDocAttribute('nums', [...nums, newNum(id, kind)]);
  return id;
}
const numKind = (attrs, id) => { const n = id && attrs.nums.find(n => n.id === id); return n ? (n.levels[0]?.fmt === 'bullet' ? 'bullet' : 'decimal') : null; };
function toggleList(kind) {
  const ps = paras(), on = ps.length && ps.every(([, n]) => numKind(A(), n.attrs.num ?? effective(A(), n.attrs.style).p.num) === kind);
  if (on) return setPara(n => ({ num: effective(A(), n.attrs.style).p.num ? 0 : null, lvl: null }));
  // 紧接在同类列表后面时延续编号
  const $p = view.state.doc.resolve(ps[0]?.[0] ?? 0), prev = $p.nodeBefore, id = prev?.type === N.para && numKind(A(), prev.attrs.num) === kind ? prev.attrs.num : null;
  let num = id;
  setPara(() => ({ num, lvl: 0, left: null, first: null, firstCh: null }), tr => { num ??= addNum(tr, kind); });
}
function indent(d) {
  setPara(n => {
    const p = n.attrs, st = effective(A(), p.style).p;
    if (p.num ?? st.num) return { lvl: Math.max(0, Math.min(8, (p.lvl ?? st.lvl ?? 0) + d)) };
    return { left: Math.max(0, (p.left ?? st.left ?? 0) + d * 21) || (st.left ? 0 : null) };
  });
}
function setStyle(id) {
  const def = A().styles.find(s => s.default && s.kind === 'paragraph')?.id;
  const { state } = view, tr = state.tr;
  for (const [p, n] of paras(state)) {
    tr.setNodeMarkup(p, null, { ...n.attrs, ...Object.fromEntries(paraKeys.map(k => [k, null])), style: id === def ? null : id, num: n.attrs.num, lvl: n.attrs.lvl });
    // 整段统一的字号、字体会挡住新样式，去掉
    for (const t of [M.size, M.font, M.color]) {
      const vals = []; n.forEach(c => { if (c.isText) vals.push(JSON.stringify(c.marks.find(m => m.type === t)?.attrs)); });
      if (new Set(vals).size === 1) tr.removeMark(p + 1, p + n.nodeSize - 1, t);
    }
  }
  go(tr);
}

function enter(state, dispatch) {
  const { $from, $to } = state.selection;
  if (!(state.selection instanceof TextSelection) || $from.parent.type !== N.para) return false;
  const p = $from.parent, st = effective(state.doc.attrs, p.attrs.style).p, listed = p.attrs.num ?? st.num;
  if (listed && !p.content.size) { // 空的列表项：退一级或结束列表
    if (dispatch) dispatch(state.tr.setNodeMarkup($from.before(), null, { ...p.attrs, ...(p.attrs.lvl ? { lvl: p.attrs.lvl - 1 } : { num: st.num ? 0 : null, lvl: null }) }));
    return true;
  }
  if (!dispatch) return true;
  const sname = state.doc.attrs.styles.find(s => s.id === p.attrs.style)?.name ?? '', head = /^(heading|title|subtitle)/i.test(sname);
  const marks = state.storedMarks ?? $from.marks(), tr = state.tr.deleteSelection(), at = tr.selection.$from, atEnd = at.parentOffset === at.parent.content.size;
  const next = head && atEnd ? {} : { ...p.attrs, pre: null, pbb: null };
  const pos = at.before();
  tr.split(at.pos, 1, [{ type: N.para, attrs: next }]);
  tr.setNodeMarkup(pos, null, { ...p.attrs, post: null });
  if (!(head && atEnd)) tr.ensureMarks(marks.filter(m => m.type !== M.link));
  dispatch(tr.scrollIntoView());
  return true;
}
function backspace(state, dispatch) {
  const { $from, empty } = state.selection, p = $from.parent;
  if (!empty || $from.parentOffset || p.type !== N.para) return false;
  const st = effective(state.doc.attrs, p.attrs.style).p, set = a => { if (dispatch) dispatch(state.tr.setNodeMarkup($from.before(), null, { ...p.attrs, ...a })); return true; };
  if (p.attrs.num ?? st.num) return set({ num: st.num ? 0 : null, lvl: null });
  if (p.attrs.firstCh > 0 || p.attrs.first > 0) return set({ firstCh: null, first: st.firstCh || st.first ? 0 : null });
  if (p.attrs.left > 0) return set({ left: st.left ? 0 : null });
  return false;
}
function tab(dir) {
  return (state, dispatch) => {
    if (PM.isInTable(state)) {
      if (PM.goToNextCell(dir)(state, dispatch)) return true;
      if (dir > 0 && dispatch) { PM.addRowAfter(state, dispatch); PM.goToNextCell(1)(view.state, view.dispatch); }
      return true;
    }
    const { $from, empty } = state.selection, c = current(state);
    if (!dispatch) return true;
    if (c.p.num || !empty && paras(state).length > 1 || dir < 0) indent(dir);
    else if ($from.parent.type === N.para) dispatch(state.tr.insertText('\t').scrollIntoView());
    return true;
  };
}
const insertInline = node => go(view.state.tr.replaceSelectionWith(node, true));
const pageBreak = () => { go(view.state.tr.replaceSelectionWith(N.br.create({ page: true }), false)); enter(view.state, view.dispatch); };

// ======== 插入 ========
const usable = () => { const g = A().page; return (g.w - g.left - g.right) * PX; };
function insertTable(rows, cols) {
  const w = Math.floor(usable() / cols), cell = () => N.cell.create({ colwidth: [w], va: 'center' }, N.para.create());
  const t = N.table.create(null, Array.from({ length: rows }, () => N.row.create(null, Array.from({ length: cols }, cell))));
  const { $from } = view.state.selection, tr = view.state.tr, empty = $from.parent.type === N.para && !$from.parent.content.size;
  const pos = $from.depth ? ($from.parent.type === N.para ? $from.after() : $from.pos) : view.state.selection.to;
  const at = empty ? $from.before() : pos;
  tr.insert(at, t);
  go(tr.setSelection(TextSelection.near(tr.doc.resolve(at + 3))));
}
function tablePicker(anchor) {
  const box = el('div', { className: 'picker' }), tip = el('div', { className: 'tip', textContent: '选择行数和列数' });
  for (let i = 0; i < 80; i++) {
    const r = (i / 10 | 0) + 1, c = i % 10 + 1, b = el('button', { ariaLabel: `${r} 行 ${c} 列` });
    b.onmouseenter = b.onfocus = () => { [...box.children].forEach((x, j) => x.classList.toggle('on', (j / 10 | 0) < r && j % 10 < c)); tip.textContent = `${r} 行 × ${c} 列`; };
    b.onclick = () => { closePopup(); insertTable(r, c); };
    box.append(b);
  }
  $('#popup').replaceChildren(box, tip);
  const b = anchor.getBoundingClientRect(); openPopup('table-pick', b.left, b.bottom + 4);
}
async function toPng(file) {
  const img = await createImageBitmap(file);
  if (['image/png', 'image/jpeg', 'image/gif'].includes(file.type)) return [file, img.width, img.height];
  const c = el('canvas', { width: img.width, height: img.height }); c.getContext('2d').drawImage(img, 0, 0);
  return [await new Promise(r => c.toBlob(r, 'image/png')), img.width, img.height];
}
const insertImages = guard(async files => {
  for (const f of files) {
    let blob, w, h;
    try { [blob, w, h] = await toPng(f); } catch { throw new Error(`“${f.name}”不是能显示的图片`); }
    const { src } = await api('POST', base() + '/media', new Blob([blob])), k = Math.min(1, usable() / w);
    insertInline(N.image.create({ src, w: Math.round(w * k / PX * 10) / 10, h: Math.round(h * k / PX * 10) / 10, alt: f.name }));
  }
});
function form(anchor, fields, ok, label = '确定') {
  const f = el('form', { className: 'form' });
  for (const [text, input] of fields) f.append(el('label', {}, el('span', { textContent: text }), input));
  f.append(el('button', { type: 'submit', className: 'primary', textContent: label }));
  f.onsubmit = e => { e.preventDefault(); closePopup(); ok(); };
  $('#popup').replaceChildren(f);
  const b = anchor.getBoundingClientRect(); openPopup('dialog', b.left, b.bottom + 4);
  fields[0][1].focus();
}
function linkForm(anchor) {
  const { from, to, empty, $from } = view.state.selection, old = $from.marks().find(m => m.type === M.link) ?? view.state.doc.nodeAt(from)?.marks.find(m => m.type === M.link);
  const url = el('input', { value: old?.attrs.href ?? '', placeholder: 'https://', size: 32 });
  form(anchor, [['链接地址', url]], () => {
    let h = url.value.trim(); if (h && !/^(https?:|mailto:|#)/i.test(h)) h = (h.includes('@') ? 'mailto:' : 'https://') + h;
    const tr = view.state.tr;
    if (empty && !old) { if (h) tr.replaceSelectionWith(schema.text(h, [M.link.create({ href: h })]), false); return go(tr); }
    let a = from, b = to;
    if (empty) { const p = $from.parent, s = $from.start(); a = b = from; p.forEach((n, o) => { if (n.marks.some(m => m.eq(old)) && s + o <= from && s + o + n.nodeSize >= from) { a = s + o; b = s + o + n.nodeSize; } }); }
    tr.removeMark(a, b, M.link); if (h) tr.addMark(a, b, M.link.create({ href: h }));
    go(tr);
  });
}
const SIZES = { A4: [595.3, 841.9], A3: [841.9, 1190.55], B5: [498.9, 708.65], '16K': [521.6, 737], Letter: [612, 792] };
const MARGINS = { 普通: [72, 90, 72, 90], 适中: [72, 54, 72, 54], 窄: [36, 36, 36, 36], 公文: [104.9, 73.7, 99.2, 79.4] };
const select = (opts, v) => { const s = el('select'); s.append(...opts.map(([value, t]) => el('option', { value, textContent: t }))); s.value = v; return s; };
function pageForm(anchor) {
  const near = (a, b) => a.every((v, i) => Math.abs(v - b[i]) < 2);
  const set = v => go(view.state.tr.setDocAttribute('page', { ...A().page, ...v }), false);
  panel(anchor, 336, (done, keep) => {
    const g = A().page, land = g.w > g.h, short = [Math.min(g.w, g.h), Math.max(g.w, g.h)];
    const head = el('input', { value: g.header, ariaLabel: '页眉' }), foot = el('input', { value: g.footer, ariaLabel: '页脚' }), num = el('input', { type: 'checkbox', checked: g.page_num });
    const ok = () => { if (head.value !== g.header || foot.value !== g.footer || num.checked !== g.page_num) set({ header: head.value, footer: foot.value, page_num: num.checked, hf_changed: true, sec: { ...g.sec, hd: [head.value, ...(g.sec?.hd ?? ['', '', '']).slice(1)], ft: [foot.value + (num.checked ? (foot.value ? '  ' : '') + '\ue001' : ''), ...(g.sec?.ft ?? ['', '', '']).slice(1)] } }); };
    return [caption('页边距'), tiles(4, Object.entries(MARGINS).map(([t, m]) => [t, paperArt(34, 48, m[0] / 842, m[1] / 595), keep(() => set({ top: m[0], right: m[1], bottom: m[2], left: m[3] })), near(m, [g.top, g.right, g.bottom, g.left])])),
      caption('方向'), tiles(4, [['纵向', paperArt(30, 42, .12, .14), keep(() => land && set({ w: g.h, h: g.w })), !land], ['横向', paperArt(42, 30, .14, .12), keep(() => land || set({ w: g.h, h: g.w })), land]]),
      caption('纸张'), note(...Object.entries(SIZES).map(([k, [w, h]]) => { const b = button({ '16K': '16 开', Letter: '信纸' }[k] ?? k, keep(() => set(land ? { w: h, h: w } : { w, h }))); b.ariaPressed = String(near([w, h], short)); return b; })),
      caption('页眉页脚'), el('label', { className: 'line' }, '页眉', head), el('label', { className: 'line' }, '页脚', foot), el('label', { className: 'line' }, num, '显示页码'), button('更新页眉页脚', done(ok), 'primary')];
  });
}

// ======== 表格 ========
const cmd = c => () => { c(view.state, view.dispatch); view.focus(); };
function tableAt() { const { $from } = view.state.selection; for (let d = $from.depth; d; d--) if ($from.node(d).type === N.table) return [$from.before(d), $from.node(d)]; return null; }
function borders(kind) {
  const [pos, t] = tableAt(), tr = view.state.tr;
  tr.setNodeAttribute(pos, 'bd', { all: '111111', none: '000000', three: '101000' }[kind]);
  t.forEach((row, ro, i) => row.forEach((c, co) => { const bd = kind === 'three' && i === 0 ? '--1-' : null; if (c.attrs.bd !== bd) tr.setNodeAttribute(pos + 1 + ro + 1 + co, 'bd', bd); }));
  go(tr);
}
function tableMenu(anchor, at) {
  const hit = tableAt();
  if (!hit) return tablePicker(anchor);
  const [pos, t] = hit, mid = t.attrs.align === 'center', head = t.firstChild.attrs.head;
  const from = anchor ?? { getBoundingClientRect: () => ({ left: at.x, bottom: at.y - 6 }) };
  const say = (f, text) => () => f(view.state, view.dispatch) || toast(text);
  panel(from, 316, (done, keep) => [
    caption('加行加列'), el('div', { className: 'two' }, ...[['在上方加行', PM.addRowBefore], ['在下方加行', PM.addRowAfter], ['在左侧加列', PM.addColumnBefore], ['在右侧加列', PM.addColumnAfter]].map(([t, c]) => button(t, keep(cmd(c))))),
    caption('边框'), tiles(3, [['全部框线', borderArt('111111'), done(() => borders('all'))], ['三线表', borderArt('110010'), done(() => borders('three'))], ['无框线', borderArt('000000'), done(() => borders('none'))]]),
    caption('单元格'), note(button('合并', done(say(PM.mergeCells, '先拖动选中要合并的多个单元格'))), button('拆分', done(say(PM.splitCell, '这个单元格没有合并过'))), button('底色', () => palette(anchor ?? $('[data-w=table]'), c => { PM.setCellAttr('bg', c || null)(view.state, view.dispatch); }))),
    note(button(mid ? '表格靠左' : '表格居中', done(() => go(view.state.tr.setNodeAttribute(pos, 'align', mid ? null : 'center')))), button(head ? '取消重复表头' : '每页重复表头', done(() => go(view.state.tr.setNodeAttribute(pos + 1, 'head', head ? null : true))))),
    caption('删除'), note(button('删行', done(cmd(PM.deleteRow))), button('删列', done(cmd(PM.deleteColumn))), button('删表格', done(cmd(PM.deleteTable)))),
  ]);
}
class TableBox extends PM.TableView {
  constructor(node, min) { super(node, min); this.look(node); }
  update(node) { const ok = super.update(node); if (ok) this.look(node); return ok; }
  look(n) {
    const [t, r, b, l, h, v] = n.attrs.bd ?? '000000', line = f => f === '1' ? '1px solid #000' : '1px dashed var(--guide, #ddd)', s = this.table.style;
    s.borderTop = line(t); s.borderRight = line(r); s.borderBottom = line(b); s.borderLeft = line(l);
    s.setProperty('--h', line(h)); s.setProperty('--v', line(v));
    s.marginLeft = n.attrs.align ? 'auto' : ''; s.marginRight = n.attrs.align === 'center' ? 'auto' : '';
  }
  ignoreMutation(m) { return m.type === 'attributes' || super.ignoreMutation(m); }
}

// ======== 图片 ========
class ImageBox {
  constructor(node, v, getPos) {
    this.node = node; this.img = el('img', { alt: node.attrs.alt ?? '', draggable: false }); this.grip = el('i');
    this.dom = el('span', { className: 'image' }, this.img, this.grip);
    this.img.onerror = () => this.dom.classList.add('broken');
    this.show(node);
    this.grip.onpointerdown = e => {
      if (!v.editable) return;
      e.preventDefault(); e.stopPropagation(); this.grip.setPointerCapture(e.pointerId);
      const x = e.clientX, w0 = this.node.attrs.w, k = this.node.attrs.h / w0; let w = w0;
      this.grip.onpointermove = m => { w = Math.max(10, Math.min(usable() / PX, w0 + (m.clientX - x) / PX)); this.size(w, w * k); };
      this.grip.onpointerup = () => {
        this.grip.onpointermove = this.grip.onpointerup = null; const r = n => Math.round(n * 10) / 10;
        if (w !== w0) { const tr = v.state.tr.setNodeMarkup(getPos(), null, { ...this.node.attrs, w: r(w), h: r(w * k) }, this.node.marks); v.dispatch(tr.setSelection(NodeSelection.create(tr.doc, getPos()))); }
      };
    };
  }
  size(w, h) { this.img.style.width = w + 'pt'; this.img.style.height = h + 'pt'; }
  show(n) { const src = paste.src(n.attrs.src); if (this.src !== src) this.img.src = this.src = src; this.size(n.attrs.w, n.attrs.h); const f = n.attrs.fl; this.dom.classList.toggle('fl', !!f); this.dom.style.margin = f ? `${f[1]}pt 0 0 ${f[0]}pt` : ''; }
  update(n) { if (n.type !== N.image) return false; this.node = n; this.show(n); return true; }
  stopEvent(e) { return e.target === this.grip; }
  ignoreMutation() { return true; }
}

// ======== 复制粘贴 ========
// 同一个文档内复制时直接用内存里的内容，不经过 HTML，公式和特殊格式都不会丢
let copied = null, pending = [], listIds = new Map();
paste.src = src => `${base()}/media?src=${encodeURIComponent(src)}`;
paste.name = id => view && A().styles.find(s => s.id === id)?.name;
paste.heading = n => n ? A().styles.find(s => s.kind === 'paragraph' && s.name.toLowerCase() === n.toLowerCase())?.id ?? null : null;
paste.list = (top, kind) => {
  if (!listIds.has(top)) { const id = Math.max(0, ...A().nums.map(n => n.id), ...pending.map(n => n.id)) + 1; pending.push(newNum(id, kind)); listIds.set(top, id); }
  return listIds.get(top);
};
const clipPlugin = new Plugin({
  props: {
    transformCopied(slice) { copied = { slice, name }; return slice; },
    clipboardTextSerializer: s => s.content.textBetween(0, s.content.size, '\n', n => n.type === N.br ? '\n' : n.attrs.text ?? ''),
    handlePaste(v, e, slice) {
      const files = [...e.clipboardData.files].filter(f => f.type.startsWith('image/'));
      if (files.length && !e.clipboardData.getData('text/html').includes('<table')) { insertImages(files); return true; }
      const html = e.clipboardData.getData('text/html');
      const own = copied?.name === name && html.includes(`data-from="${token}"`);
      const tr = v.state.tr;
      if (own) slice = copied.slice;
      if (PM.isInTable(v.state) && slice.content.firstChild?.type === N.table) return false; // 交给表格插件按单元格粘贴
      if (pending.length) { tr.setDocAttribute('nums', [...A().nums, ...pending]); }
      pending = []; listIds = new Map();
      // 从网页粘贴单行文字时，沿用光标处的格式
      if (!own && slice.content.childCount === 1 && slice.content.firstChild.type === N.para && !slice.content.firstChild.attrs.num && !slice.content.firstChild.attrs.style) slice = new Slice(slice.content, 1, 1);
      // 粘贴整段内容到空段落时直接替换它，保留粘贴内容自己的样式
      const { $from } = tr.selection, one = slice.content.childCount === 1 && slice.openStart > 0;
      if (!one && $from.depth && !$from.parent.content.size && $from.parent.type === N.para && slice.content.firstChild?.isBlock && [N.para, N.table, N.group, N.rawblock, N.toc].includes(slice.content.firstChild.type)) {
        const at = $from.before();
        tr.replaceWith(at, $from.after(), slice.content);
        v.dispatch(tr.setSelection(TextSelection.near(tr.doc.resolve(at + slice.content.size), -1)).scrollIntoView());
        return true;
      }
      v.dispatch(tr.replaceSelection(slice).scrollIntoView().setMeta('paste', true));
      return true;
    },
    handleDrop(v, e) {
      const files = [...e.dataTransfer?.files ?? []].filter(f => f.type.startsWith('image/'));
      if (!files.length) return false;
      const p = v.posAtCoords({ left: e.clientX, top: e.clientY });
      if (p) v.dispatch(v.state.tr.setSelection(TextSelection.near(v.state.doc.resolve(p.pos))));
      insertImages(files); return true;
    },
  },
});
const token = Math.random().toString(36).slice(2);

// ======== 输入规则与按键 ========
const listRule = (re, kind) => new PM.InputRule(re, (state, m, from, to) => {
  if (state.selection.$from.parent.attrs.num) return null;
  const tr = state.tr.delete(from, to), pos = tr.doc.resolve(from).before(), id = addNum(tr, kind);
  return tr.setNodeMarkup(pos, null, { ...tr.doc.nodeAt(pos).attrs, num: id, lvl: 0, firstCh: null, first: null, left: null });
});
const rules = PM.inputRules({ rules: [
  listRule(/^[-*•]\s$/, 'bullet'), listRule(/^1[.、．]\s$/, 'decimal'),
  new PM.InputRule(/^(#{1,4})\s$/, (state, m, from, to) => { const s = paste.heading('heading ' + m[1].length); if (!s) return null; const tr = state.tr.delete(from, to), pos = tr.doc.resolve(from).before(); return tr.setNodeMarkup(pos, null, { ...tr.doc.nodeAt(pos).attrs, style: s }); }),
] });
const does = f => () => { f(); return true; };
const keys = PM.keymap({
  Enter: enter, 'Shift-Enter': (s, d) => { d(s.tr.replaceSelectionWith(N.br.create(), true).scrollIntoView()); return true; }, 'Mod-Enter': does(pageBreak),
  Backspace: PM.chainCommands(PM.undoInputRule, backspace), Tab: tab(1), 'Shift-Tab': tab(-1),
  'Mod-z': PM.undo, 'Mod-y': PM.redo, 'Mod-Shift-z': PM.redo,
  'Mod-b': does(() => toggle('b')), 'Mod-i': does(() => toggle('i')), 'Mod-u': does(() => toggle('u')),
  'Mod-l': does(() => align('left')), 'Mod-e': does(() => align('center')), 'Mod-r': does(() => align('right')), 'Mod-j': does(() => align('justify')),
  'Mod-s': does(() => guard(word.save)()), 'Mod-f': does(() => findBar(true)), 'Mod-h': does(() => findBar(true)),
});

// ======== 查找替换 ========
function findBar(on) {
  $('#find').hidden = !on;
  if (on) {
    const { from, to } = view.state.selection, t = view.state.doc.textBetween(from, to);
    if (t && t.length < 80) $('#find-text').value = t;
    $('#find-text').select(); $('#find-text').focus();
  } else view.focus();
  setQuery();
}
function setQuery() {
  const on = !$('#find').hidden, q = new PM.SearchQuery({ search: on ? $('#find-text').value : '', replace: $('#find-to').value, literal: true });
  view.dispatch(PM.setSearchState(view.state.tr, q));
  let n = 0;
  if (q.valid) for (let r = q.findNext(view.state); r && n < 9999; r = q.findNext(view.state, Math.max(r.to, r.from + 1))) n++;
  $('#find-count').textContent = q.valid ? `${n} 处` : '';
}
$('#find-text').oninput = $('#find-to').oninput = setQuery;
$('#find').onkeydown = e => { if (e.isComposing) return; if (e.key === 'Escape') findBar(false); if (e.key === 'Enter') { e.preventDefault(); findGo(e.shiftKey ? PM.findPrev : PM.findNext); } };
const findGo = c => {
  c(view.state, view.dispatch); setQuery();
  const d = view.domAtPos(view.state.selection.from).node; (d.nodeType === 1 ? d : d.parentElement)?.scrollIntoView({ block: 'center' });
};
$('#find').onclick = e => { const a = e.target.dataset.find; if (a === 'close') findBar(false); else if (a) findGo({ prev: PM.findPrev, next: PM.findNext, one: PM.replaceNext, all: PM.replaceAll }[a]); };

// ======== 工具栏 ========
const FONTS = ['宋体', '黑体', '仿宋', '楷体', '微软雅黑', '等线', 'Times New Roman', 'Arial', 'Calibri'];
const POINTS = [['初号', 42], ['小初', 36], ['一号', 26], ['小一', 24], ['二号', 22], ['小二', 18], ['三号', 16], ['小三', 15], ['四号', 14], ['小四', 12], ['五号', 10.5], ['小五', 9], ...[8, 10, 11, 20, 28, 48, 72].map(n => [String(n), n])];
const bar = $('#word-bar'), fontSel = $('#w-font'), sizeSel = $('#w-size'), styleSel = $('#w-style');
fontSel.append(...FONTS.map(f => el('option', { value: f, textContent: f })), el('option', { value: '', hidden: true }));
sizeSel.append(...POINTS.map(([t, v]) => el('option', { value: v, textContent: t })), el('option', { value: '', hidden: true }));
const setSel = (s, v, text = String(v ?? '')) => { s.value = String(v ?? ''); if (s.selectedIndex < 0 || !s.value) { const o = [...s.options].at(-1); o.textContent = text; s.selectedIndex = s.options.length - 1; } };
const title = s => { const n = s.name, h = /^heading (\d)$/i.exec(n); return h ? '标题 ' + h[1] : { normal: '正文', title: '标题', subtitle: '副标题', 'list paragraph': '列表段落', caption: '题注', quote: '引用', 'body text': '正文文本', 'no spacing': '无间隔' }[n.toLowerCase()] ?? n; };
let stylesFor = null;
function sync() {
  if (!view) return;
  const { state } = view, c = current(), a = A();
  if (stylesFor !== a.styles) {
    stylesFor = a.styles;
    const rank = s => s.default ? 0 : /^title$/i.test(s.name) ? 1 : /^heading \d$/i.test(s.name) ? 1 + +s.name.slice(-1) : 99;
    const list = a.styles.filter(s => s.kind === 'paragraph' && !/^(header|footer|footnote text|endnote text|annotation text|balloon text)$/i.test(s.name) && (!s.hidden || rank(s) < 5)).sort((x, y) => rank(x) - rank(y));
    styleSel.replaceChildren(...list.map(s => el('option', { value: s.id, textContent: title(s) })), el('option', { value: '', hidden: true }));
  }
  const def = a.styles.find(s => s.default && s.kind === 'paragraph'), st = a.styles.find(s => s.id === c.node?.attrs.style) ?? def;
  setSel(styleSel, st?.id, st && title(st));
  const cjk = /[\u4e00-\u9fff]/.test(state.doc.textBetween(state.selection.from, Math.min(state.selection.to + (state.selection.empty ? 1 : 0), state.doc.content.size)).slice(0, 50)) || !/[a-z]/i.test(state.selection.$from.nodeBefore?.text?.slice(-1) ?? '');
  setSel(fontSel, cjk ? c.r.ea ?? '宋体' : c.r.ascii ?? 'Times New Roman'); setSel(sizeSel, c.r.size ?? 10);
  const kind = numKind(a, c.p.num), on = { b: c.r.b, i: c.r.i, u: c.r.u, s: c.r.s, bullet: kind === 'bullet', decimal: kind === 'decimal', left: (c.p.align ?? 'left') === 'left', center: c.p.align === 'center', right: c.p.align === 'right', justify: c.p.align === 'justify' };
  for (const b of bar.querySelectorAll('[data-w]')) if (b.dataset.w in on) b.ariaPressed = String(!!on[b.dataset.w]);
  bar.querySelector('[data-w=undo]').disabled = !PM.undoDepth(state); bar.querySelector('[data-w=redo]').disabled = !PM.redoDepth(state);
  const { from, to, empty } = state.selection, t = state.doc.textBetween(from, to, ' ').trim();
  $('#scope').textContent = empty ? '整篇文档' : t ? `选中：${t.slice(0, 14)}${t.length > 14 ? '…' : ''}` : '选中的内容';
  status();
}
const spacing = b => panel(b, 316, (done, keep) => {
  const { p } = current(), num = (key, name) => { const i = el('input', { type: 'number', min: 0, max: 200, step: 3, value: p[key] ?? 0, ariaLabel: name }); i.onchange = () => i.value !== '' && setPara({ [key]: Math.max(0, Math.min(200, +i.value)) }); return el('label', { className: 'line' }, name, i, '磅'); };
  const first = el('input', { type: 'checkbox', checked: p.firstCh > 0 }); first.onchange = () => setPara({ firstCh: first.checked ? 2 : 0, first: null });
  return [caption('行距'), tiles(4, [1, 1.25, 1.5, 2].map(v => [`${v} 倍`, lineArt(v), keep(() => setPara({ line: v, linePt: null })), !p.linePt && (p.line ?? 1) === v])),
    note(button('固定 28 磅（公文）', keep(() => setPara({ line: null, linePt: 28 })))),
    el('label', { className: 'line' }, first, '首行缩进 2 个字'), num('before', '段前'), num('after', '段后')];
});
const famStyle = f => ({ fontFamily: `"${f}", ${/黑|雅|等线|Arial|Calibri/.test(f) ? 'sans-serif' : 'serif'}`, fontSize: '16px' });
const pickStyle = sel => panel(sel, 360, done => [el('div', { className: 'styles' }, ...[...sel.options].filter(o => !o.hidden).map(o => {
  const { r } = effective(A(), o.value), b = button(o.textContent, done(() => setStyle(o.value)));
  b.style.cssText = runCss({ ascii: 'Times New Roman', ea: '宋体', ...r }); b.style.fontSize = Math.max(12, Math.min(23, (r.size ?? 10.5) * 1.25)) + 'px';
  b.ariaPressed = String(sel.value === o.value); return b;
}))]);
const pickFont = sel => panel(sel, 240, done => [rows(FONTS.map(f => [f, '', done(() => setFont(f)), sel.value === f, famStyle(f)]))]);

// 鼠标选中文字后，浮在旁边的小工具条
const bubble = $('#bubble');
let near = Infinity; // 鼠标离它最近到过多远
const hideBubble = () => { bubble.hidden = true; near = Infinity; };
function showBubble() {
  const s = view?.state.selection;
  if (!s || s.empty || !(s instanceof TextSelection) || !view.editable || !view.hasFocus()) return hideBubble();
  const a = view.coordsAtPos(s.from), b = view.coordsAtPos(s.to), top = $('#page-view').getBoundingClientRect().top;
  if (a.top < top - 4 || a.top > innerHeight - 80) return hideBubble();
  const { r } = current(); for (const k of ['b', 'i', 'u', 'hl']) bubble.querySelector(`[data-b=${k}]`).ariaPressed = String(!!r[k]);
  bubble.hidden = false;
  const mid = Math.abs(a.top - b.top) < 2 ? (a.left + b.right) / 2 : a.left + 120, w = bubble.offsetWidth, h = bubble.offsetHeight;
  bubble.style.left = Math.max(8, Math.min(mid - w / 2, innerWidth - w - 8)) + 'px';
  bubble.style.top = (a.top - h - 10 > top ? a.top - h - 10 : a.bottom + 10) + 'px';
}
bubble.addEventListener('mousedown', e => e.preventDefault());
bubble.addEventListener('click', e => {
  const k = e.target.closest('[data-b]')?.dataset.b; if (!k) return;
  if (k === 'ai') { hideBubble(); return $('#prompt').focus(); }
  const { r } = current();
  if (k === 'less' || k === 'more') { const n = r.size ?? 10.5; setRun('size', Math.max(5, Math.min(200, n + (k === 'more' ? 1 : -1) * (n >= 20 ? 2 : 1)))); }
  else if (k === 'hl') setRun('hl', r.hl ? null : '#ffff00'); else toggle(k);
  showBubble();
});
$('#doc').addEventListener('mouseup', () => setTimeout(showBubble));
$('#page-view').addEventListener('scroll', hideBubble);
// 它会盖住旁边的字，所以鼠标走开就收起来
addEventListener('mousemove', e => {
  if (bubble.hidden) return;
  const b = bubble.getBoundingClientRect(), d = Math.hypot(Math.max(b.left - e.clientX, e.clientX - b.right, 0), Math.max(b.top - e.clientY, e.clientY - b.bottom, 0));
  near = Math.min(near, d); if (d > near + 60) hideBubble();
});
addEventListener('keydown', hideBubble, true);
addEventListener('pointerdown', e => { if (!bubble.contains(e.target)) hideBubble(); }, true);
const acts = {
  undo: () => { PM.undo(view.state, view.dispatch); view.focus(); }, redo: () => { PM.redo(view.state, view.dispatch); view.focus(); },
  b: () => toggle('b'), i: () => toggle('i'), u: () => toggle('u'), s: () => toggle('s'),
  color: b => palette(b, c => setRun('color', c || null)), hl: b => palette(b, c => setRun('hl', c || null)), clear: clearFormat,
  left: () => align('left'), center: () => align('center'), right: () => align('right'), justify: () => align('justify'),
  bullet: () => toggleList('bullet'), decimal: () => toggleList('decimal'), out: () => indent(-1), in: () => indent(1), spacing,
  table: b => tableMenu(b), image: () => $('#image-input').click(), link: linkForm, pb: pageBreak, page: pageForm, toc: tocMenu, tpl: templateForm, find: () => findBar($('#find').hidden),
};
bar.addEventListener('mousedown', e => { if (e.target.closest('button')) e.preventDefault(); });
bar.addEventListener('click', e => {
  const b = e.target.closest('[data-w]'); if (!b) return;
  if (!view.editable) return toast('AI 正在修改，完成后再编辑');
  acts[b.dataset.w](b);
});
upgrade(styleSel, pickStyle); upgrade(fontSel, pickFont);
styleSel.onchange = () => setStyle(styleSel.value);
fontSel.onchange = () => setFont(fontSel.value);
sizeSel.onchange = () => setRun('size', +sizeSel.value);
$('#image-input').onchange = e => { insertImages([...e.target.files]); e.target.value = ''; };

// ======== 打开、保存 ========
async function load() {
  const d = await api('GET', base()), doc = schema.nodeFromJSON(d.doc);
  doc.check();
  version = d.version; dirty = d.dirty; synced = doc; edits = 0; lastBreaks = ''; cssFor = stylesFor = copied = null;
  view?.destroy(); view = null;
  const state = EditorState.create({ doc, plugins: [rules, keys, PM.tableEditing(), PM.columnResizing({ View: TableBox, cellMinWidth: 20 }), PM.keymap(PM.baseKeymap), PM.history(), PM.gapCursor(), PM.dropCursor(), PM.search(), labelPlugin, pagePlugin, clipPlugin] });
  view = new EditorView($('#doc'), {
    state, attributes: { class: 'doc', spellcheck: 'false', 'aria-label': '文档正文' },
    nodeViews: { image: (n, v, p) => new ImageBox(n, v, p) },
    dispatchTransaction(tr) {
      view.updateState(view.state.apply(tr));
      if (tr.docChanged) { edits++; applyCss(); if (view.state.doc !== synced) schedule(); }
      if (tr.docChanged || tr.selectionSet || tr.storedMarksSet) sync();
    },
    handleClick(v, pos, e) {
      const row = e.target.closest?.('.toc-row');
      if (row) {
        const t = row.firstChild.textContent, p = [...v.dom.children].find(d => d.tagName === 'P' && d.textContent.trim() && t.endsWith(d.textContent.trim()) && t.startsWith((d.dataset.label ?? '').trim()) && t.length <= d.textContent.trim().length + (d.dataset.label ?? '').length + 1);
        p?.scrollIntoView({ block: 'start' }); return true;
      }
      const h = (e.ctrlKey || e.metaKey) && e.target.closest('a[data-href]')?.dataset.href;
      if (/^(https?:|mailto:)/i.test(h || '')) { window.open(h, '_blank', 'noopener'); return true; }
      return false;
    },
    handleDOMEvents: {
      contextmenu(v, e) { if (!tableAt() || !v.editable) return false; e.preventDefault(); tableMenu(null, { x: e.clientX, y: e.clientY }); return true; },
    },
  });
  applyCss(); sync();
}
// ProseMirror 写好剪贴板后（冒泡阶段）补上记号
addEventListener('copy', stamp); addEventListener('cut', stamp);
function stamp(e) { const h = e.clipboardData?.getData('text/html'); if (view?.dom.contains(e.target) && h) e.clipboardData.setData('text/html', `<div data-from="${token}">${h}</div>`); }
addEventListener('beforeunload', e => { if (view && (dirty || view.state.doc !== synced)) e.preventDefault(); });
// 点纸张空白处时把光标放到文末
$('#page-view').addEventListener('mousedown', e => {
  if (!view || view.dom.contains(e.target) && e.target !== view.dom) return;
  if (e.target === view.dom && e.clientY < (view.dom.lastElementChild?.getBoundingClientRect().bottom ?? 0)) return;
  if (e.target === $('#page-view') && e.offsetX > e.target.clientWidth) return; // 滚动条
  e.preventDefault(); view.dispatch(view.state.tr.setSelection(TextSelection.atEnd(view.state.doc))); view.focus();
});

export const word = {
  async open(n) { name = n; conflict = false; $('#find').hidden = true; await load(); onRefocus(() => view?.focus()); $('#page-view').scrollTop = 0; view.focus(); await showReport(); },
  async close() { try { if (view && view.state.doc !== synced) await flush(); } finally { view?.destroy(); view = null; } },
  renamed(n) { name = n; },
  async save() { await flush(); await api('POST', docBase() + '/save'); dirty = view.state.doc !== synced; status(); },
  flush: () => flush(),
  print() { window.print(); },
  // AI 面板用
  ideas: ['统一全文格式，标题层级分明', '按公文格式排版', '正文首行缩进两字符，1.5 倍行距', '检查错别字和标点', '润色选中的文字'],
  async begin() { await flush(); aiTr = null; view.setProps({ editable: () => false }); },
  end() { view?.setProps({ editable: () => true }); },
  payload() {
    const { doc, selection: s } = view.state, a = doc.resolve(s.from).index(0) + 1, b = doc.resolve(s.to).index(0) + 1;
    return { selection: s.empty ? `cursor in ${a}` : a === b ? String(a) : `${a}-${Math.min(b, doc.childCount)}`, selected_text: s.empty ? '' : doc.textBetween(s.from, s.to, '\n') };
  },
  mark: () => edits,
  canUndo: () => PM.undoDepth(view.state) > 0,
  undo() { return PM.undo(view.state, view.dispatch); },
  /** 载入 AI 改过的内容。一整轮合并成一步撤销。 */
  async refresh() {
    const d = await api('GET', base());
    if (!view) return;
    const next = schema.nodeFromJSON(d.doc); next.check();
    const { state } = view, old = state.doc, max = Math.min(old.childCount, next.childCount);
    let a = 0, z = 0;
    while (a < max && old.child(a).eq(next.child(a))) a++;
    while (z < max - a && old.child(old.childCount - 1 - z).eq(next.child(next.childCount - 1 - z))) z++;
    const at = i => { let p = 0; for (let k = 0; k < i; k++) p += old.child(k).nodeSize; return p; };
    const tr = state.tr, mid = []; for (let i = a; i < next.childCount - z; i++) mid.push(next.child(i));
    for (const k in next.attrs) if (JSON.stringify(next.attrs[k]) !== JSON.stringify(old.attrs[k])) tr.setDocAttribute(k, next.attrs[k]);
    if (a < old.childCount - z || mid.length) tr.replaceWith(at(a), at(old.childCount - z), Fragment.from(mid));
    version = d.version; dirty = d.dirty;
    if (tr.docChanged) {
      if (aiTr) tr.setMeta('appendedTransaction', aiTr); else { PM.closeHistory(tr); aiTr = tr; }
      view.dispatch(tr);
    }
    synced = view.state.doc; clearTimeout(timer); status();
  },
};

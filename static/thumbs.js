// 首页缩略图：用编辑时的同一套样式，把文件开头缩小了画出来
import { EditorState, EditorView } from '/prosemirror.js';
import { Grid, MAX_ROW, MAX_COL } from '/grid.js';
import { schema, sheetCss, paste, PX } from '/word-schema.js';
import { api, el, tz } from '/ui.js';

const LIMIT = 3e6, cache = new Map();
const seen = new IntersectionObserver(list => { for (const e of list) if (e.isIntersecting) { seen.unobserve(e.target); queue = queue.then(() => e.target.draw().catch(() => {})); } }, { rootMargin: '200px' });
let queue = Promise.resolve(); // 一个一个画，不抢着加载

export function thumb(f, word) {
  const key = `${f.name} ${f.modified} ${f.dirty}`, old = cache.get(f.name);
  if (old?.key === key && !f.dirty) return old.box;
  const box = el('span', { className: 'thumb ' + (word ? 'as-word' : 'as-sheet') });
  cache.set(f.name, { key, box });
  // 打不开的文件只留一张白纸，点开时会说明原因
  if (f.size < LIMIT) { box.draw = () => word ? drawWord(box, f.name) : drawSheet(box, f.name); seen.observe(box); }
  return box;
}
async function drawWord(box, name) {
  const d = await api('GET', '/api/word/' + encodeURIComponent(name)), a = d.doc.attrs, g = a.page;
  const top = schema.nodeFromJSON({ ...d.doc, content: d.doc.content.slice(0, 40) });
  // 图片地址平时按正在编辑的文档算，画的时候换成这一份的
  const src = paste.src;
  paste.src = s => `/api/word/${encodeURIComponent(name)}/media?src=${encodeURIComponent(s)}`;
  let view;
  try { view = new EditorView(null, { state: EditorState.create({ doc: top }), editable: () => false, attributes: { class: 'doc' } }); } finally { paste.src = src; }
  const k = box.clientWidth / (g.w * PX);
  const page = view.dom.cloneNode(true); // 只要画面，不留编辑器
  view.destroy();
  // 只看第一页：分页符后面的不要
  const cut = [...page.children].findIndex(n => n.matches('.sect') || n.querySelector('.pb'));
  if (cut >= 0) while (page.children.length > cut + 1) page.lastChild.remove();
  page.querySelectorAll('img').forEach(n => { if (!n.getAttribute('src')?.startsWith('/')) n.style.visibility = 'hidden'; });
  page.style.cssText = `width:${g.w}pt;box-sizing:border-box;padding:${g.top}pt ${g.right}pt 0 ${g.left}pt;transform:scale(${k});transform-origin:0 0`;
  const root = box.attachShadow({ mode: 'open' });
  root.append(el('link', { rel: 'stylesheet', href: '/style.css' }), el('style', { textContent: sheetCss(a) }), page);
}
async function drawSheet(box, name) {
  const area = { r1: 1, c1: 1, r2: 16, c2: 10 };
  const v = await api('GET', `/api/doc/${encodeURIComponent(name)}/view?tz=${encodeURIComponent(tz)}&sheet=0&range=A1:J16`);
  const root = box.appendChild(el('div')), grid = new Grid(root, new Proxy({}, { get: () => () => {} }));
  grid.sel = { r1: MAX_ROW, c1: MAX_COL, r2: MAX_ROW, c2: MAX_COL }; grid.active = grid.head = { r: MAX_ROW, c: MAX_COL };
  grid.setMeta(v); grid.setCells(v, [area]); grid.resize();
}

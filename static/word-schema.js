// 文档结构（与 src/word/model.rs 对应）和样式到 CSS 的换算
import { Schema } from '/prosemirror.js';

export const PX = 96 / 72;

// ======== 字体与样式 ========
const ALIAS = {
  宋体: 'SimSun, "Songti SC", STSong, "Noto Serif CJK SC"', 黑体: 'SimHei, "Heiti SC", STHeiti, "Noto Sans CJK SC"',
  仿宋: 'FangSong, STFangsong, 仿宋_GB2312, "Noto Serif CJK SC"', 仿宋_GB2312: '仿宋, FangSong, STFangsong, "Noto Serif CJK SC"',
  楷体: 'KaiTi, STKaiti, "Kaiti SC", "Noto Serif CJK SC"', 楷体_GB2312: '楷体, KaiTi, STKaiti, "Noto Serif CJK SC"',
  微软雅黑: '"Microsoft YaHei", "PingFang SC", "Noto Sans CJK SC"', 等线: 'DengXian, "PingFang SC", "Noto Sans CJK SC"',
  方正小标宋简体: '方正小标宋_GBK, SimSun, "Songti SC", "Noto Serif CJK SC"',
};
const family = n => { const c = n.replace(/["'\\;{}<>]/g, ''); return `"${c}"` + (ALIAS[c] ? ', ' + ALIAS[c] : ''); };
const color = c => /^#[0-9a-f]{6}$/i.test(c ?? '') ? c : null;
const num = v => typeof v === 'number' && isFinite(v) ? v : null;

export function runCss(r) {
  let s = '';
  if (r.b != null) s += `font-weight:${r.b ? 700 : 400};`;
  if (r.i != null) s += `font-style:${r.i ? 'italic' : 'normal'};`;
  if (color(r.color)) s += `color:${r.color};`;
  if (color(r.hl)) s += `background-color:${r.hl};`;
  if (num(r.size)) s += `font-size:${r.size}pt;`;
  if (r.ascii) s += `--fa:${family(r.ascii)};`;
  if (r.ea) s += `--fe:${family(r.ea)};`;
  if (r.ascii || r.ea) s += 'font-family:var(--fa),var(--fe),serif;';
  if (r.u != null || r.s != null) s += `text-decoration:${[r.u && 'underline', r.s && 'line-through'].filter(Boolean).join(' ') || 'none'};`;
  if (r.va) s += `vertical-align:${r.va === 'sub' ? 'sub' : 'super'};font-size:.65em;line-height:0;`;
  return s;
}
export function paraCss(p) {
  let s = '';
  if (['left', 'center', 'right', 'justify'].includes(p.align)) s += `text-align:${p.align};`;
  if (num(p.left) != null) s += `padding-left:${p.left}pt;`;
  if (num(p.right) != null) s += `padding-right:${p.right}pt;`;
  if (num(p.firstCh) != null) s += `text-indent:${p.firstCh}em;`;
  else if (num(p.first) != null) s += `text-indent:${p.first}pt;`;
  if (num(p.before) != null) s += `padding-top:${p.before}pt;`;
  if (num(p.after) != null) s += `padding-bottom:${p.after}pt;`;
  if (num(p.linePt)) s += `line-height:${p.linePt}pt;`;
  else if (num(p.line)) s += `--line:${p.line};line-height:calc(var(--single)*var(--line));`;
  return s;
}
const SINGLE = 1.3; // 单倍行距约为字号的 1.3 倍
export const single = (size, grid, k = SINGLE) => grid ? `${Math.ceil(size * k / grid - .01) * grid}pt` : String(k);
export const LATIN = 1.15; // 空行和纯外文行更矮

export function merge(a, b) {
  const o = { ...a };
  if (b.line != null || b.linePt != null) { delete o.line; delete o.linePt; }
  if (b.first != null || b.firstCh != null) { delete o.first; delete o.firstCh; }
  for (const k in b) if (b[k] != null) o[k] = b[k];
  return o;
}
/** 样式合并默认值和继承链后的结果 */
export function effective(a, id) {
  const chain = [];
  let s = a.styles.find(s => s.id === id) ?? a.styles.find(s => s.default && s.kind === 'paragraph');
  while (s && chain.length < 20) { chain.unshift(s); const b = s.base; s = b && a.styles.find(x => x.id === b); }
  return chain.reduce((o, s) => ({ p: merge(o.p, s.p), r: merge(o.r, s.r) }), { p: a.def_p ?? {}, r: a.def_r ?? {} });
}
export function sheetCss(a) {
  const grid = a.page.grid, rule = (sel, id) => {
    const { p, r } = effective(a, id);
    return `${sel}{padding:0;text-indent:0;--line:1;${runCss({ ascii: 'Times New Roman', ea: '宋体', ...r })}--single:${single(r.size ?? 10, grid)};line-height:calc(var(--single)*var(--line));${paraCss(p)}}\n`;
  };
  let css = rule('.doc p');
  for (const s of a.styles) {
    if (s.kind === 'paragraph') css += rule(`.doc p[data-s="${CSS.escape(s.id)}"]`, s.id);
    else css += `.doc span[data-cs="${CSS.escape(s.id)}"]{${runCss(s.r)}}\n`;
  }
  return css;
}

// ======== 编号 ========
const CN = '〇一二三四五六七八九';
const cn = n => n < 10 ? CN[n] : n < 20 ? '十' + (n % 10 ? CN[n % 10] : '') : n < 100 ? CN[n / 10 | 0] + '十' + (n % 10 ? CN[n % 10] : '') : [...String(n)].map(d => CN[d]).join('');
const letter = n => String.fromCharCode(65 + (n - 1) % 26).repeat(Math.ceil(n / 26));
const roman = n => [[1000, 'M'], [900, 'CM'], [500, 'D'], [400, 'CD'], [100, 'C'], [90, 'XC'], [50, 'L'], [40, 'XL'], [10, 'X'], [9, 'IX'], [5, 'V'], [4, 'IV'], [1, 'I']].reduce((s, [v, t]) => { while (n >= v) { s += t; n -= v; } return s; }, '');
export function fmt(n, f) {
  switch (f) {
    case 'none': return '';
    case 'numberInDash': return `- ${n} -`;
    case 'upperLetter': return letter(n);
    case 'lowerLetter': return letter(n).toLowerCase();
    case 'upperRoman': return roman(n);
    case 'lowerRoman': return roman(n).toLowerCase();
    case 'chineseCounting': case 'chineseCountingThousand': case 'japaneseCounting': case 'ideographDigital': case 'taiwaneseCountingThousand': return cn(n);
    case 'decimalEnclosedCircle': case 'decimalEnclosedCircleChinese': return n <= 20 ? String.fromCharCode(0x245f + n) : String(n);
    case 'decimalZero': return String(n).padStart(2, '0');
    default: return String(n);
  }
}
const SYMBOL = { '\uf0b7': '●', '\uf06c': '●', '\uf06e': '■', '\uf075': '◆', '\uf0d8': '➢', '\uf0fc': '✓', '\uf0a7': '■', '\uf0e8': '➔' };
export function labelText(num, counts, lvl) {
  const l = num.levels[lvl];
  if (l.fmt === 'bullet') return [...l.text].map(c => SYMBOL[c] ?? (c >= '\ue000' && c <= '\uf8ff' ? '●' : c)).join('');
  return l.text.replace(/%(\d)/g, (_, d) => { const u = num.levels[d - 1]; return u ? fmt(counts[d - 1] ?? u.start, l.lgl && u.fmt !== 'decimalZero' ? 'decimal' : u.fmt) : ''; });
}
export const newNum = (id, kind) => ({
  id, group: 'new' + id, kind, levels: Array.from({ length: 9 }, (_, l) => ({
    fmt: kind === 'bullet' ? 'bullet' : ['decimal', 'lowerLetter', 'lowerRoman'][l % 3],
    text: kind === 'bullet' ? ['●', '○', '■'][l % 3] : `%${l + 1}.`, start: 1, left: 21 * (l + 1), first: -21,
  })),
});

// ======== 结构 ========
const PARA = ['style', 'align', 'left', 'right', 'first', 'firstCh', 'before', 'after', 'line', 'linePt', 'num', 'lvl', 'pbb', 'ol'];
export const paraKeys = PARA;
const nulls = keys => Object.fromEntries(keys.map(k => [k, { default: null }]));
const json = s => { try { return JSON.parse(s) ?? {}; } catch { return {}; } };

// 粘贴网页内容时用到的当前文档信息，由 word.js 提供
export const paste = { heading: () => null, list: () => null };

const clean = o => Object.fromEntries(Object.entries(o).filter(([k, v]) => PARA.includes(k) && (typeof v === 'number' || typeof v === 'boolean' || typeof v === 'string' && v.length < 100)));
function block(dom) {
  if (dom.dataset.p) { const p = clean(json(dom.dataset.p)); return { ...p, style: paste.heading(dom.dataset.sn), num: null, lvl: null }; }
  const h = /^H([1-6])$/.exec(dom.tagName), li = dom.tagName === 'LI' ? dom : dom.parentElement?.tagName === 'LI' ? dom.parentElement : null;
  const a = {};
  if (h) a.style = paste.heading('heading ' + h[1]);
  const list = li?.parentElement;
  if (list && (list.tagName === 'OL' || list.tagName === 'UL')) {
    let lvl = 0, top = list;
    for (let n = list.parentElement; n; n = n.parentElement) if (n.tagName === 'OL' || n.tagName === 'UL') { lvl++; top = n; }
    a.num = paste.list(top, list.tagName === 'UL' ? 'bullet' : 'decimal'); a.lvl = Math.min(lvl, 8);
  }
  return a;
}
const mark = (kind, css, tags = []) => ({
  attrs: { v: { default: null } },
  toDOM: m => ['span', { 'data-m': kind, 'data-v': JSON.stringify(m.attrs.v), style: runCss({ [kind]: m.attrs.v }) }, 0],
  parseDOM: [{ tag: `span[data-m=${kind}]`, getAttrs: d => { const v = json(d.dataset.v); return ['boolean', 'number', 'string'].includes(typeof v) ? { v } : false; } }, ...tags.map(tag => ({ tag, attrs: { v: true } }))],
  ...css,
});

export const schema = new Schema({
  nodes: {
    doc: { content: 'block+', attrs: nulls(['def_p', 'def_r', 'styles', 'nums', 'page']) },
    para: {
      group: 'block', content: 'inline*', attrs: nulls([...PARA, 'x', 'pre', 'post', 'k']),
      toDOM: n => ['p', { 'data-s': n.attrs.style, 'data-p': JSON.stringify(clean(n.attrs)), 'data-sn': paste.name?.(n.attrs.style), style: paraCss(n.attrs) || null }, 0],
      parseDOM: [
        { tag: 'li', getAttrs: d => d.querySelector(':scope > p') ? false : block(d) },
        ...['p', 'h1', 'h2', 'h3', 'h4', 'h5', 'h6'].map(tag => ({ tag, getAttrs: block })),
      ],
    },
    group: { group: 'block', content: 'block+', defining: true, attrs: nulls(['x', 'k']), toDOM: () => ['div', { class: 'group' }, 0] },
    rawblock: { group: 'block', atom: true, attrs: { ...nulls(['x', 'k']), text: { default: '' } }, toDOM: n => ['div', { class: 'rawblock', title: '特殊内容会原样保留，请在 Word 或 WPS 里编辑', contenteditable: 'false' }, n.attrs.text || '（特殊内容，保存时原样保留）'] },
    toc: {
      group: 'block', atom: true, attrs: { ...nulls(['x', 'k', 'code', 'px', 'lead', 'title', 'changed']), items: { default: [] } },
      toDOM: n => ['div', { class: 'toc', contenteditable: 'false', title: '点击跳到对应标题；用工具栏的“目录”更新' }, ...(n.attrs.title ? [['div', { class: 'toc-title' }, n.attrs.title]] : []),
        ...(n.attrs.items ?? []).map(([l, t, p]) => ['div', { class: 'toc-row', style: `padding-left:${(l - 1) * 21}pt` }, ['span', String(t)], ['i'], ['span', String(p)]])],
    },
    sect: { group: 'block', atom: true, attrs: nulls(['x', 'sec', 'k']), toDOM: () => ['div', { class: 'sect', contenteditable: 'false' }] },
    table: {
      group: 'block', content: 'row+', isolating: true, tableRole: 'table', attrs: { ...nulls(['align', 'x', 'k']), bd: { default: '111111' } },
      toDOM: () => ['table', ['tbody', 0]], parseDOM: [{ tag: 'table' }],
    },
    row: { content: 'cell+', tableRole: 'row', attrs: nulls(['x', 'head', 'ht', 'hx']), toDOM: n => ['tr', num(n.attrs.ht) ? { class: n.attrs.hx ? 'hx' : null, style: `height:${n.attrs.ht}pt;--hx:${n.attrs.hx ? n.attrs.ht + 'pt' : 'none'}` } : {}, 0], parseDOM: [{ tag: 'tr' }] },
    cell: {
      content: 'block+', isolating: true, tableRole: 'cell',
      attrs: { colspan: { default: 1 }, rowspan: { default: 1 }, colwidth: { default: null }, ...nulls(['bg', 'va', 'bd', 'x']) },
      toDOM(n) {
        const a = n.attrs;
        let s = (color(a.bg) ? `background-color:${a.bg};` : '') + (a.va === 'center' ? 'vertical-align:middle;' : a.va === 'bottom' ? 'vertical-align:bottom;' : '');
        ['top', 'right', 'bottom', 'left'].forEach((k, i) => { const f = a.bd?.[i]; if (f === '1') s += `border-${k}:1px solid #000;`; if (f === '0') s += `border-${k}:1px dashed var(--guide, #ddd);`; });
        return ['td', { colspan: a.colspan > 1 ? a.colspan : null, rowspan: a.rowspan > 1 ? a.rowspan : null, style: s || null }, 0];
      },
      parseDOM: [{ tag: 'td, th', getAttrs: d => ({ colspan: Math.min(60, +d.getAttribute('colspan') || 1), rowspan: Math.min(1000, +d.getAttribute('rowspan') || 1) }) }],
    },
    text: { group: 'inline' },
    br: { group: 'inline', inline: true, selectable: false, attrs: nulls(['page']), leafText: () => '\n', toDOM: n => n.attrs.page ? ['span', { class: 'pb' }] : ['br'], parseDOM: [{ tag: 'br' }] },
    image: { group: 'inline', inline: true, draggable: true, attrs: nulls(['src', 'w', 'h', 'x', 'alt', 'fl']), toDOM: n => ['img', { src: paste.src?.(n.attrs.src), alt: n.attrs.alt, width: Math.round(n.attrs.w * PX) }] },
    raw: {
      group: 'inline', inline: true, atom: true, attrs: nulls(['x', 'text', 'label']), leafText: n => n.attrs.text ?? '',
      toDOM(n) {
        const { text, label } = n.attrs;
        if (!text && (!label || /^域/.test(label))) return ['span', { class: 'raw none' }];
        const show = label === '脚注' ? '注' : text || label;
        return ['span', { class: 'raw' + (label === '删除的文字' ? ' del' : label === '脚注' || label === '批注' ? ' note' : text ? '' : ' box'), title: `${label ?? '域'}：会原样保留，请在 Word 或 WPS 里编辑`, contenteditable: 'false' }, show];
      },
    },
  },
  // 顺序必须与 model.rs 里 Run::marks 的顺序一致
  marks: {
    link: { inclusive: false, attrs: nulls(['href', 'x']), toDOM: m => ['a', { 'data-href': m.attrs.href, title: `${m.attrs.href ?? ''}\n按住 Ctrl 点击打开` }, 0],
      parseDOM: [{ tag: 'a[href], a[data-href]', getAttrs: d => { const h = d.dataset.href ?? d.getAttribute('href'); return /^(https?:|mailto:)/i.test(h) ? { href: h } : false; } }] },
    wrap: { attrs: nulls(['x', 'kind']), toDOM: m => ['span', { class: m.attrs.kind === 'ins' ? 'ins' : null }, 0] },
    b: mark('b', {}, ['b', 'strong']), i: mark('i', {}, ['i', 'em']), u: mark('u', {}, ['u']), s: mark('s', {}, ['s', 'del', 'strike']),
    color: mark('color'), hl: mark('hl'), size: mark('size'),
    font: { attrs: nulls(['ascii', 'ea']), toDOM: m => ['span', { 'data-m': 'font', 'data-v': JSON.stringify(m.attrs), style: runCss(m.attrs) }, 0],
      parseDOM: [{ tag: 'span[data-m=font]', getAttrs: d => { const v = json(d.dataset.v), t = x => typeof x === 'string' && x.length < 60 ? x : null; return { ascii: t(v.ascii), ea: t(v.ea) }; } }] },
    va: { ...mark('va'), parseDOM: [{ tag: 'sup', attrs: { v: 'super' } }, { tag: 'sub', attrs: { v: 'sub' } }] },
    cs: { attrs: nulls(['v']), toDOM: m => ['span', { 'data-cs': m.attrs.v }, 0] },
    rpr: { attrs: nulls(['x']), toDOM: () => ['span', 0] },
  },
});

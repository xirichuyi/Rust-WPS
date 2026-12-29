// 能看见效果的面板：把选项画成小图，而不是一串文字
import { $, el, openPopup, closePopup } from '/ui.js';

const svg = (w, h, body) => `<svg viewBox="0 0 ${w} ${h}" width="${w}" height="${h}" aria-hidden="true">${body}</svg>`;
const rect = (x, y, w, h, fill, r = 0) => `<rect x="${x}" y="${y}" width="${w}" height="${h}" rx="${r}" fill="${fill}" stroke="none"/>`;
const line = (x1, y1, x2, y2, c, w = 1) => `<path d="M${x1} ${y1}L${x2} ${y2}" stroke="${c}" stroke-width="${w}"/>`;
const SOFT = '#c4c4cc', MUTED = '#6d6d76', INK = '#18181b';
/** 上 下 左 右 横内 竖内，1 是实线 */
export const borderArt = on => {
  const l = [[1, 1, 31, 1], [1, 25, 31, 25], [1, 1, 1, 25], [31, 1, 31, 25], [1, 13, 31, 13], [16, 1, 16, 25]];
  return svg(32, 26, ['0', '1'].map(k => l.map((p, i) => on[i] === k ? line(...p, k === '1' ? INK : SOFT, k === '1' ? 2 : 1) : '').join('')).join(''));
};
export const lineArt = v => { const s = 4.2 * v + .6, n = Math.floor(34 / s) + 1, y = (36 - (n - 1) * s) / 2; return svg(40, 36, Array.from({ length: n }, (_, i) => rect(0, y + i * s - .8, i === n - 1 ? 30 : 40, 1.6, MUTED)).join('')); };
/** 一张小纸，a、b 是上下、左右边距占的比例 */
export const paperArt = (w, h, a, b) => {
  let s = `<rect x=".5" y=".5" width="${w - 1}" height="${h - 1}" fill="#fff" stroke="${SOFT}" stroke-width="1"/>`;
  for (let y = h * a; y + 1.5 < h * (1 - a); y += 4) s += rect(w * b, y, w * (1 - 2 * b), 1.5, '#8fa4ea');
  return svg(w, h, s);
};
export const frozenArt = (rows, cols) => {
  let s = (rows ? rect(0, 0, 36, rows * 7, 'var(--tint)') : '') + (cols ? rect(0, 0, cols * 9, 28, 'var(--tint)') : '');
  for (let i = 0; i < 5; i++) s += line(0, i * 7, 36, i * 7, SOFT) + line(i * 9, 0, i * 9, 28, SOFT);
  return svg(36, 28, s + (rows ? line(0, rows * 7, 36, rows * 7, 'var(--blue)', 2) : '') + (cols ? line(cols * 9, 0, cols * 9, 28, 'var(--blue)', 2) : ''));
};
/** 四行数字，每行（条长，颜色） */
export const ruleArt = rows => svg(64, 40, rows.map(([w, c], i) => (c ? rect(0, i * 10, 64 * w, 9, c, 2) : '') + rect(50, i * 10 + 3.7, 11, 1.6, MUTED)).join(''));

export const caption = text => el('div', { className: 'cap', textContent: text });
export const note = (...kids) => el('div', { className: 'line' }, ...kids);
export const button = (text, run, cls = '') => el('button', { type: 'button', className: cls, textContent: text, onclick: run });
/** 一排小图：[名字, 图, 点了做什么, 是不是现在的] */
export const tiles = (cols, items) => {
  const box = el('div', { className: 'tiles' });
  box.style.gridTemplateColumns = `repeat(${cols}, 1fr)`;
  box.append(...items.map(([name, art, run, on]) => {
    const pic = el('span', { className: 'art' }); pic.innerHTML = art;
    return el('button', { type: 'button', ariaPressed: String(!!on), onclick: run }, pic, name);
  }));
  return box;
};
/** 一列选项：[名字, 右边的例子, 点了做什么, 是不是现在的, 名字的样式] */
export const rows = items => el('div', { className: 'rows' }, ...items.map(([name, eg, run, on, style]) => {
  const n = el('span', { textContent: name }); Object.assign(n.style, style);
  return el('button', { type: 'button', ariaPressed: String(!!on), onclick: run }, n, el('small', { textContent: eg ?? '' }));
}));
/** 打开面板。build 收到两个函数：done 做完就关，keep 做完留着并刷新 */
export function panel(anchor, width, build) {
  const done = f => () => { closePopup(); f(); };
  const keep = f => () => { f(); draw(); };
  const draw = () => $('#popup').replaceChildren(...build(done, keep));
  draw();
  $('#popup').style.width = '';
  const b = anchor.getBoundingClientRect();
  openPopup('panel', b.left, b.bottom + 6);
  $('#popup').style.width = `min(${width}px, calc(100vw - 16px))`;
  openPopup('panel', b.left, b.bottom + 6);
}
/** 让原来的下拉框点开时显示面板；键盘操作和读屏仍然用下拉框 */
export const upgrade = (sel, open) => sel.addEventListener('mousedown', e => { e.preventDefault(); if ($('#popup').hidden) open(sel); });

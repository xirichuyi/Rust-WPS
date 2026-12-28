// 画布网格：几何计算、绘制、选区和鼠标操作。不涉及网络。
export const MAX_ROW = 1048576, MAX_COL = 16384;
const HEAD_W = 48, HEAD_H = 24;
const FONT = '-apple-system, "PingFang SC", "Microsoft YaHei", "Noto Sans CJK SC", "Segoe UI", sans-serif';
const key = (r, c) => r * 20000 + c;

export function colName(c) {
  let s = '';
  for (; c > 0; c = Math.floor((c - 1) / 26)) s = String.fromCharCode(65 + (c - 1) % 26) + s;
  return s;
}
export const cellName = (r, c) => colName(c) + r;
export function rangeName(s) {
  if (s.r1 === 1 && s.r2 === MAX_ROW) return `${colName(s.c1)}:${colName(s.c2)}`;
  if (s.c1 === 1 && s.c2 === MAX_COL) return `${s.r1}:${s.r2}`;
  const a = cellName(s.r1, s.c1), b = cellName(s.r2, s.c2);
  return a === b ? a : `${a}:${b}`;
}
export function parseRange(t) {
  const m = /^\s*([a-z]{1,3})(\d{1,7})(?::([a-z]{1,3})(\d{1,7}))?\s*$/i.exec(t);
  if (!m) return null;
  const col = s => [...s.toUpperCase()].reduce((n, ch) => n * 26 + ch.charCodeAt(0) - 64, 0);
  const c1 = col(m[1]), r1 = +m[2], c2 = m[3] ? col(m[3]) : c1, r2 = m[4] ? +m[4] : r1;
  if (Math.max(c1, c2) > MAX_COL || Math.max(r1, r2) > MAX_ROW || Math.min(r1, r2) < 1) return null;
  return { r1: Math.min(r1, r2), c1: Math.min(c1, c2), r2: Math.max(r1, r2), c2: Math.max(c1, c2) };
}

// 一个方向上的尺寸。只存非默认的行/列，位置用前缀和加二分查找。
class Axis {
  constructor(def, max) { this.def = def; this.max = max; this.set([]); }
  set(list) { // [[序号, 像素]]，已按序号排好
    this.idx = list.map(x => x[0]);
    this.px = list.map(x => x[1]);
    this.sum = [0];
    for (let i = 0; i < list.length; i++) this.sum.push(this.sum[i] + this.px[i] - this.def);
  }
  rank(i) { let a = 0, b = this.idx.length; while (a < b) { const m = (a + b) >> 1; this.idx[m] < i ? a = m + 1 : b = m; } return a; }
  size(i) { const k = this.rank(i); return this.idx[k] === i ? this.px[k] : this.def; }
  pos(i) { return (i - 1) * this.def + this.sum[this.rank(i)]; }
  at(p) { let a = 1, b = this.max; while (a < b) { const m = (a + b + 1) >> 1; this.pos(m) <= p ? a = m : b = m - 1; } return a; }
}

export class Grid {
  constructor(root, on) {
    this.on = on;
    this.root = root;
    this.canvas = root.appendChild(document.createElement('canvas'));
    this.scroller = root.appendChild(document.createElement('div'));
    this.scroller.className = 'scroller';
    this.scroller.style.cssText = `left:${HEAD_W}px;top:${HEAD_H}px`;
    this.spacer = this.scroller.appendChild(document.createElement('div'));
    this.g = this.canvas.getContext('2d');
    this.cols = new Axis(90, MAX_COL);
    this.rows = new Axis(25, MAX_ROW);
    this.cells = new Map();
    this.loaded = [];
    this.merges = [];
    this.frozen = [0, 0];
    this.used = [1, 1];
    this.gridLines = true;
    this.sel = { r1: 1, c1: 1, r2: 1, c2: 1 };
    this.active = { r: 1, c: 1 };
    this.head = { r: 1, c: 1 };
    new ResizeObserver(() => this.resize()).observe(root);
    this.scroller.addEventListener('scroll', () => { this.grow(); this.draw(); on.scroll(); });
    this.mouse();
  }

  // ---- 数据 ----
  setMeta(m) {
    const cols = [];
    for (const [a, b, w, hidden] of m.cols) for (let c = a; c <= b; c++) cols.push([c, hidden ? 0 : w]);
    this.cols.set(cols.sort((x, y) => x[0] - y[0]));
    this.rows.set(m.rows.map(([r, h, hidden]) => [r, hidden ? 0 : h]).sort((x, y) => x[0] - y[0]));
    this.merges = m.merges.map(([r1, c1, r2, c2]) => ({ r1, c1, r2, c2 }));
    this.frozen = m.frozen;
    this.gridLines = m.grid;
    this.used = m.used;
    this.grow();
  }
  setCells(v, areas) {
    this.cells = new Map(v.cells.map(([r, c, s, kind, text, content]) =>
      [key(r, c), { r, c, st: v.styles[s], kind, text, content: content ?? text }]));
    this.loaded = areas;
    this.draw();
  }
  cell(r, c) { return this.cells.get(key(r, c)); }
  isLoaded(a) { return this.loaded.some(l => l.r1 <= a.r1 && l.c1 <= a.c1 && l.r2 >= a.r2 && l.c2 >= a.c2); }
  merge(r, c) { return this.merges.find(m => r >= m.r1 && r <= m.r2 && c >= m.c1 && c <= m.c2); }
  // 提交后立刻显示，等服务器返回再校正
  preview(r, c, text) {
    const old = this.cell(r, c);
    this.cells.set(key(r, c), { r, c, st: old?.st ?? { sz: 12 }, kind: old?.kind ?? 't', text, content: text });
    this.draw();
  }

  // ---- 几何 ----
  get sx() { return this.scroller.scrollLeft; }
  get sy() { return this.scroller.scrollTop; }
  resize() {
    const w = this.root.clientWidth, h = this.root.clientHeight, d = devicePixelRatio || 1;
    if (!w || !h) return;
    this.w = w; this.h = h;
    this.canvas.width = w * d; this.canvas.height = h * d;
    this.canvas.style.width = w + 'px'; this.canvas.style.height = h + 'px';
    this.g.setTransform(d, 0, 0, d, 0, 0);
    this.scroller.style.width = w - HEAD_W + 'px'; this.scroller.style.height = h - HEAD_H + 'px';
    this.grow();
    this.draw();
    this.on.scroll();
  }
  // 滚动范围随位置增长，避免一百万行超出浏览器的元素高度上限
  grow() {
    if (!this.w) return;
    const r = Math.min(MAX_ROW, Math.max(this.used[0] + 60, 100, this.sel.r2 === MAX_ROW ? 0 : this.sel.r2 + 40, this.rows.at(this.sy + this.h) + 40));
    const c = Math.min(MAX_COL, Math.max(this.used[1] + 10, 26, this.sel.c2 === MAX_COL ? 0 : this.sel.c2 + 10, this.cols.at(this.sx + this.w) + 10));
    this.spacer.style.height = this.rows.pos(r) + this.rows.size(r) + 'px';
    this.spacer.style.width = this.cols.pos(c) + this.cols.size(c) + 'px';
  }
  x(c) { return HEAD_W + this.cols.pos(c) - (c > this.frozen[1] ? this.sx : 0); }
  y(r) { return HEAD_H + this.rows.pos(r) - (r > this.frozen[0] ? this.sy : 0); }
  get fx() { return HEAD_W + this.cols.pos(this.frozen[1] + 1); }
  get fy() { return HEAD_H + this.rows.pos(this.frozen[0] + 1); }
  rect(a) {
    const x = this.x(a.c1), y = this.y(a.r1);
    return { x, y, w: this.x(a.c2) + this.cols.size(a.c2) - x, h: this.y(a.r2) + this.rows.size(a.r2) - y };
  }
  colAt(px) { return this.cols.at(px < this.fx ? Math.max(0, px - HEAD_W) : px - HEAD_W + this.sx); }
  rowAt(py) { return this.rows.at(py < this.fy ? Math.max(0, py - HEAD_H) : py - HEAD_H + this.sy); }
  // 屏幕上的 1 到 4 块区域（有冻结时）
  panes() {
    const [fr, fc] = this.frozen;
    const c1 = this.cols.at(this.fx - HEAD_W + this.sx), c2 = this.cols.at(this.w - HEAD_W + this.sx);
    const r1 = this.rows.at(this.fy - HEAD_H + this.sy), r2 = this.rows.at(this.h - HEAD_H + this.sy);
    const cs = [], rs = [];
    if (this.fx < this.w) cs.push({ a: Math.max(c1, fc + 1), b: c2, lo: this.fx, hi: this.w });
    if (fc) cs.push({ a: 1, b: fc, lo: HEAD_W, hi: Math.min(this.fx, this.w) });
    if (this.fy < this.h) rs.push({ a: Math.max(r1, fr + 1), b: r2, lo: this.fy, hi: this.h });
    if (fr) rs.push({ a: 1, b: fr, lo: HEAD_H, hi: Math.min(this.fy, this.h) });
    return rs.flatMap(r => cs.map(c => ({ r1: r.a, r2: r.b, c1: c.a, c2: c.b, x: c.lo, y: r.lo, w: c.hi - c.lo, h: r.hi - r.lo })));
  }
  reveal(r, c) {
    const s = this.scroller;
    this.grow();
    if (c > this.frozen[1]) {
      const p = this.cols.pos(c), left = this.fx - HEAD_W, w = this.cols.size(c);
      if (p < this.sx + left) s.scrollLeft = p - left;
      else if (p + w > this.sx + s.clientWidth) s.scrollLeft = p + w - s.clientWidth;
    }
    if (r > this.frozen[0]) {
      const p = this.rows.pos(r), top = this.fy - HEAD_H, h = this.rows.size(r);
      if (p < this.sy + top) s.scrollTop = p - top;
      else if (p + h > this.sy + s.clientHeight) s.scrollTop = p + h - s.clientHeight;
    }
  }

  // ---- 选区 ----
  select(r, c, extend = false, scroll = true) {
    r = Math.min(MAX_ROW, Math.max(1, r)); c = Math.min(MAX_COL, Math.max(1, c));
    if (!extend) {
      const m = this.merge(r, c);
      this.active = m ? { r: m.r1, c: m.c1 } : { r, c };
    }
    this.head = { r, c };
    const a = this.active;
    this.setSel({ r1: Math.min(a.r, r), c1: Math.min(a.c, c), r2: Math.max(a.r, r), c2: Math.max(a.c, c) });
    if (scroll) this.reveal(r, c);
  }
  selectRange(s) {
    this.active = { r: s.r1, c: s.c1 };
    this.head = { r: s.r2, c: s.c2 };
    this.setSel({ ...s });
  }
  setSel(s) {
    // 选区碰到合并单元格就扩大到包含它
    for (let again = true; again;) {
      again = false;
      for (const m of this.merges) {
        if (m.r1 > s.r2 || m.r2 < s.r1 || m.c1 > s.c2 || m.c2 < s.c1) continue;
        const n = { r1: Math.min(s.r1, m.r1), c1: Math.min(s.c1, m.c1), r2: Math.max(s.r2, m.r2), c2: Math.max(s.c2, m.c2) };
        if (n.r1 !== s.r1 || n.c1 !== s.c1 || n.r2 !== s.r2 || n.c2 !== s.c2) { s = n; again = true; }
      }
    }
    this.sel = s;
    this.draw();
    this.on.select();
  }

  // ---- 绘制 ----
  draw() {
    if (this.raf) return;
    this.raf = requestAnimationFrame(() => { this.raf = 0; this.paint(); });
  }
  paint() {
    if (!this.w) return;
    const g = this.g;
    g.fillStyle = '#fff';
    g.fillRect(0, 0, this.w, this.h);
    for (const p of this.panes()) {
      g.save();
      g.beginPath(); g.rect(p.x, p.y, p.w, p.h); g.clip();
      this.paintPane(p);
      g.restore();
    }
    this.paintHeaders();
    const [fr, fc] = this.frozen;
    g.fillStyle = '#9aa5a0';
    if (fr) g.fillRect(0, this.fy - 1, this.w, 1);
    if (fc) g.fillRect(this.fx - 1, 0, 1, this.h);
  }
  paintPane(p) {
    const g = this.g;
    if (this.gridLines) {
      g.fillStyle = '#e3e7e5';
      for (let c = p.c1; c <= p.c2; c++) g.fillRect(this.x(c) + this.cols.size(c) - 1, p.y, 1, p.h);
      for (let r = p.r1; r <= p.r2; r++) g.fillRect(p.x, this.y(r) + this.rows.size(r) - 1, p.w, 1);
    }
    // 左右多看几列，长文本会溢出到相邻的空单元格
    const list = [];
    for (let r = p.r1; r <= p.r2; r++) {
      if (!this.rows.size(r)) continue;
      for (let c = Math.max(1, p.c1 - 8); c <= Math.min(MAX_COL, p.c2 + 8); c++) {
        const cell = this.cell(r, c);
        if (!cell || !this.cols.size(c)) continue;
        if (this.merge(r, c)) continue;
        list.push([cell, this.rect({ r1: r, c1: c, r2: r, c2: c }), false]);
      }
    }
    for (const m of this.merges) {
      if (m.r1 > p.r2 || m.r2 < p.r1 || m.c1 > p.c2 || m.c2 < p.c1) continue;
      const b = this.rect(m);
      g.fillStyle = '#fff';
      g.fillRect(b.x, b.y, b.w - 1, b.h - 1);
      const cell = this.cell(m.r1, m.c1);
      if (cell) list.push([cell, b, true]);
    }
    for (const [{ st }, b] of list) {
      if (st.bg) { g.fillStyle = st.bg; g.fillRect(b.x - 1, b.y - 1, b.w + 1, b.h + 1); }
      if (st.bar) this.paintBar(st.bar, b);
    }
    for (const [cell, b, merged] of list) this.paintText(cell, b, merged);
    for (const [{ st }, b] of list) {
      if (st.bt) this.line(st.bt, b.x - 1, b.y - .5, b.x + b.w, b.y - .5);
      if (st.bb) this.line(st.bb, b.x - 1, b.y + b.h - .5, b.x + b.w, b.y + b.h - .5);
      if (st.bl) this.line(st.bl, b.x - .5, b.y - 1, b.x - .5, b.y + b.h);
      if (st.br) this.line(st.br, b.x + b.w - .5, b.y - 1, b.x + b.w - .5, b.y + b.h);
    }
    this.paintSelection();
  }
  line([style, color], x1, y1, x2, y2) {
    const g = this.g;
    g.strokeStyle = color || '#000';
    g.lineWidth = style === 'thick' ? 3 : /medium/i.test(style) ? 2 : 1;
    g.setLineDash(/dash/i.test(style) ? [4, 2] : style === 'dotted' ? [1, 2] : []);
    const seg = (dx, dy) => { g.beginPath(); g.moveTo(x1 + dx, y1 + dy); g.lineTo(x2 + dx, y2 + dy); g.stroke(); };
    if (style === 'double') { const h = y1 === y2; seg(h ? 0 : -1, h ? -1 : 0); seg(h ? 0 : 1, h ? 1 : 0); } else seg(0, 0);
    g.setLineDash([]);
  }
  paintBar(bar, b) {
    // v 和 axis 都是在单元格宽度上的比例位置，条形从零轴画到 v
    const w = b.w - 5, from = Math.min(bar.v, bar.axis), to = Math.max(bar.v, bar.axis);
    this.g.globalAlpha = .55;
    this.g.fillStyle = bar.v < bar.axis ? bar.neg : bar.pos;
    this.g.fillRect(b.x + 2 + w * from, b.y + 2, w * (to - from), b.h - 5);
    this.g.globalAlpha = 1;
  }
  paintText(cell, b, merged) {
    const { st, kind } = cell, g = this.g;
    const hide = (st.bar && !st.bar.show) || (st.icon && !st.icon.show);
    const px = st.sz * 4 / 3;
    g.font = `${st.i ? 'italic ' : ''}${st.b ? '600 ' : ''}${px}px ${FONT}`;
    g.textBaseline = 'alphabetic';
    let left = b.x + 4;
    if (st.icon) {
      g.fillStyle = st.icon.c || '#333'; g.textAlign = 'left';
      g.fillText(st.icon.t, left, b.y + b.h / 2 + px * .36);
      left += g.measureText(st.icon.t).width + 4;
    }
    let text = hide ? '' : cell.text;
    if (!text) return;
    let ha = st.ha && st.ha !== 'general' ? st.ha : kind === 'n' ? 'right' : kind === 'c' ? 'center' : 'left';
    if (!['right', 'center'].includes(ha)) ha = 'left';
    const room = b.x + b.w - 5 - left;
    let lines = text.split('\n');
    if (st.w) lines = lines.flatMap(l => this.wrap(l, room));
    else if (lines.length > 1) lines = [lines.join(' ')];
    const wide = Math.max(...lines.map(l => g.measureText(l).width));
    let x1 = b.x, x2 = b.x + b.w - 1;
    if (kind === 'n' && wide > room + 1 && !st.w) {
      lines = ['#'.repeat(Math.max(1, Math.floor(room / g.measureText('#').width)))];
    } else if (wide > room && !merged && !st.w && kind === 't') {
      const free = c => c >= 1 && c <= MAX_COL && !this.cell(cell.r, c)?.text && !this.merge(cell.r, c);
      const over = ha === 'center' ? (wide - room) / 2 : wide - room;
      if (ha !== 'right') for (let c = cell.c + 1, n = over; n > 0 && free(c); c++) { x2 += this.cols.size(c); n -= this.cols.size(c); }
      if (ha !== 'left') for (let c = cell.c - 1, n = over; n > 0 && free(c); c--) { x1 -= this.cols.size(c); n -= this.cols.size(c); }
    }
    const lh = px * 1.3, all = lh * lines.length;
    const top = st.va === 'top' ? b.y + 2 : st.va === 'center' ? b.y + (b.h - all) / 2 : b.y + b.h - all - 2;
    g.save();
    g.beginPath(); g.rect(x1, b.y, x2 - x1, b.h); g.clip();
    g.fillStyle = st.fc || '#1d2420';
    g.textAlign = ha;
    const x = ha === 'left' ? left : ha === 'right' ? b.x + b.w - 5 : (left + b.x + b.w - 5) / 2;
    lines.forEach((l, i) => {
      const y = top + lh * i + lh * .5 + px * .36;
      g.fillText(l, x, y);
      if (st.u || st.s) {
        const w = g.measureText(l).width, from = ha === 'left' ? x : ha === 'right' ? x - w : x - w / 2;
        if (st.u) g.fillRect(from, y + px * .12, w, 1);
        if (st.s) g.fillRect(from, y - px * .3, w, 1);
      }
    });
    g.restore();
  }
  wrap(text, room) {
    const out = [];
    let line = '';
    for (const part of text.match(/[\x21-\x7e]+|\s|./gu) || ['']) {
      if (line && this.g.measureText(line + part).width > room) { out.push(line); line = part.trimStart(); } else line += part;
      while (line.length > 1 && this.g.measureText(line).width > room) {
        let n = line.length - 1;
        while (n > 1 && this.g.measureText(line.slice(0, n)).width > room) n--;
        out.push(line.slice(0, n)); line = line.slice(n);
      }
    }
    out.push(line);
    return out;
  }
  paintSelection() {
    const g = this.g, b = this.rect(this.sel);
    const m = this.merge(this.active.r, this.active.c);
    const a = this.rect(m || { r1: this.active.r, c1: this.active.c, r2: this.active.r, c2: this.active.c });
    g.fillStyle = '#187a4b18';
    g.beginPath(); g.rect(b.x, b.y, b.w, b.h); g.rect(a.x, a.y, a.w, a.h); g.fill('evenodd');
    g.strokeStyle = '#187a4b'; g.lineWidth = 2;
    g.strokeRect(b.x, b.y, b.w - 1, b.h - 1);
    g.fillStyle = '#187a4b'; g.fillRect(b.x + b.w - 5, b.y + b.h - 5, 7, 7);
    g.strokeStyle = '#fff'; g.lineWidth = 1; g.strokeRect(b.x + b.w - 5.5, b.y + b.h - 5.5, 7, 7);
    for (const [area, color] of [[this.fillTo, '#187a4b'], [this.marks, '#66706a'], [this.point, '#2563c9']]) {
      if (!area) continue;
      const f = this.rect(area);
      g.strokeStyle = color; g.setLineDash([4, 3]); g.lineWidth = 1.5;
      g.strokeRect(f.x, f.y, f.w - 1, f.h - 1); g.setLineDash([]);
    }
  }
  paintHeaders() {
    const g = this.g, s = this.sel;
    g.font = `12px ${FONT}`; g.textAlign = 'center'; g.textBaseline = 'middle';
    g.fillStyle = '#f5f7f6';
    g.fillRect(0, 0, this.w, HEAD_H); g.fillRect(0, 0, HEAD_W, this.h);
    const done = new Set();
    for (const p of this.panes()) {
      if (!done.has('c' + p.c1)) {
        done.add('c' + p.c1);
        g.save(); g.beginPath(); g.rect(p.x, 0, p.w, HEAD_H); g.clip();
        for (let c = p.c1; c <= p.c2; c++) {
          const x = this.x(c), w = this.cols.size(c), on = c >= s.c1 && c <= s.c2;
          if (!w) continue;
          if (on) { g.fillStyle = '#d3e8dc'; g.fillRect(x, 0, w, HEAD_H); }
          g.fillStyle = on ? '#11613a' : '#66706a'; g.fillText(colName(c), x + w / 2, HEAD_H / 2 + 1);
          g.fillStyle = '#d5dbd8'; g.fillRect(x + w - 1, 0, 1, HEAD_H);
        }
        g.restore();
      }
      if (!done.has('r' + p.r1)) {
        done.add('r' + p.r1);
        g.save(); g.beginPath(); g.rect(0, p.y, HEAD_W, p.h); g.clip();
        for (let r = p.r1; r <= p.r2; r++) {
          const y = this.y(r), h = this.rows.size(r), on = r >= s.r1 && r <= s.r2;
          if (!h) continue;
          if (on) { g.fillStyle = '#d3e8dc'; g.fillRect(0, y, HEAD_W, h); }
          g.fillStyle = on ? '#11613a' : '#66706a'; g.fillText(r, HEAD_W / 2, y + h / 2 + 1);
          g.fillStyle = '#d5dbd8'; g.fillRect(0, y + h - 1, HEAD_W, 1);
        }
        g.restore();
      }
    }
    g.fillStyle = '#f5f7f6'; g.fillRect(0, 0, HEAD_W, HEAD_H);
    g.fillStyle = '#c5cdc9'; g.fillRect(0, HEAD_H - 1, this.w, 1); g.fillRect(HEAD_W - 1, 0, 1, this.h);
  }

  // ---- 鼠标 ----
  hit(e) {
    const b = this.root.getBoundingClientRect(), x = e.clientX - b.left, y = e.clientY - b.top;
    const h = { x, y, r: this.rowAt(y), c: this.colAt(x), zone: 'cell' };
    if (x < HEAD_W && y < HEAD_H) h.zone = 'corner';
    else if (y < HEAD_H) {
      h.zone = 'col';
      for (const c of [h.c, h.c - 1]) if (c > 0 && Math.abs(this.x(c) + this.cols.size(c) - x) < 5) { h.resize = c; break; }
    } else if (x < HEAD_W) {
      h.zone = 'row';
      for (const r of [h.r, h.r - 1]) if (r > 0 && Math.abs(this.y(r) + this.rows.size(r) - y) < 4) { h.resize = r; break; }
    } else {
      const s = this.rect(this.sel);
      if (Math.abs(x - s.x - s.w + 1) < 6 && Math.abs(y - s.y - s.h + 1) < 6) h.zone = 'handle';
    }
    return h;
  }
  mouse() {
    let drag = null, last = null, timer = 0;
    const move = e => {
      last = e;
      const h = this.hit(e);
      if (!drag) {
        this.root.style.cursor = h.resize ? (h.zone === 'col' ? 'col-resize' : 'row-resize') : h.zone === 'handle' ? 'crosshair' : h.zone === 'cell' ? 'cell' : 'default';
        return;
      }
      if (drag.kind === 'cell') this.select(h.r, h.c, true, false);
      else if (drag.kind === 'point') { this.point = this.span(drag, h); this.on.point(this.point, true); this.draw(); }
      else if (drag.kind === 'col') { this.head = { r: 1, c: h.c }; this.setSel({ r1: 1, r2: MAX_ROW, c1: Math.min(drag.c, h.c), c2: Math.max(drag.c, h.c) }); }
      else if (drag.kind === 'row') { this.head = { r: h.r, c: 1 }; this.setSel({ c1: 1, c2: MAX_COL, r1: Math.min(drag.r, h.r), r2: Math.max(drag.r, h.r) }); }
      else if (drag.kind === 'handle') {
        const s = this.sel, dy = Math.max(h.r - s.r2, s.r1 - h.r, 0), dx = Math.max(h.c - s.c2, s.c1 - h.c, 0);
        this.fillTo = !dx && !dy ? null : dy >= dx
          ? { ...s, r1: Math.min(s.r1, h.r), r2: Math.max(s.r2, h.r) } : { ...s, c1: Math.min(s.c1, h.c), c2: Math.max(s.c2, h.c) };
        this.draw();
      } else if (drag.kind === 'resize') {
        const v = drag.axis === 'col' ? h.x - this.x(drag.i) : h.y - this.y(drag.i);
        drag.v = Math.max(drag.axis === 'col' ? 24 : 14, Math.round(v));
        const ax = drag.axis === 'col' ? this.cols : this.rows;
        const list = ax.idx.map((i, k) => [i, ax.px[k]]).filter(x => x[0] !== drag.i);
        ax.set([...list, [drag.i, drag.v]].sort((a, b) => a[0] - b[0]));
        this.draw();
      }
    };
    const up = () => {
      clearInterval(timer);
      removeEventListener('pointermove', move); removeEventListener('pointerup', up); removeEventListener('pointercancel', up);
      const d = drag; drag = null;
      if (d.kind === 'handle' && this.fillTo) { const t = this.fillTo; this.fillTo = null; this.on.fill(this.sel, t); }
      if (d.kind === 'resize' && d.v) this.on.resize(d.axis, d.i, d.v);
      this.draw();
    };
    this.root.addEventListener('pointermove', e => { if (!drag) move(e); });
    this.root.addEventListener('pointerdown', e => {
      if (e.target.tagName === 'TEXTAREA') return;
      // 点在滚动条上时不处理
      const b = this.scroller.getBoundingClientRect();
      if (e.clientX > b.left + this.scroller.clientWidth || e.clientY > b.top + this.scroller.clientHeight) return;
      e.preventDefault();
      const h = this.hit(e);
      if (e.button === 2) {
        const s = this.sel;
        const inside = h.zone === 'col' ? h.c >= s.c1 && h.c <= s.c2 && s.r2 === MAX_ROW
          : h.zone === 'row' ? h.r >= s.r1 && h.r <= s.r2 && s.c2 === MAX_COL
          : h.r >= s.r1 && h.r <= s.r2 && h.c >= s.c1 && h.c <= s.c2;
        if (!inside) this.pick(h);
        return;
      }
      if (e.button) return;
      if (h.zone === 'cell' && this.on.canPoint()) {
        drag = { kind: 'point', r: h.r, c: h.c };
        this.point = this.span(h, h); this.on.point(this.point, false);
      } else {
        this.on.leave();
        if (h.resize) drag = { kind: 'resize', axis: h.zone, i: h.resize };
        else if (h.zone === 'handle') drag = { kind: 'handle' };
        else if (e.shiftKey && h.zone === 'cell') { this.select(h.r, h.c, true); drag = { kind: 'cell' }; }
        else { this.pick(h); drag = { kind: h.zone, r: h.r, c: h.c }; }
      }
      addEventListener('pointermove', move); addEventListener('pointerup', up); addEventListener('pointercancel', up);
      last = e;
      timer = setInterval(() => { // 拖到边缘自动滚动
        if (!['cell', 'handle', 'col', 'row', 'point'].includes(drag?.kind)) return;
        const b = this.scroller.getBoundingClientRect(), s = this.scroller;
        const dx = last.clientX > b.right - 16 ? 30 : last.clientX < b.left && drag.kind !== 'row' ? -30 : 0;
        const dy = last.clientY > b.bottom - 16 ? 25 : last.clientY < b.top && drag.kind !== 'col' ? -25 : 0;
        if (dx || dy) { s.scrollBy(dx, dy); move(last); }
      }, 50);
      this.draw();
    });
    // 焦点一直留在编辑框里，键盘和输入法才能直接用
    this.root.addEventListener('mousedown', e => {
      const b = this.scroller.getBoundingClientRect();
      if (e.target.tagName !== 'TEXTAREA' && e.clientX <= b.left + this.scroller.clientWidth && e.clientY <= b.top + this.scroller.clientHeight) e.preventDefault();
    });
    this.root.addEventListener('dblclick', e => {
      if (e.target.tagName === 'TEXTAREA') return;
      const h = this.hit(e);
      if (h.zone === 'col' && h.resize) this.on.autofit(h.resize);
      else if (h.zone === 'cell') this.on.edit();
    });
    this.root.addEventListener('contextmenu', e => { if (e.target.tagName !== 'TEXTAREA') { e.preventDefault(); this.on.menu(e, this.hit(e)); } });
  }
  span(a, b) { return { r1: Math.min(a.r, b.r), c1: Math.min(a.c, b.c), r2: Math.max(a.r, b.r), c2: Math.max(a.c, b.c) }; }
  pick(h) {
    if (h.zone === 'corner') this.selectRange({ r1: 1, c1: 1, r2: Math.max(1, this.used[0]), c2: Math.max(1, this.used[1]) });
    else if (h.zone === 'col') { this.active = { r: 1, c: h.c }; this.head = { r: 1, c: h.c }; this.setSel({ r1: 1, r2: MAX_ROW, c1: h.c, c2: h.c }); }
    else if (h.zone === 'row') { this.active = { r: h.r, c: 1 }; this.head = { r: h.r, c: 1 }; this.setSel({ c1: 1, c2: MAX_COL, r1: h.r, r2: h.r }); }
    else this.select(h.r, h.c, false, false);
  }
}

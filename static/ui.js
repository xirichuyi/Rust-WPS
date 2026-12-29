// 表格和文档共用的界面小工具
export const $ = s => document.querySelector(s);
export const tz = Intl.DateTimeFormat().resolvedOptions().timeZone || 'UTC';
export const el = (tag, props = {}, ...kids) => { const n = Object.assign(document.createElement(tag), props); n.append(...kids); return n; };

let toastTimer;
export function toast(text) {
  const t = $('#toast');
  t.textContent = text; t.hidden = false;
  clearTimeout(toastTimer);
  toastTimer = setTimeout(() => t.hidden = true, 4000);
}
export async function api(method, url, body) {
  const raw = body instanceof Blob;
  let r;
  try {
    r = await fetch(url, {
      method, headers: { 'x-wps': '1', ...(body && !raw && { 'content-type': 'application/json' }) },
      body: raw || !body ? body : JSON.stringify(body),
    });
  } catch { throw new Error('连不上服务，请确认程序还在运行'); }
  const text = await r.text();
  let data; try { data = JSON.parse(text); } catch { data = null; }
  if (!r.ok) throw new Error(data?.error || text || `请求失败（${r.status}）`);
  return data ?? text;
}
export const guard = f => async (...a) => { try { return await f(...a); } catch (e) { toast(e.message); } };

// ======== 弹出层 ========
const popup = $('#popup');
let refocus = () => {};
export const onRefocus = f => { refocus = f; };
export function closePopup() { popup.hidden = true; popup.style.width = ''; }
export function openPopup(cls, x, y) {
  popup.className = cls; popup.hidden = false;
  popup.style.left = Math.max(4, Math.min(x, innerWidth - popup.offsetWidth - 8)) + 'px';
  popup.style.top = Math.max(4, Math.min(y, innerHeight - popup.offsetHeight - 8)) + 'px';
}
export function popupMenu(anchor, items, at) {
  popup.replaceChildren(...items.map(i => {
    if (!i) return el('hr');
    const b = el('button', { textContent: i[0] });
    b.onclick = () => { closePopup(); refocus(); i[1](); };
    return b;
  }));
  const b = anchor?.getBoundingClientRect();
  openPopup('menu', at ? at.x : b.left, at ? at.y : b.bottom + 4);
  // 下面放不下就放到按钮上面
  if (!at && b.bottom + 4 + popup.offsetHeight > innerHeight) popup.style.top = Math.max(4, b.top - popup.offsetHeight - 8) + 'px';
}
export function palette(anchor, pick) {
  // 上面一行是主色，往下由浅到深；最后一行是标准色。和客户端用同一套颜色
  const base = [0x000000, 0x44546a, 0x2b50d8, 0x0b7a4b, 0xc00000, 0xed7d31, 0xffc000, 0x00a3a3, 0x7030a0, 0xd6336c], grey = [0x000000, 0xffffff, 0xd9d9d9, 0xa6a6a6, 0x595959];
  const hex = n => '#' + n.toString(16).padStart(6, '0').toUpperCase();
  const shade = (c, k) => [16, 8, 0].reduce((o, s) => { const v = c >> s & 255; return o | Math.round(k >= 0 ? v + (255 - v) * k : v * (1 + k)) << s; }, 0);
  const rows = [0, .85, .65, .4, -.3].map((k, r) => base.map((c, i) => hex(i ? shade(c, k) : grey[r])));
  rows.push(['#C00000', '#FF0000', '#FFC000', '#FFFF00', '#92D050', '#00B050', '#00B0F0', '#0070C0', '#002060', '#7030A0']);
  const none = el('button', { className: 'none', textContent: '自动' });
  none.onclick = () => { closePopup(); pick(''); };
  popup.replaceChildren(none, ...rows.flat().map(c => { const b = el('button', { title: c, ariaLabel: c }); b.style.background = c; b.onclick = () => { closePopup(); pick(c); }; return b; }));
  const b = anchor.getBoundingClientRect();
  openPopup('colors', b.left, b.bottom + 4);
}
popup.addEventListener('mousedown', e => { if (!e.target.closest('input, select, label')) e.preventDefault(); });
addEventListener('pointerdown', e => { if (!popup.contains(e.target)) closePopup(); }, true);
addEventListener('keydown', e => { if (e.key === 'Escape') closePopup(); });


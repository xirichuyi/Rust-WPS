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
export function closePopup() { popup.hidden = true; }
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
  const rows = [
    ['#000000', '#404040', '#7F7F7F', '#BFBFBF', '#D9D9D9', '#F2F2F2', '#FFFFFF', '#5C4033'],
    ['#C00000', '#E36C0A', '#BF9000', '#38761D', '#0B7A75', '#1F4E79', '#351C75', '#741B47'],
    ['#FF0000', '#FF9900', '#FFD966', '#6AA84F', '#45B8AC', '#3D85C6', '#674EA7', '#C27BA0'],
    ['#F4CCCC', '#FCE5CD', '#FFF2CC', '#D9EAD3', '#D0F0EC', '#DDEBF7', '#D9D2E9', '#EAD1DC'],
  ];
  const none = el('button', { className: 'none', textContent: '自动 / 无' });
  none.onclick = () => { closePopup(); pick(''); };
  popup.replaceChildren(...rows.flat().map(c => { const b = el('button', { title: c, ariaLabel: c }); b.style.background = c; b.onclick = () => { closePopup(); pick(c); }; return b; }), none);
  const b = anchor.getBoundingClientRect();
  openPopup('colors', b.left, b.bottom + 4);
}
popup.addEventListener('mousedown', e => { if (!e.target.closest('input, select, label')) e.preventDefault(); });
addEventListener('pointerdown', e => { if (!popup.contains(e.target)) closePopup(); }, true);
addEventListener('keydown', e => { if (e.key === 'Escape') closePopup(); });


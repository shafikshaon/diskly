'use strict';
const call = (cmd, args) => window.__TAURI__.core.invoke(cmd, args);
const $ = id => document.getElementById(id);
let HOME = '', OV = null, page = 'Overview', where = null, visit = 0;
const picked = new Map(); // path -> size

// Builds elements from text, never from HTML, so odd file names can't inject markup.
function h(tag, props, ...kids) {
  const svg = ['svg', 'path', 'line', 'circle', 'rect', 'text', 'g'].includes(tag);
  const e = svg ? document.createElementNS('http://www.w3.org/2000/svg', tag) : document.createElement(tag);
  for (const [k, v] of Object.entries(props || {})) {
    if (v === false || v == null) continue;
    if (k.startsWith('on')) e.addEventListener(k.slice(2), v);
    else if (k === 'tip') tip(e, v);
    else if (k === 'checked' || k === 'value' || k === 'indeterminate') e[k] = v;
    else e.setAttribute(k, v === true ? '' : v);
  }
  e.append(...kids.flat(9).filter(k => k != null && k !== false));
  return e;
}
const size = b => {
  const a = Math.abs(b);
  for (const [n, u] of [[1e12, 'TB'], [1e9, 'GB'], [1e6, 'MB'], [1e3, 'KB']]) if (a >= n) return (b / n).toFixed(a / n < 100 && n >= 1e9 ? 1 : 0) + ' ' + u;
  return b + ' B';
};
const delta = b => (b < 0 ? '−' : '+') + size(Math.abs(b));
const short = p => p.startsWith(HOME) ? '~' + p.slice(HOME.length) : p;
const date = ts => new Date(ts * 1000).toLocaleDateString(undefined, { day: 'numeric', month: 'short', year: 'numeric' });
const time = ts => new Date(ts * 1000).toLocaleString(undefined, { day: 'numeric', month: 'short', hour: '2-digit', minute: '2-digit' });
const count = n => n.toLocaleString();

function tip(e, text) {
  const t = $('tip');
  const at = (x, y) => { t.textContent = typeof text === 'function' ? text() : text; t.hidden = false; t.style.left = Math.min(x + 12, innerWidth - t.offsetWidth - 8) + 'px'; t.style.top = Math.min(y + 14, innerHeight - t.offsetHeight - 8) + 'px'; };
  e.addEventListener('mousemove', ev => at(ev.clientX, ev.clientY));
  e.addEventListener('mouseleave', () => t.hidden = true);
  e.addEventListener('focus', () => { const r = e.getBoundingClientRect(); at(r.left, r.bottom - 10); });
  e.addEventListener('blur', () => t.hidden = true);
}
let toastTimer;
function toast(m) { const t = $('toast'); t.textContent = m; t.className = 'on'; clearTimeout(toastTimer); toastTimer = setTimeout(() => t.className = '', 6000); }
function ask(title, body, yes, danger) {
  return new Promise(done => {
    const d = $('dialog');
    const end = v => { d.close(); done(v); };
    d.oncancel = () => done(false);
    d.replaceChildren(h('h2', {}, title), h('div', {}, body), h('div', { class: 'row' }, h('span', { class: 'grow' }),
      h('button', { onclick: () => end(false), autofocus: true }, 'Cancel'), h('button', { class: danger ? 'danger' : 'primary', onclick: () => end(true) }, yes)));
    d.showModal();
  });
}
const reveal = p => h('button', { class: 'link', onclick: () => call('reveal', { path: p }), 'aria-label': 'Show in Finder: ' + p }, 'Show');
const pathCell = (p, extra) => h('td', { class: 'path' }, h('div', { class: 'ell', tip: p }, short(p)), extra && h('div', { class: 'muted ell' }, extra));
const table = (heads, rows) => h('table', {}, h('thead', {}, h('tr', {}, heads.map(t => h('th', { class: t[0] === '#' && 'num' }, t.replace('#', ''))))), h('tbody', {}, rows));
// A table you can search and sort. Columns: t title, v sort value, num right-aligned, cell the <td>.
function grid(rows, cols, o = {}) {
  let [by, dir] = o.sort || [-1, 1], q = '', shown = 200;
  const body = h('div'), el = h('div', {}, o.search && h('input', { type: 'search', class: 'search', placeholder: o.search, 'aria-label': o.search, oninput: e => el.filter(e.target.value) }), body);
  const draw = () => {
    const l = q ? rows.filter(x => o.text(x).toLowerCase().includes(q)) : rows.slice();
    if (by >= 0) l.sort((a, b) => { const x = cols[by].v(a), y = cols[by].v(b); return (typeof x === 'string' ? x.localeCompare(y) : x - y) * dir; });
    body.replaceChildren(l.length ? h('table', {}, h('thead', {}, h('tr', {}, cols.map((c, i) => h('th', { class: c.num && 'num', 'aria-sort': i === by && (dir > 0 ? 'ascending' : 'descending') },
      c.v ? h('button', { class: 'sort', onclick: () => { dir = i === by ? -dir : c.num ? -1 : 1; by = i; draw(); } }, c.t, i === by ? (dir > 0 ? ' ↑' : ' ↓') : '') : c.t || '')))), h('tbody', {}, l.slice(0, shown).map(x => h('tr', { 'data-ql': o.look ? o.look(x) : x.path }, cols.map(c => c.cell(x))))))
      : h('p', { class: 'muted' }, q ? 'Nothing matches your search.' : o.empty || 'Nothing here.'), l.length > shown ? h('button', { onclick: () => { shown += 500; draw(); } }, `Show more (${count(l.length - shown)} left)`) : '');
    return l.length;
  };
  el.filter = t => { q = t.trim().toLowerCase(); shown = 200; return draw(); };
  draw();
  return el;
}
const colSize = { t: 'Size', num: true, v: x => x.size, cell: x => h('td', { class: 'num' }, size(x.size)) };
const colShow = { cell: x => h('td', {}, reveal(x.path)) };
const colBox = blocked => ({ cell: x => h('td', {}, box(x.path, x.size, blocked && blocked(x))) });
const card = (...k) => h('div', { class: 'card' }, ...k);
const tile = (label, value, note) => h('div', { class: 'card tile' }, h('small', {}, label), h('b', { class: 'num' }, value), note && h('small', {}, note));
const ICONS = {
  Overview: 'M10 2.5a7.5 7.5 0 1 0 7.5 7.5H10z M13 2.6A7.5 7.5 0 0 1 17.4 7H13z',
  'What changed': 'M2.5 14.5l5-5 3.5 3.5 6.5-7 M13 6h4.5v4.5',
  Explorer: 'M2.5 5.5a1 1 0 0 1 1-1h4l2 2h7a1 1 0 0 1 1 1v7a1 1 0 0 1-1 1h-13a1 1 0 0 1-1-1z',
  Cleaner: 'M10 2.5l1.8 5.7 5.7 1.8-5.7 1.8L10 17.5l-1.8-5.7L2.5 10l5.7-1.8z',
  'Cache growth': 'M3 17h14 M5 14v-3 M9 14V8 M13 14V9 M16.5 14V4',
  'Large & old files': 'M5 2.5h6.5l3.5 3.5v11.5H5z M11.5 2.5V6H15 M10 9v4 M10 13l2-1.5',
  Duplicates: 'M7 7h10v10H7z M13 7V3H3v10h4',
  Apps: 'M3 3h5.5v5.5H3z M11.5 3H17v5.5h-5.5z M3 11.5h5.5V17H3z M11.5 11.5H17V17h-5.5z',
  'SSD health': 'M2 10h3.5l2-5 4 10 2-5H18',
  'Cleanup history': 'M10 2.5a7.5 7.5 0 1 1-7 4.800 M2.5 3v4.5H7 M10 6v4.5l3 1.5',
  Settings: 'M3 6h8 M15 6h2 M3 14h2 M9 14h8 M13 4v4 M7 12v4',
  'Old projects': 'M7 6l-4 4 4 4 M13 6l4 4-4 4 M11.5 3.5l-3 13',
  'Cloud drives': 'M6 15.5h8.5a3.5 3.5 0 0 0 .4-7 5 5 0 0 0-9.6 1.3A3 3 0 0 0 6 15.5z',
  'Backups & mail': 'M6.5 2.5h7a1 1 0 0 1 1 1v13a1 1 0 0 1-1 1h-7a1 1 0 0 1-1-1v-13a1 1 0 0 1 1-1z M9 15h2',
  Drives: 'M3 11.5h14v4a1 1 0 0 1-1 1H4a1 1 0 0 1-1-1z M3 11.5l2.5-7h9l2.5 7 M13.5 14h1',
  Rules: 'M3 5h14 M3 10h8 M3 15h5 M11.5 14.5l2 2 4-4.5',
  'By type': 'M10 3l7 3.5-7 3.5-7-3.5z M3 10l7 3.5 7-3.5 M3 13.5l7 3.5 7-3.5',
};
const icon = (name, px = 18) => h('svg', { viewBox: '0 0 20 20', style: `width:${px}px;height:${px}px;flex:none`, fill: 'none', stroke: 'currentColor', 'stroke-width': 1.5, 'stroke-linejoin': 'round', 'stroke-linecap': 'round', 'aria-hidden': 'true' }, h('path', { d: ICONS[name] }));
const empty = (name, title, text, ...more) => h('div', { class: 'card empty' }, icon(name, 40), h('h2', {}, title), h('p', { class: 'muted' }, text), ...more);
const scanButton = () => h('button', { class: 'primary', onclick: scan, disabled: scanning }, scanning ? 'Scanning…' : 'Scan now');
const head = (t, sub) => [h('h1', {}, t), h('p', { class: 'muted' }, sub)];
const TAGS = { safe: '✓ Safe', review: '! Review', keep: '✕ Don’t touch' };

// ---- Selection and the Trash ----
function box(path, bytes, disabled) {
  return h('input', { type: 'checkbox', checked: picked.has(path), disabled, 'data-path': path, 'aria-label': 'Select ' + path,
    onchange: e => { e.target.checked ? picked.set(path, bytes) : picked.delete(path); drawBar(); } });
}
function drawBar() {
  const total = [...picked.values()].reduce((a, b) => a + b, 0);
  $('bar').hidden = !picked.size;
  const cloud = page === 'Cloud drives';
  $('bar').replaceChildren(h('b', {}, `${count(picked.size)} selected, ${size(total)}`), h('span', { class: 'grow', style: 'flex:1' }),
    h('button', { onclick: () => { picked.clear(); document.querySelectorAll('input[data-path]').forEach(i => i.checked = false); drawBar(); } }, 'Clear selection'),
    page === 'Explorer' && h('button', { onclick: compressPicked }, 'Compress…'),
    !cloud && h('button', { onclick: moveToDrive }, 'Move to drive…'),
    cloud ? h('button', { class: 'primary', onclick: evictPicked }, 'Remove downloads…') : h('button', { class: 'primary', onclick: trashPicked }, 'Move to Trash…'));
}
const report = (r, done) => toast(done + (r.failed.length ? `\nNot done: ${r.failed.slice(0, 4).join('\n')}${r.failed.length > 4 ? `\nand ${r.failed.length - 4} more` : ''}` : ''));
const listOf = list => [h('ul', {}, list.slice(0, 200).map(([p, s]) => h('li', {}, `${short(p)} (${size(s)})`))), list.length > 200 && h('p', {}, `and ${count(list.length - 200)} more`)];
async function moveToDrive() {
  const list = [...picked];
  try {
    const dest = await call('pick_destination'); if (!dest) return;
    if (!await ask(`Move ${count(list.length)} ${list.length === 1 ? 'item' : 'items'} to another drive?`, [h('p', {}, `Diskly copies them to ${dest}, compares every file with the original, and only then moves the originals to the Trash. Empty the Trash to free the space.`), ...listOf(list)], 'Copy and move')) return;
    toast('Copying and checking. This can take a while for large items…');
    const r = await call('move_to_drive', { paths: list.map(x => x[0]), dest });
    report(r, `Moved ${count(r.moved.length)} to ${dest} (${size(r.size)}). The originals are in the Trash.`);
    picked.clear(); drawBar(); go(page);
  } catch (e) { toast(String(e)); }
}
async function compressPicked() {
  const list = [...picked];
  if (!await ask(`Compress ${count(list.length)} ${list.length === 1 ? 'folder' : 'folders'}?`, [h('p', {}, 'Diskly makes a compressed copy with macOS’s built-in file compression, checks every file against the original, then puts the copy in its place. Files open as usual. The originals go to the Trash, so empty it to free the space. Folders that would shrink by less than 10% are left as they are.'), ...listOf(list)], 'Compress')) return;
  toast('Compressing and checking. This can take a while…');
  try { const r = await call('compress', { paths: list.map(x => x[0]) }); report(r, `Compressed ${count(r.done)} ${r.done === 1 ? 'folder' : 'folders'}, saving ${size(r.saved)}.`); picked.clear(); drawBar(); go(page); } catch (e) { toast(String(e)); }
}
async function evictPicked() {
  const list = [...picked];
  if (!await ask(`Remove ${count(list.length)} ${list.length === 1 ? 'download' : 'downloads'}?`, [h('p', {}, 'The files stay in iCloud Drive and on your other devices. They download again when you open them, so you need internet access to use them.'), ...listOf(list)], 'Remove downloads')) return;
  try { const r = await call('evict', { paths: list.map(x => x[0]) }); report(r, `Freed ${size(r.size)} from ${count(r.done)} files. They’re still in iCloud Drive.`); picked.clear(); drawBar(); go(page); } catch (e) { toast(String(e)); }
}
// ---- Export ----
const csv = rows => rows.map(r => r.map(v => { let s = String(v ?? ''); if (typeof v !== 'number' && /^[=+\-@\t\r]/.test(s)) s = "'" + s; return '"' + s.replace(/"/g, '""') + '"'; }).join(',')).join('\r\n') + '\r\n';
async function exportCsv(name, rows) {
  try { const p = await call('save_file', { name: `${name} ${new Date().toLocaleDateString('sv')}.csv`, text: csv(rows) }); if (p) toast('Saved ' + short(p)); } catch (e) { toast(String(e)); }
}
const exportButton = (name, rows) => h('button', { onclick: () => exportCsv(name, rows()) }, 'Export CSV…');
const iso = ts => ts ? new Date(ts * 1000).toISOString().slice(0, 19).replace('T', ' ') : '';
async function trashPicked() {
  const list = [...picked];
  const ok = await ask(`Move ${count(list.length)} ${list.length === 1 ? 'item' : 'items'} to the Trash?`,
    [h('p', {}, 'You can put them back from the Trash. Space is freed only when the Trash is emptied.'), ...listOf(list)], 'Move to Trash');
  if (!ok) return;
  try {
    const r = await call('move_to_trash', { paths: list.map(x => x[0]) });
    toast(`Moved ${count(r.moved.length)} to the Trash (${size(r.size)}).` + (r.failed.length ? `\nNot moved: ${r.failed.slice(0, 4).join('\n')}${r.failed.length > 4 ? `\nand ${r.failed.length - 4} more` : ''}` : ''));
    picked.clear(); drawBar(); go(page);
  } catch (e) { toast(String(e)); }
}

// ---- Charts ----
const USED = ['used', 'Used', 'var(--s1)'], FREE = ['free', 'Free', 'var(--s3)'];
// One line per series on a shared axis. With `whole`, the axis runs from zero to the full disk.
function lineChart(days, total, label = 'Space per day', series = [USED], whole = false, onpick = null) {
  const many = series.length > 1, W = 960, H = whole ? 250 : 190, L = 56, R = many ? 110 : 70, pts = days.flatMap(d => series.map(s => d[s[0]]));
  const lo = Math.min(...pts), hi = Math.max(...pts), pad = Math.max((hi - lo) * .2, hi * .02, 1e5);
  const raw = whole ? total / 5 : (hi - lo + 2 * pad) / 3, mag = 10 ** Math.floor(Math.log10(raw)), unit = [1, 2, 5, 10].find(n => n * mag >= raw) * mag;
  const min = whole ? 0 : Math.max(0, Math.floor((lo - pad) / unit) * unit), max = Math.ceil((whole ? total : hi + pad) / unit) * unit;
  const t0 = Date.parse(days[0].day), t1 = Date.parse(days.at(-1).day), last = days.at(-1);
  const x = d => L + (t1 === t0 ? .5 : (Date.parse(d.day) - t0) / (t1 - t0)) * (W - L - R), y = v => 10 + (1 - (v - min) / (max - min)) * (H - 40);
  const ticks = Array.from({ length: Math.round((max - min) / unit) + 1 }, (_, i) => min + i * unit);
  const path = k => days.map((d, i) => `${i ? 'L' : 'M'}${x(d)},${y(d[k])}`).join('');
  const cross = h('line', { y1: 10, y2: H - 30, stroke: 'var(--muted)', visibility: 'hidden' });
  const dots = series.map(s => h('circle', { r: 4.5, fill: s[2], stroke: 'var(--surface)', 'stroke-width': 2 }));
  const at = d => { dots.forEach((c, i) => { c.setAttribute('cx', x(d)); c.setAttribute('cy', y(d[series[i][0]])); }); cross.setAttribute('x1', x(d)); cross.setAttribute('x2', x(d)); };
  // End labels keep 15 px apart when the lines meet.
  const ends = series.map(s => ({ s, y: y(last[s[0]]) })).sort((a, b) => a.y - b.y);
  if (many && ends[1].y - ends[0].y < 15) { const m = (ends[0].y + ends[1].y) / 2; ends[0].y = m - 7.5; ends[1].y = m + 7.5; }
  at(last);
  let near = last;
  const svg = h('svg', { viewBox: `0 0 ${W} ${H}`, role: 'img', 'aria-label': `${label}. Now ${series.map(s => `${size(last[s[0]])} ${many ? s[1].toLowerCase() : ''}`).join(', ')}` },
    ticks.map(v => h('g', {}, h('line', { x1: L, x2: W - R, y1: y(v), y2: y(v), stroke: 'var(--line)' }), h('text', { x: L - 8, y: y(v) + 4, 'text-anchor': 'end' }, size(v)))),
    series.map(s => h('g', {}, !many && h('path', { d: `${path(s[0])}L${x(last)},${H - 30}L${x(days[0])},${H - 30}Z`, fill: s[2], opacity: .1 }),
      h('path', { d: path(s[0]), fill: 'none', stroke: s[2], 'stroke-width': 2, 'stroke-linejoin': 'round', 'stroke-linecap': 'round' }))), cross, dots,
    ends.map(e => h('text', { x: x(last) + 10, y: e.y + 4 }, (many ? e.s[1] + ' ' : '') + size(last[e.s[0]]))),
    h('text', { x: L, y: H - 8 }, days[0].day), days.length > 1 && h('text', { x: W - R, y: H - 8, 'text-anchor': 'end' }, last.day),
    h('rect', { x: L, y: 0, width: W - L - R, height: H, fill: 'transparent', style: onpick ? 'cursor:pointer' : null, onclick: onpick && (() => onpick(near.day)),
      onmousemove: e => { const r = svg.getBoundingClientRect(), px = (e.clientX - r.left) / r.width * W; near = days.reduce((a, b) => Math.abs(x(b) - px) < Math.abs(x(a) - px) ? b : a); at(near); cross.setAttribute('visibility', 'visible'); },
      onmouseleave: () => { at(last); cross.setAttribute('visibility', 'hidden'); }, tip: () => `${near.day}\n${series.map(s => (many ? s[1] + ': ' : '') + size(near[s[0]])).join('\n')}${onpick ? '\nClick to see what changed' : ''}` }));
  return many ? h('div', {}, h('div', { class: 'row', style: 'gap:18px;margin-bottom:8px' }, series.map(s => h('span', {}, h('i', { class: 'key', style: 'background:' + s[2] }), s[1]))), svg) : svg;
}
function spark(points) {
  if (points.length < 2) return h('span', { class: 'muted' }, 'From next scan');
  const v = points.map(p => p[1]), lo = Math.min(...v), hi = Math.max(...v), t0 = points[0][0], t1 = points.at(-1)[0] || 1;
  const x = p => 2 + (p[0] - t0) / Math.max(1, t1 - t0) * 112, y = p => hi === lo ? 12 : 21 - (p[1] - lo) / (hi - lo) * 18, e = points.at(-1);
  return h('svg', { viewBox: '0 0 120 24', style: 'width:120px;height:24px', 'aria-hidden': 'true' }, h('path', { d: points.map((p, i) => `${i ? 'L' : 'M'}${x(p)},${y(p)}`).join(''), fill: 'none', stroke: 'var(--s1)', 'stroke-width': 2, 'stroke-linejoin': 'round' }), h('circle', { cx: x(e), cy: y(e), r: 3, fill: 'var(--s1)' }));
}
function barChart(days) {
  const W = 960, H = 170, L = 56, top = Math.max(...days.map(d => d.written), 1), mag = 10 ** Math.floor(Math.log10(top)), max = [1, 2, 4, 6, 8, 10].find(n => n * mag >= top) * mag, step = (W - L) / Math.max(days.length, 7), w = Math.min(24, step - 2);
  return h('svg', { viewBox: `0 0 ${W} ${H}`, role: 'img', 'aria-label': 'Data written per day' },
    [0, .5, 1].map(f => h('g', {}, h('line', { x1: L, x2: W, y1: 140 - 125 * f, y2: 140 - 125 * f, stroke: 'var(--line)' }), h('text', { x: L - 8, y: 144 - 125 * f, 'text-anchor': 'end' }, size(max * f)))),
    days.map((d, i) => { const hh = Math.max(1, 125 * d.written / max), r = Math.min(4, hh), x = L + i * step + (step - w) / 2, y = 140 - hh;
      return h('g', { tip: `${d.day}\n${size(d.written)} written` }, h('rect', { x: L + i * step, y: 0, width: step, height: 140, fill: 'transparent' }),
        h('path', { d: `M${x},140V${y + r}q0,${-r} ${r},${-r}h${w - 2 * r}q${r},0 ${r},${r}V140Z`, fill: 'var(--s1)' })); }),
    h('text', { x: L, y: H - 8 }, days[0].day), days.length > 1 && h('text', { x: L + days.length * step, y: H - 8, 'text-anchor': 'end' }, days.at(-1).day));
}
function treemap(items, onopen) {
  const box = h('div', { class: 'map' }), W = 1000, H = 320;
  const list = items.filter(i => i.size > 0).slice(0, 40), total = list.reduce((a, i) => a + i.size, 0);
  if (!total) return box;
  // Squarified layout: grow each strip while its worst aspect ratio keeps improving.
  let x = 0, y = 0, w = W, hh = H, rest = list.map(i => ({ i, a: i.size / total * W * H }));
  const worst = (row, side) => { const s = row.reduce((a, r) => a + r.a, 0); return Math.max(...row.map(r => Math.max(side * side * r.a / (s * s), s * s / (side * side * r.a)))); };
  while (rest.length) {
    const side = Math.min(w, hh); let n = 1;
    while (n < rest.length && worst(rest.slice(0, n + 1), side) <= worst(rest.slice(0, n), side)) n++;
    const row = rest.splice(0, n), s = row.reduce((a, r) => a + r.a, 0), thick = s / side; let off = 0;
    for (const r of row) {
      const len = r.a / thick, [rx, ry, rw, rh] = w >= hh ? [x, y + off, thick, len] : [x + off, y, len, thick]; off += len;
      box.append(h('button', { style: `left:${rx / W * 100}%;top:${ry / H * 100}%;width:calc(${rw / W * 100}% - 2px);height:calc(${rh / H * 100}% - 2px)${r.i.dir ? '' : ';background:var(--rest)'}`,
        'aria-label': `${r.i.name}, ${size(r.i.size)}`, tip: `${r.i.name}\n${size(r.i.size)}${r.i.dir ? '\nClick to open' : ''}`, onclick: () => r.i.dir && onopen(r.i.path) },
        rw > 70 && rh > 24 && h('span', {}, r.i.name), rw > 70 && rh > 46 && h('span', { class: 'muted' }, size(r.i.size))));
    }
    if (w >= hh) { x += thick; w -= thick; } else { y += thick; hh -= thick; }
  }
  return box;
}

// Parts of one whole as a ring, with the headline number in the middle.
function ring(parts, big, small) {
  const total = parts.reduce((a, p) => a + p[1], 0), R = 78, C = 2 * Math.PI * R, gap = 2; let at = 0;
  return h('div', { class: 'ring' }, h('svg', { viewBox: '0 0 200 200', role: 'img', 'aria-label': `${big} ${small}` },
    h('g', { transform: 'rotate(-90 100 100)' }, parts.filter(p => p[1] / total > .002).map(p => { const len = p[1] / total * C, c = h('circle', { cx: 100, cy: 100, r: R, fill: 'none', stroke: p[2], 'stroke-width': 20, 'stroke-dasharray': `${Math.max(.5, len - gap)} ${C}`, 'stroke-dashoffset': -at, tip: `${p[0]}\n${size(p[1])}` }); at += len; return c; }))),
    h('div', { class: 'mid' }, h('b', {}, big), h('span', { class: 'muted' }, small)));
}

// ---- Photos ----
const picture = (path, px) => call('thumbnail', { path, size: px }).then(b => URL.createObjectURL(new Blob([b], { type: 'image/png' })));
const lazy = new IntersectionObserver(es => es.forEach(e => {
  if (!e.isIntersecting) return; lazy.unobserve(e.target);
  picture(e.target.dataset.photo, 360).then(u => { const i = h('img', { src: u, alt: '' }); i.onload = () => URL.revokeObjectURL(u); e.target.replaceChildren(i); }).catch(() => e.target.replaceChildren('No preview'));
}), { rootMargin: '300px' });
async function preview(f) {
  const d = $('dialog'), spot = h('div', { class: 'full' }, h('i', { class: 'spin' }));
  d.oncancel = null; d.replaceChildren(spot, h('p', { class: 'muted', style: 'overflow-wrap:anywhere' }, `${short(f.path)} · ${size(f.size)} · ${date(f.modified)}`), h('div', { class: 'row' }, h('span', { class: 'grow' }), reveal(f.path), h('button', { autofocus: true, onclick: () => d.close() }, 'Close')));
  d.showModal();
  try { const u = await picture(f.path, 1400), i = h('img', { src: u, alt: f.path }); i.onload = () => URL.revokeObjectURL(u); spot.replaceChildren(i); } catch { spot.replaceChildren('No preview'); }
}
function photoGroup(g) {
  const big = Math.max(...g.files.map(f => f.size));
  return card(h('div', { class: 'photos' }, g.files.map(f => { const t = h('button', { class: 'thumb', 'data-photo': f.path, 'aria-label': 'Preview ' + f.path, onclick: () => preview(f) }, h('i', { class: 'spin' })); lazy.observe(t);
    return h('figure', { 'data-ql': f.path }, t, h('figcaption', {}, h('label', {}, box(f.path, f.size), h('span', { class: 'ell', tip: f.path }, f.path.split('/').pop())), h('div', { class: 'muted' }, `${size(f.size)} · ${date(f.modified)}`), f.size === big && h('span', { class: 'tag' }, 'Largest file'))); })));
}

// ---- Pages ----
let range = 30, measure = 'both', compare = null, typeKind = 'Videos';
const dayOf = ts => new Date(ts * 1000).toLocaleDateString('sv');
// From a day on the chart to What changed: the last scan that day against the last one before it.
function pickDay(day) {
  const ss = OV.snapshots, b = ss.filter(s => dayOf(s.ts) === day).at(-1), a = ss.filter(s => dayOf(s.ts) < day).at(-1);
  if (!b) return toast(`No scan was made on ${day}, so there’s nothing to show for that day.`);
  if (!a) return toast('That’s the first scan, so there’s nothing to compare it with.');
  compare = [a.id, b.id]; open('What changed');
}
const MEASURES = { both: ['Used and free', [USED, FREE], true], used: ['Used only', [USED]], free: ['Free only', [FREE]] };
const pages = {
  async Overview() {
    const o = OV, used = o.total - o.free, snap = o.snapshots.at(-1);
    if (!snap) return h('div', { class: 'welcome' }, ring([['Used', used, 'var(--s1)'], ['Free', o.free, 'var(--track)']], size(o.free), 'free'),
      h('h1', {}, 'Welcome to Diskly'), h('p', { class: 'muted' }, 'See what fills your SSD, day by day, and clean up with confidence.'),
      h('div', { class: 'points' }, [['What changed', 'Know what grew', 'Diskly keeps a daily history, so you can compare any two days.'], ['Cleaner', 'Clean safely', 'Each item says what it is. Files go to the Trash first.'], ['SSD health', 'Watch your drive', 'Wear, temperature and data written each day.']].map(([i, t, d]) => h('div', { class: 'card' }, icon(i, 24), h('h2', {}, t), h('p', { class: 'muted' }, d)))),
      h('button', { class: 'primary big', onclick: scan, disabled: scanning }, scanning ? 'Scanning…' : 'Scan my SSD'),
      h('p', { class: 'muted' }, 'macOS may ask for access to your Desktop, Documents and Downloads. Nothing leaves your Mac.'));
    const known = snap.cats.reduce((a, b) => a + b, 0), parts = snap.cats.map((v, i) => [o.cat_names[i], v, `var(--s${i + 1})`]);
    parts.push(['macOS and not readable', Math.max(0, used - known), 'var(--rest)']);
    const out = [h('div', { class: 'row' }, h('h1', { class: 'grow' }, 'Overview'), h('button', { onclick: () => call('print_page').catch(e => toast(String(e))) }, 'Print or save as PDF…')), h('p', { class: 'muted' }, `Last scan ${time(snap.ts)}`)];
    out.push(h('div', { class: 'card hero' }, ring([...parts, ['Free', o.free, 'var(--track)']], size(o.free), `free of ${size(o.total)}`),
      h('div', { class: 'keys' }, h('h2', {}, `${size(used)} used`), parts.map(p => h('div', {}, h('i', { class: 'key', style: 'background:' + p[2] }), p[0], h('span', { class: 'num' }, size(p[1])))))));
    const clean = h('button', { class: 'card tile action', onclick: () => go('Cleaner') }, h('small', {}, 'Safe to clean'), h('b', {}, '…'), h('small', {}, 'Open Cleaner ›'));
    if (o.scanned) call('cleanable').then(r => clean.querySelector('b').textContent = size(r.items.filter(i => i.safety === 'safe' && !ELSEWHERE.includes(i.group)).reduce((a, i) => a + i.size, 0))).catch(() => {}); else clean.querySelector('b').textContent = '–';
    out.push(h('div', { class: 'tiles' }, clean,
      h('button', { class: 'card tile action', onclick: () => go('What changed') }, h('small', {}, 'Since yesterday'), h('b', { class: 'num' }, o.today == null ? '–' : delta(o.today)), h('small', {}, o.days.length < 2 ? 'From today’s first reading ›' : 'See what changed ›')),
      tile('Purgeable', o.purgeable == null ? '–' : size(o.purgeable), 'macOS frees this by itself when needed. Finder counts it as free.'),
      tile('Full in about', o.forecast ? (o.forecast > 730 ? Math.round(o.forecast / 365) + ' years' : Math.round(o.forecast) + ' days') : '–', o.forecast ? 'If growth continues as it has' : o.days.length < 3 ? 'Needs three days of history' : 'Usage isn’t growing')));
    if (o.days.length) {
      const days = o.days.filter(d => Date.now() - Date.parse(d.day) < (range + 1) * 864e5);
      out.push(card(h('div', { class: 'row' }, h('h2', { class: 'grow' }, 'Used and free space per day'), h('select', { 'aria-label': 'Show', onchange: e => { measure = e.target.value; go(page); } }, Object.entries(MEASURES).map(([k, m]) => h('option', { value: k, selected: k === measure }, m[0]))), h('select', { 'aria-label': 'Period', onchange: e => { range = +e.target.value; go(page); } },
        [[7, 'Week'], [30, 'Month'], [365, 'Year']].map(([n, t]) => h('option', { value: n, selected: n === range }, t)))), lineChart(days.length ? days : o.days.slice(-1), o.total, MEASURES[measure][0] + ' space per day', MEASURES[measure][1], MEASURES[measure][2], pickDay),
        o.days.length === 1 && h('p', { class: 'muted' }, 'History starts today. The line grows as days are recorded.'),
        h('div', { class: 'row', style: 'margin-top:8px' }, h('span', { class: 'grow' }), exportButton('Diskly daily space', () => [['Day', 'Used (bytes)', 'Free (bytes)'], ...o.days.map(d => [d.day, d.used, d.free])])),
        h('details', {}, h('summary', {}, 'Show as table'), table(['Day', '#Used', '#Free'], days.slice().reverse().map(d => h('tr', {}, h('td', {}, d.day), h('td', { class: 'num' }, size(d.used)), h('td', { class: 'num' }, size(d.free))))))));
    }
    if (o.top.length) out.push(card(h('h2', {}, 'Biggest folders'), table(['Folder', '', '#Size', ''], o.top.map(t => h('tr', {}, h('td', { class: 'path' }, h('button', { class: 'link ell', style: 'max-width:100%', tip: t.path, onclick: () => { where = t.path; go('Explorer'); } }, short(t.path))),
      h('td', {}, h('div', { class: 'meter' }, h('i', { style: `width:${t.size / o.top[0].size * 100}%` }))), h('td', { class: 'num' }, size(t.size)), h('td', {}, reveal(t.path)))))));
    return out;
  },

  async 'What changed'() {
    const s = OV.snapshots, out = [...head('What changed', 'Compare two scans to see which folders grew or shrank.')];
    if (s.length < 2) return [...out, empty('What changed', 'One more scan to go', 'Diskly compares two scans. It scans once a day while it’s open, or you can scan again now.', scanButton())];
    const opts = sel => s.map(x => h('option', { value: x.id, selected: x.id === sel }, time(x.ts)));
    const [fa, fb] = compare || [s.at(-2).id, s.at(-1).id]; compare = null;
    const a = h('select', { 'aria-label': 'From' }, opts(fa)), b = h('select', { 'aria-label': 'To' }, opts(fb)), list = h('div');
    const draw = async () => {
      const [x, y] = [s.find(q => q.id == a.value), s.find(q => q.id == b.value)], ch = await call('changes', { a: x.id, b: y.id }), max = Math.max(...ch.map(c => Math.abs(c.delta)), 1);
      list.replaceChildren(h('p', {}, `Whole disk: ${delta(y.used - x.used)}`), x.full_access !== y.full_access ? h('p', {}, '! Full Disk Access was switched between these scans, so some changes are only folders that became readable.') : '',
        ch.length ? table(['Folder', '', '#Change', '#Now', ''], ch.map(c => h('tr', {}, pathCell(c.path, c.before == null ? 'New, or was under 5 MB' : c.after == null ? 'Gone, or now under 5 MB' : null),
          h('td', {}, h('i', { class: 'key', style: `width:${Math.max(3, 110 * Math.abs(c.delta) / max)}px;background:var(--${c.delta > 0 ? 'grow' : 'shrink'})` })), h('td', { class: 'num' }, delta(c.delta)), h('td', { class: 'num' }, c.after == null ? '–' : size(c.after)), h('td', {}, reveal(c.path))))) : h('p', { class: 'muted' }, 'No folder changed by more than 1 MB.'));
    };
    a.onchange = b.onchange = () => draw().catch(e => toast(String(e))); await draw();
    return [...out, h('div', { class: 'row' }, 'From', a, 'to', b), card(list)];
  },

  async Explorer() {
    where ||= HOME;
    const f = await call('folder', { path: where }), into = p => { where = p; go('Explorer'); };
    const drive = (OV.drive_scans || []).find(d => where === d || where.startsWith(d + '/')), root = drive || '/';
    const parts = where.slice(root.length).split('/').filter(Boolean), crumbs = [h('button', { class: 'link', onclick: () => into(root) }, drive ? drive.split('/').pop() : 'SSD')];
    parts.forEach((p, i) => crumbs.push('›', h('button', { class: 'link', onclick: () => into(root.replace(/\/$/, '') + '/' + parts.slice(0, i + 1).join('/')) }, p)));
    const drives = (OV.drive_scans || []).length ? h('select', { 'aria-label': 'Drive', onchange: e => into(e.target.value) }, h('option', { value: HOME, selected: !drive }, 'This Mac'), OV.drive_scans.map(d => h('option', { value: d, selected: d === drive }, d.split('/').pop()))) : null;
    return [h('div', { class: 'row' }, h('h1', { class: 'grow' }, 'Explorer'), drives, exportButton('Diskly folder', () => [['Name', 'Path', 'Folder', 'Size (bytes)'], ...f.items.map(i => [i.name, i.path, i.dir ? 'yes' : 'no', i.size])])), h('p', { class: 'muted' }, `${size(f.size)} in ${count(f.files)} files`), h('div', { class: 'row', style: 'gap:2px' }, crumbs), card(treemap(f.items, into)),
      card(grid(f.items, [colBox(), { t: 'Name', v: i => i.name, cell: i => h('td', { class: 'path' }, i.dir ? h('button', { class: 'link ell', style: 'max-width:100%', onclick: () => into(i.path) }, i.name) : h('div', { class: 'ell', tip: i.path }, i.name)) },
        { cell: i => h('td', {}, h('div', { class: 'meter' }, h('i', { style: `width:${f.size ? Math.min(100, i.size / f.size * 100) : 0}%` }))) }, colSize, colShow], { search: 'Search this folder', text: i => i.name, empty: 'Empty, or not readable without Full Disk Access.' }))];
  },

  async Cleaner() {
    const r = await call('cleanable'), groups = {};
    r.items = r.items.filter(i => !ELSEWHERE.includes(i.group));
    r.items.forEach(i => (groups[i.group] ||= []).push(i));
    const sum = l => l.reduce((a, i) => a + i.size, 0), safe = r.items.filter(i => i.safety === 'safe');
    const out = [...head('Cleaner', 'Caches, logs and leftovers. Items go to the Trash, so you can undo.'),
      h('div', { class: 'tiles' }, tile('Safe to clean', size(sum(safe)), `${count(safe.length)} items`), tile('Worth a review', size(sum(r.items.filter(i => i.safety === 'review')))),
        h('div', { class: 'card tile' }, h('small', {}, 'Trash'), h('b', {}, r.trash == null ? '–' : size(r.trash)), r.trash == null ? h('small', {}, 'Needs Full Disk Access') : h('button', { class: 'danger', disabled: !r.trash, onclick: async () => {
          if (!await ask('Empty the Trash?', h('p', {}, `This erases everything in your Trash (${size(r.trash)}), including items you put there yourself. It can’t be undone.`), 'Empty Trash', true)) return;
          try { const x = await call('empty_trash'); toast(`Freed ${size(x.freed)}.` + (x.failed ? ` ${x.failed} items couldn’t be erased.` : '')); go(page); } catch (e) { toast(String(e)); } } }, 'Empty…'))),
      h('div', { class: 'row' }, h('button', { class: 'primary big', disabled: !safe.length, onclick: () => { picked.clear(); safe.forEach(i => picked.set(i.path, i.size)); document.querySelectorAll('input[data-path]').forEach(i => i.checked = picked.has(i.dataset.path)); drawBar(); trashPicked(); } }, `Clean ${size(sum(safe))} of safe items…`), h('span', { class: 'muted' }, 'You’ll see the full list before anything moves.'))];
    const parts = Object.entries(groups).sort((a, b) => sum(b[1]) - sum(a[1])).map(([g, l], n) => {
      const list = grid(l, [colBox(i => i.safety === 'keep'), { t: 'Item', v: i => i.name, cell: i => h('td', { class: 'path' }, h('div', { class: 'ell', tip: i.path }, i.name), h('div', { class: 'muted' }, i.note)) },
        { t: 'Safety', v: i => i.safety === 'safe' ? 0 : i.safety === 'review' ? 1 : 2, cell: i => h('td', {}, h('span', { class: 'tag' }, TAGS[i.safety])) }, colSize, colShow], { text: i => i.name + ' ' + i.path });
      const d = h('details', { open: n < 2 }, h('summary', {}, g + ' ', h('span', { class: 'num' }, size(sum(l)))), list), c = card(d);
      return { c, filter: q => { c.hidden = !list.filter(q); if (q && !c.hidden) d.open = true; } };
    });
    out.push(h('input', { type: 'search', class: 'search', style: 'margin-top:14px', placeholder: 'Search caches, logs and installers', 'aria-label': 'Search', oninput: e => parts.forEach(p => p.filter(e.target.value.trim())) }), parts.map(p => p.c));
    const tools = card(h('h2', {}, 'System and developer tools'), h('p', { class: 'muted' }, 'Checking…'));
    call('tools').then(ts => tools.replaceChildren(h('h2', {}, 'System and developer tools'), h('p', { class: 'muted' }, 'Build folders in your projects are on the Old projects page. These tools don’t use the Trash and can’t be undone.'), table(['Tool', ''], ts.map(t => h('tr', {}, h('td', {}, t.name, h('div', { class: 'muted' }, t.detail), h('div', { class: 'muted' }, t.note)),
      h('td', { class: 'num' }, h('button', { class: 'danger', disabled: !t.ready, onclick: async () => { if (await ask(`${t.name}: delete?`, h('p', {}, t.note), 'Delete', true)) { try { toast(await call('run_tool', { id: t.id })); go(page); } catch (e) { toast(String(e)); } } } }, 'Delete…'))))))).catch(e => toast(String(e)));
    const volumes = h('div');
    call('docker_volumes').then(v => v.length && volumes.replaceChildren(card(h('h2', {}, 'Docker volumes'), h('p', { class: 'muted' }, 'Only shown here, because volumes often hold databases. Remove one with “docker volume rm” once you’re sure.'),
      table(['Volume', 'In use', '#Size'], v.map(x => h('tr', {}, h('td', { class: 'path' }, h('div', { class: 'ell', tip: x.name }, x.name)), h('td', {}, x.used ? 'Yes' : 'No'), h('td', { class: 'num' }, x.size))))))).catch(() => {});
    const images = h('div'), drawImages = () => call('docker_images').then(v => images.replaceChildren(v.length ? card(h('h2', {}, 'Docker images'), h('p', { class: 'muted' }, 'Remove images one by one. Docker refuses to remove an image a container uses, and an image you built yourself has to be built again.'),
      table(['Image', 'Created', '#Size', ''], v.map(x => h('tr', {}, h('td', { class: 'path' }, h('div', { class: 'ell', tip: x.id }, x.name), x.used && h('div', { class: 'muted' }, 'Used by a container')), h('td', {}, x.created), h('td', { class: 'num' }, x.size),
        h('td', { class: 'num' }, h('button', { class: 'danger', disabled: x.used, onclick: async () => { if (!await ask(`Delete ${x.name}?`, h('p', {}, 'Docker deletes it for good. It can be downloaded or built again.'), 'Delete', true)) return; try { toast(await call('remove_image', { id: x.id, name: x.name })); drawImages(); } catch (e) { toast(String(e)); } } }, 'Delete…')))))) : '')).catch(() => {});
    drawImages();
    return [...out, tools, volumes, images];
  },

  async 'Old projects'() {
    const l = await call('projects'), list = h('div'), sum = r => r.reduce((a, p) => a + p.size, 0);
    const idle = h('select', { 'aria-label': 'Last changed' }, [[0, 'Any project'], [30, 'Not changed for a month'], [90, 'Not changed for 3 months'], [180, 'Not changed for 6 months'], [365, 'Not changed for a year']].map(([v, t]) => h('option', { value: v, selected: v === 90 }, t)));
    let rows = [];
    const draw = () => { const cut = Date.now() / 1000 - idle.value * 86400; rows = l.filter(p => +idle.value === 0 || p.touched < cut);
      list.replaceChildren(h('p', {}, rows.length ? `${size(sum(rows))} in ${count(rows.length)} build ${rows.length === 1 ? 'folder' : 'folders'}, in ${count(new Set(rows.map(r => r.project)).size)} ${new Set(rows.map(r => r.project)).size === 1 ? 'project' : 'projects'}` : ''),
        card(grid(rows, [colBox(p => !!p.blocked), { t: 'Project', v: p => p.project, cell: p => pathCell(p.project, p.blocked ? p.kind + ' · can’t be removed here' : p.kind) }, { t: 'Last changed', num: true, v: p => p.touched, cell: p => h('td', { class: 'num' }, p.touched ? date(p.touched) : '–') }, colSize, colShow],
          { search: 'Search projects', text: p => short(p.path) + ' ' + p.kind, sort: [3, -1], empty: l.length ? 'No project matches. Try a shorter time.' : 'No build folders of 1 MB or more in your projects.' }))); };
    idle.onchange = draw; draw();
    return [...head('Old projects', 'Build folders and installed packages inside your projects, such as node_modules. Building or installing again recreates them.'),
      h('div', { class: 'row' }, idle, h('button', { onclick: () => { rows.filter(p => !p.blocked).forEach(p => picked.set(p.path, p.size)); document.querySelectorAll('input[data-path]').forEach(i => i.checked = picked.has(i.dataset.path)); drawBar(); } }, 'Select all shown')), list, await devTools()];
  },

  async 'Cloud drives'() {
    const r = await call('icloud'), total = r.files.reduce((a, f) => a + f.size, 0);
    const out = [...head('Cloud drives', 'Files in iCloud Drive, Dropbox, Google Drive or OneDrive that are safely in the cloud but also take space on this Mac. Removing the download keeps them in the cloud, ready to open.')];
    if (!r.full_access) out.push(h('p', { class: 'muted' }, 'Only Desktop and Documents are checked. Turn on Full Disk Access to include iCloud Drive and other cloud drives.'));
    if (!r.files.length) return [...out, empty('Cloud drives', 'Nothing to free up', 'No downloaded cloud files of 1 MB or more were found, or no cloud drive is set up on this Mac.')];
    return [...out, h('div', { class: 'tiles' }, tile('Downloaded from the cloud', size(total), `${count(r.files.length)} files of 1 MB or more`)),
      card(grid(r.files, [colBox(), { t: 'File', v: f => f.path, cell: f => pathCell(f.path, provider(f.path)) }, { t: 'Service', v: f => provider(f.path), cell: f => h('td', {}, provider(f.path)) }, { t: 'Last used', num: true, v: f => f.used, cell: f => h('td', { class: 'num' }, date(f.used)) }, colSize, colShow], { search: 'Search files', text: f => short(f.path), sort: [3, -1] }))];
  },

  async 'Backups & mail'() {
    const r = await call('cleanable'), of = g => r.items.filter(i => i.group === g);
    const list = l => grid(l, [colBox(i => i.safety === 'keep'), { t: 'Item', v: i => i.name, cell: i => h('td', { class: 'path' }, h('div', { class: 'ell', tip: i.path }, i.name), h('div', { class: 'muted' }, i.note)) },
      { t: 'Safety', v: i => i.safety, cell: i => h('td', {}, h('span', { class: 'tag' }, TAGS[i.safety])) }, colSize, colShow], { empty: 'Nothing of 500 KB or more.' });
    return [...head('Backups & mail', 'iPhone and iPad backups, iOS update files, and attachments kept by Mail and Messages.'),
      !OV.full_access && h('p', { class: 'muted' }, 'macOS hides these folders until Diskly has Full Disk Access, so this page may look empty.'),
      card(h('h2', {}, 'iPhone and iPad'), list(of('iPhone and iPad')), h('p', { class: 'muted', style: 'margin-top:8px' }, 'To make a new backup first, connect the device and open it in Finder.')),
      card(h('h2', {}, 'Mail and Messages'), list(of('Mail and Messages')))];
  },

  async Drives() {
    const r = await call('drives'), out = [...head('Drives', 'External drives connected to this Mac, with their space over time. Diskly records it while the drive is connected.')];
    if (!r.connected.length) out.push(empty('Drives', 'No external drives', 'Connect a USB or Thunderbolt drive to see its space and history here.'));
    for (const { drive: d, days, scanned } of r.connected) {
      const used = d.total - d.free;
      out.push(card(h('div', { class: 'row' }, h('h2', { class: 'grow', style: 'margin:0' }, d.name, ' ', h('span', { class: 'tag' }, d.bus || 'External'), !d.writable && h('span', { class: 'tag' }, 'Read only')),
          scanned && h('button', { onclick: () => { where = d.path; open('Explorer'); } }, 'Explore'), h('button', { class: scanned ? '' : 'primary', disabled: scanning, onclick: () => { call('scan_drive', { path: d.path }).catch(e => toast(String(e))); setTimeout(watch, 50); } }, scanned ? 'Scan again' : 'Scan'), reveal(d.path)),
        h('div', { class: 'meter', style: 'margin:12px 0 6px', role: 'img', 'aria-label': `${Math.round(used / d.total * 100)}% used` }, h('i', { style: `width:${used / d.total * 100}%` })),
        h('p', { class: 'muted' }, `${size(d.free)} free of ${size(d.total)}`), days.length ? lineChart(days, d.total, d.name + ': used and free space per day', [USED, FREE], true) : null,
        days.length === 1 && h('p', { class: 'muted' }, 'History starts today.')));
    }
    if (r.known.length) out.push(card(h('h2', {}, 'Seen before'), table(['Drive', '#Last seen', '#Used', '#Size'], r.known.map(k => h('tr', {}, h('td', {}, k.name), h('td', { class: 'num' }, time(k.ts)), h('td', { class: 'num' }, size(k.used)), h('td', { class: 'num' }, size(k.total)))))));
    out.push(h('p', { class: 'muted' }, 'To move large files to a drive, select them in Large & old files or Explorer and choose Move to drive. Diskly checks the copy before it removes anything.'));
    return out;
  },

  async Rules() {
    const s = await call('get_settings'), list = h('div'), form = h('div');
    let rules = s.rules.slice();
    const KINDS = { screenshots: 'Screenshots and screen recordings', installers: 'Installers (.dmg, .pkg)', archives: 'Archives (.zip and others)', any: 'Anything' };
    const DAYS = [7, 14, 30, 60, 90, 180, 365];
    const say = r => `${KINDS[r.kind]} in ${short(r.folder)}, after ${r.days} days`;
    const save = async () => { await call('save_settings', { settings: { ...s, rules }, login: s.login }); s.rules = rules; };
    const preview = async (r, into) => { into.replaceChildren(h('div', { class: 'row' }, h('i', { class: 'spin' }), 'Looking…'));
      const m = await call('rule_preview', { rule: r }); into.replaceChildren(h('p', {}, m.length ? `Right now this matches ${count(m.length)} ${m.length === 1 ? 'item' : 'items'}, ${size(m.reduce((a, i) => a + i.size, 0))}:` : 'Right now nothing matches.'),
        m.length ? grid(m, [{ t: 'Item', v: i => i.name, cell: i => pathCell(i.path, i.note) }, colSize, colShow], {}) : ''); return m; };
    const drawList = () => list.replaceChildren(...[rules.length ? rules.map((r, n) => { const out = h('div');
      return card(h('div', { class: 'row' }, h('label', { class: 'set grow' }, h('input', { type: 'checkbox', checked: r.on, onchange: async e => { r.on = e.target.checked; try { await save(); toast(r.on ? 'Rule turned on.' : 'Rule paused.'); } catch (x) { toast(String(x)); } } }), say(r)),
        h('button', { onclick: () => preview(r, out).catch(e => toast(String(e))) }, 'Preview'),
        h('button', { onclick: async () => { const m = await preview(r, out); if (!m.length || !await ask('Run this rule now?', h('p', {}, `${count(m.length)} items (${size(m.reduce((a, i) => a + i.size, 0))}) go to the Trash.`), 'Move to Trash')) return; try { const x = await call('run_rule', { rule: r }); toast(`Moved ${count(x.moved)} items (${size(x.size)}) to the Trash.`); go(page); } catch (e) { toast(String(e)); } } }, 'Run now'),
        h('button', { class: 'danger', onclick: async () => { rules = rules.filter((_, k) => k !== n); try { await save(); drawList(); } catch (e) { toast(String(e)); } } }, 'Delete')), out); })
      : empty('Rules', 'No rules yet', 'A rule moves old files from a folder to the Trash once a day. Start with a suggestion below, or make your own.')].flat());
    const edit = (r) => {
      const folder = h('span', { class: 'ell', style: 'max-width:340px' }, short(r.folder)), out = h('div');
      const kind = h('select', { 'aria-label': 'What', onchange: e => r.kind = e.target.value }, Object.entries(KINDS).map(([k, t]) => h('option', { value: k, selected: k === r.kind }, t)));
      const days = h('select', { 'aria-label': 'After', onchange: e => r.days = +e.target.value }, DAYS.map(d => h('option', { value: d, selected: d === r.days }, `${d} days`)));
      form.replaceChildren(card(h('h2', {}, 'New rule'), h('div', { class: 'row' }, 'Move', kind, 'in', folder, h('button', { onclick: async () => { const p = await call('pick_watch'); if (p) { r.folder = p; folder.textContent = short(p); } } }, 'Choose folder…'), 'to the Trash when unchanged for', days),
        h('p', { class: 'muted', style: 'margin-top:10px' }, 'Only items directly in the folder are checked, never protected folders. Rules run once a day, and every item is listed in Cleanup history so you can put it back.'),
        h('div', { class: 'row' }, h('button', { onclick: () => preview(r, out).catch(e => toast(String(e))) }, 'Preview'), h('button', { class: 'primary', onclick: async () => { rules.push({ ...r, on: true }); try { await save(); form.replaceChildren(); drawList(); toast('Rule added. It runs once a day.'); } catch (e) { rules.pop(); toast(String(e)); } } }, 'Add rule'), h('button', { onclick: () => form.replaceChildren() }, 'Cancel')), out));
      preview(r, out).catch(() => {});
    };
    drawList();
    const idea = (t, folder, kind, days) => h('button', { onclick: () => edit({ folder: HOME + '/' + folder, kind, days, on: true }) }, t);
    return [...head('Rules', 'Clean up folders by themselves, such as old screenshots on the Desktop or old downloads.'), list,
      h('div', { class: 'row', style: 'margin:6px 0 4px' }, h('b', {}, 'Suggestions:'), idea('Desktop screenshots, 30 days', 'Desktop', 'screenshots', 30), idea('Installers in Downloads, 14 days', 'Downloads', 'installers', 14), idea('Downloads, 90 days', 'Downloads', 'any', 90), h('button', { class: 'primary', onclick: () => edit({ folder: HOME + '/Downloads', kind: 'any', days: 60, on: true }) }, 'New rule…')), form];
  },

  async 'By type'() {
    const kinds = ['Videos', 'Archives', 'Disk images', 'Installers', 'Photos', 'Audio', 'Documents'], l = await call('files_of_type', { kind: typeKind });
    const pick = h('select', { 'aria-label': 'Type', onchange: e => { typeKind = e.target.value; go(page); } }, kinds.map(k => h('option', { value: k, selected: k === typeKind }, k)));
    return [h('div', { class: 'row' }, h('h1', { class: 'grow' }, 'By type'), exportButton('Diskly ' + typeKind.toLowerCase(), () => [['Path', 'Size (bytes)', 'Last used', 'Modified'], ...l.map(f => [f.path, f.size, iso(f.used), iso(f.modified)])])),
      h('p', { class: 'muted' }, 'Files of 1 MB or more of one kind, wherever they are. Press Space on a row to preview it.'), h('div', { class: 'row' }, pick, h('b', {}, `${size(l.reduce((a, f) => a + f.size, 0))} in ${count(l.length)} files`)),
      card(grid(l, [colBox(f => !!f.blocked), { t: 'File', v: f => f.path, cell: f => pathCell(f.path, f.blocked ? 'Can’t be removed here' : f.kind === 'managed' ? 'Belongs to an app or tool' : null) }, { t: 'Last used', num: true, v: f => f.used, cell: f => h('td', { class: 'num' }, date(f.used)) }, colSize, colShow],
        { search: 'Search by name or folder', text: f => short(f.path), sort: [3, -1], empty: `No ${typeKind.toLowerCase()} of 1 MB or more.` }))];
  },

  async 'Cache growth'() {
    const l = await call('cache_growth'), chart = h('div'), list = card();
    const period = h('select', { 'aria-label': 'Period' }, [[7, 'Past week'], [30, 'Past month'], [90, 'Past 90 days']].map(([v, t]) => h('option', { value: v, selected: v === 30 }, t)));
    const draw = () => {
      const from = Date.now() / 1000 - period.value * 86400, rows = l.map(c => { const p = c.points.filter(x => x[0] >= from); return { ...c, p, grew: p.length > 1 ? p.at(-1)[1] - p[0][1] : 0 }; });
      const show = c => { const days = new Map(c.p.map(([t, s]) => [new Date(t * 1000).toLocaleDateString('sv'), s])); chart.replaceChildren(card(h('h2', {}, c.name), lineChart([...days].map(([day, used]) => ({ day, used })), 0, 'Size per day'))); };
      chart.replaceChildren(); const top = rows.filter(c => c.p.length > 1).sort((a, b) => b.grew - a.grew)[0]; if (top && top.grew > 0) show(top);
      list.replaceChildren(grid(rows, [{ t: 'Cache', v: c => c.name, cell: c => h('td', { class: 'path' }, h('button', { class: 'link ell', style: 'max-width:100%', tip: c.path, disabled: !c.p.length, onclick: () => { show(c); document.querySelector('main').scrollTop = 0; } }, c.name), h('div', { class: 'muted' }, c.group)) },
        { t: 'Trend', cell: c => h('td', {}, spark(c.p)) }, { t: 'Change', num: true, v: c => c.grew, cell: c => h('td', { class: 'num' }, c.p.length < 2 ? '–' : c.grew ? delta(c.grew) : 'No change') }, { ...colSize, t: 'Now' }, colShow], { search: 'Search caches', text: c => c.name + ' ' + c.path, sort: [2, -1], empty: 'No caches of 500 KB or more.' }));
    };
    period.onchange = draw; draw();
    return [...head('Cache growth', 'Which caches grow back, and how fast. A size is recorded at every scan.'), period, chart, list];
  },

  async 'Large & old files'() {
    const mb = h('select', { 'aria-label': 'Size' }, [[1, '1 MB'], [50, '50 MB'], [100, '100 MB'], [500, '500 MB'], [1000, '1 GB']].map(([v, t]) => h('option', { value: v, selected: v === 100 }, 'Over ' + t)));
    const idle = h('select', { 'aria-label': 'Last used' }, [[0, 'Any age'], [30, 'Not used for a month'], [180, 'Not used for 6 months'], [365, 'Not used for a year']].map(([v, t]) => h('option', { value: v }, t))), list = card();
    let last = [];
    const draw = async () => { const l = last = await call('large_files', { minMb: +mb.value, idleDays: +idle.value });
      list.replaceChildren(grid(l, [colBox(f => !!f.blocked), { t: 'File', v: f => f.path, cell: f => pathCell(f.path, f.blocked ? 'Can’t be removed here' : f.kind === 'managed' ? 'Belongs to an app or tool. Removing it may break something.' : null) },
        { t: 'Last used', num: true, v: f => f.used, cell: f => h('td', { class: 'num' }, date(f.used)) }, colSize, colShow], { search: 'Search by name or folder', text: f => short(f.path), sort: [3, -1], empty: 'No files match.' }), l.length === 3000 ? h('p', { class: 'muted' }, 'Showing the 3,000 largest.') : ''); };
    mb.onchange = idle.onchange = () => draw().catch(e => toast(String(e))); await draw();
    return [...head('Large & old files', 'Last used is approximate: backups and search can count as a use. Press Space on a row to preview it.'), h('div', { class: 'row' }, mb, idle, h('span', { class: 'grow' }), exportButton('Diskly large files', () => [['Path', 'Size (bytes)', 'Last used', 'Modified'], ...last.map(f => [f.path, f.size, iso(f.used), iso(f.modified)])])), list];
  },

  async Duplicates() {
    const list = h('div'), find = (cmd, similar) => async e => {
      const mine = visit; e.target.disabled = true; list.replaceChildren(card(h('div', { class: 'row' }, h('i', { class: 'spin' }), 'Comparing files. This can take a few minutes.')));
      try { const g = await call(cmd); if (mine !== visit) return;
        if (!g.length) return list.replaceChildren(empty('Duplicates', 'Nothing found', similar ? 'No photos look alike.' : 'No identical files of 1 MB or more.'));
        list.replaceChildren(h('p', {}, g.length ? `${count(g.length)} ${g.length === 1 ? 'group' : 'groups'}, up to ${size(g.reduce((a, x) => a + x.waste, 0))} in extra copies` : 'Nothing found.'), ...g.map(x => similar ? photoGroup(x) : card(table(['', 'Identical files', 'Modified', '#Size', ''], x.files.map((f, n) => h('tr', { 'data-ql': f.path }, h('td', {}, box(f.path, x.private?.[n] ?? f.size)), pathCell(f.path, x.private && x.private[n] < f.size * .9 ? `Shares storage with another copy. Removing it frees about ${size(x.private[n])}.` : null), h('td', { class: 'num' }, date(f.modified)), h('td', { class: 'num' }, size(f.size)), h('td', {}, reveal(f.path))))))));
      } catch (x) { list.replaceChildren(card(String(x))); } finally { e.target.disabled = false; } };
    return [...head('Duplicates', 'Nothing is selected for you, and Diskly won’t remove every copy in a group.'), h('div', { class: 'row' }, h('button', { class: 'primary', onclick: find('duplicates') }, 'Find identical files'), h('button', { onclick: find('similar_photos', true) }, 'Find similar photos')),
      h('p', { class: 'muted', style: 'margin-top:10px' }, 'Files of 1 MB or more, and photos outside your Photos library. Copies made in Finder share storage on APFS, so Diskly shows what removing each one really frees.'), list];
  },

  async Apps() {
    const l = await call('apps');
    const remove = async a => {
      try {
        const left = await call('leftovers', { path: a.path, id: a.id }), chosen = new Map([[a.path, a.size]]); left.filter(i => i.safety === 'safe').forEach(i => chosen.set(i.path, i.size));
        const row = i => h('label', { class: 'set' }, h('input', { type: 'checkbox', checked: chosen.has(i.path), onchange: e => e.target.checked ? chosen.set(i.path, i.size) : chosen.delete(i.path) }), h('span', {}, `${i.name} (${size(i.size)})`, h('div', { class: 'muted' }, i.note)));
        if (!await ask(`Uninstall ${a.name}?`, [h('p', {}, 'The checked items go to the Trash. They can include the app’s settings and data.'), h('div', { style: 'max-height:300px;overflow:auto' }, [{ path: a.path, name: a.name + '.app', size: a.size, note: 'The app itself' }, ...left].map(row))], 'Move to Trash')) return;
        const r = await call('move_to_trash', { paths: [...chosen.keys()] }); toast(`Moved ${r.moved.length} items (${size(r.size)}).` + (r.failed.length ? '\nNot moved: ' + r.failed.join('\n') : '')); go(page);
      } catch (e) { toast(String(e)); }
    };
    return [...head('Apps', 'Remove an app together with the files it left in your Library.'), card(grid(l, [{ cell: a => h('td', { class: 'appicon' }, appIcon(a)) }, { t: 'App', v: a => a.name, cell: a => h('td', {}, h('b', {}, a.name), ' ', h('span', { class: 'muted' }, a.version), h('div', { class: 'muted' }, a.id)) }, colSize,
      { cell: a => h('td', { class: 'num' }, reveal(a.path), h('button', { onclick: () => remove(a) }, 'Uninstall…')) }], { search: 'Search apps', text: a => a.name + ' ' + a.id, empty: 'No removable apps found. Apps that come with macOS aren’t listed.' }))];
  },

  async 'SSD health'() {
    const { health: x, days, written_today } = await call('ssd_health'), w = days.filter(d => d.written != null).slice(-30), v = (n, f) => n == null ? 'Not reported' : f(n);
    const avg = w.length >= 3 && w.reduce((a, d) => a + d.written, 0) / w.length, left = avg && x.wear && x.written ? x.written / x.wear * (100 - x.wear) / avg / 365 : null;
    return [...head('SSD health', 'Reported by the drive through macOS.'), h('div', { class: 'tiles' }, tile('SMART status', x.status === 'Verified' ? '✓ Verified' : x.status || 'Not reported'), tile('Wear', v(x.wear, n => n + '%'), 'Of the rated lifetime used'), tile('Temperature', v(x.celsius, n => n + ' °C')),
      tile('Written today', v(written_today, size), days.length < 2 ? 'Since Diskly’s first reading' : null), tile('Total written', v(x.written, size)), tile('Rated life left', left ? (left > 20 ? 'Over 20 years' : '~' + left.toFixed(1) + ' years') : '–', left ? 'Rough estimate at your current pace' : 'Needs a few days of history')),
      card(h('h2', {}, 'Data written per day'), w.length ? [barChart(w), h('details', {}, h('summary', {}, 'Show as table'), table(['Day', '#Written'], w.slice().reverse().map(d => h('tr', {}, h('td', {}, d.day), h('td', { class: 'num' }, size(d.written))))))] : h('p', { class: 'muted' }, 'The first bar appears tomorrow.')),
      card(table(['Detail', '#Value'], [['Total read', v(x.read, size)], ['Spare capacity', v(x.spare, n => n + '%')], ['Powered on', v(x.hours, n => count(n) + ' hours')], ['Power cycles', v(x.cycles, count)], ['Unsafe shutdowns', v(x.unsafe_shutdowns, count)], ['Media errors', v(x.media_errors, count)]].map(([a, b]) => h('tr', {}, h('td', {}, a), h('td', { class: 'num' }, b)))))];
  },

  async 'Cleanup history'() {
    const l = await call('cleanups');
    const back = async (c, b) => { b.disabled = true; try { await call('put_back', { id: c.id }); toast(`Put back ${short(c.path)}.`); go(page); } catch (e) { b.disabled = false; toast(String(e)); } };
    return [h('div', { class: 'row' }, h('h1', { class: 'grow' }, 'Cleanup history'), exportButton('Diskly cleanup history', () => [['When', 'Item', 'Action', 'Size (bytes)'], ...l.map(c => [iso(c.ts), c.path, c.action, c.size])])), h('p', { class: 'muted' }, 'Everything Diskly has moved or deleted. Items still in the Trash can be put back.'), card(grid(l, [{ t: 'When', v: c => c.ts, num: true, cell: c => h('td', { class: 'num' }, time(c.ts)) }, { t: 'Item', v: c => c.path, cell: c => pathCell(c.path) }, { t: 'Action', v: c => c.action, cell: c => h('td', {}, c.action) }, colSize,
      { cell: c => h('td', {}, c.can_restore && h('button', { onclick: e => back(c, e.target) }, 'Put back')) }], { search: 'Search history', text: c => short(c.path), empty: 'Nothing yet. Items you clean will be listed here.' }))];
  },

  async Settings() {
    const s = await call('get_settings'), on = v => h('input', { type: 'checkbox', checked: v }), login = on(s.login), alerts = on(s.alerts), weekly = on(s.weekly), bar = on(s.menu_bar), erase = on(s.auto_erase), updates = on(s.updates), upd = h('div');
    const autoDays = h('select', { 'aria-label': 'How often' }, [[0, 'Never'], [7, 'Every week'], [30, 'Every month']].map(([v, t]) => h('option', { value: v, selected: v === s.auto_clean_days }, t)));
    const hours = h('select', {}, [[6, 'Every 6 hours'], [12, 'Every 12 hours'], [24, 'Once a day'], [0, 'Only when I ask']].map(([v, t]) => h('option', { value: v, selected: v === s.scan_hours }, t))), gbs = h('input', { type: 'number', min: 1, value: s.alert_gb }), ex = h('div');
    let list = s.exclude.slice(), watches = s.watches.map(w => w.slice());
    const wl = h('div'), drawWatches = () => wl.replaceChildren(watches.length ? table(['Folder', '#Warn above', ''], watches.map((w, n) => h('tr', {}, pathCell(w[0]), h('td', { class: 'num' }, h('input', { type: 'number', min: 1, value: w[1], 'aria-label': 'Size in GB', oninput: e => w[1] = +e.target.value }), ' GB'), h('td', { class: 'num' }, h('button', { onclick: () => { watches.splice(n, 1); drawWatches(); } }, 'Remove'))))) : h('p', { class: 'muted' }, 'No folders yet.'));
    drawWatches();
    const drawList = () => ex.replaceChildren(list.length ? table(['Folder', ''], list.map(p => h('tr', {}, pathCell(p), h('td', { class: 'num' }, h('button', { onclick: () => { list = list.filter(x => x !== p); drawList(); } }, 'Remove'))))) : h('p', { class: 'muted' }, 'No folders yet.'));
    drawList();
    return [...head('Settings', 'History is kept only on this Mac.'), card(h('label', { class: 'set' }, 'Scan', hours), h('label', { class: 'set' }, login, 'Open Diskly at login, in the background'), h('label', { class: 'set' }, bar, h('span', {}, 'Show Diskly in the menu bar', h('div', { class: 'muted' }, 'When hidden, Diskly keeps running. Open it from the Dock.'))), h('label', { class: 'set' }, alerts, 'Alert me when the disk is almost full or grows in a day by more than', gbs, 'GB'), h('label', { class: 'set' }, weekly, 'Send a weekly summary'), h('button', { onclick: async e => { e.target.disabled = true; try { await call('test_notification'); toast('Notification sent.'); } catch (x) { toast(String(x)); } e.target.disabled = false; } }, 'Send a test notification')),
      card(h('h2', {}, 'Automatic cleaning'), h('label', { class: 'set' }, 'Clean safe caches and logs', autoDays), h('label', { class: 'set' }, erase, 'Erase them from the Trash after a week'),
        h('p', { class: 'muted' }, 'Only items marked ✓ Safe in the Cleaner’s cache, browser, developer and log groups, and never those of an app that is open. Each one is listed in Cleanup history and can be put back while it’s in the Trash.')),
      card(h('h2', {}, 'Updates'), h('label', { class: 'set' }, updates, h('span', {}, 'Check for updates once a week', h('div', { class: 'muted' }, 'Diskly asks GitHub for the latest version. Nothing about you or your files is sent.'))),
        h('div', { class: 'row' }, h('button', { onclick: e => checkUpdate(e.target, upd) }, 'Check now'), h('span', { class: 'muted' }, `You have Diskly ${OV.version}.`)), upd),
      card(h('h2', {}, 'Folder alerts'), h('p', { class: 'muted' }, 'Get a notification when a folder grows past a size. Checked after each scan, once a day at most.'), wl,
        h('button', { style: 'margin-top:10px', onclick: async () => { try { const p = await call('pick_watch'); if (p && !watches.some(w => w[0] === p)) { watches.push([p, 10]); drawWatches(); } } catch (e) { toast(String(e)); } } }, 'Add folder…')),
      card(h('h2', {}, 'Never clean these'), h('p', { class: 'muted' }, 'Diskly refuses to remove these folders or anything inside them.'), ex, h('button', { style: 'margin-top:10px', onclick: async () => { try { const p = await call('pick_folder'); if (p && !list.includes(p)) { list.push(p); drawList(); } } catch (e) { toast(String(e)); } } }, 'Add folder…')),
      h('button', { class: 'primary', onclick: async () => {
        if (!(+gbs.value > 0) || watches.some(w => !(w[1] > 0))) return toast('Enter alert sizes above 0 GB.');
        try { await call('save_settings', { settings: { ...s, scan_hours: +hours.value, alert_gb: +gbs.value, alerts: alerts.checked, weekly: weekly.checked, menu_bar: bar.checked, exclude: list, auto_clean_days: +autoDays.value, auto_erase: erase.checked, updates: updates.checked, watches }, login: login.checked }); toast('Settings saved.'); } catch (e) { toast(String(e)); } } }, 'Save'),
      card(h('h2', {}, 'Full Disk Access'), h('p', {}, s.full_access ? '✓ On. Diskly can measure everything in your account.' : 'Off. App containers, Mail, Photos and the Trash aren’t measured.'), h('button', { onclick: () => call('open_privacy') }, 'Open Privacy settings')), card(h('h2', {}, 'Full rescan'), h('p', {}, 'Scans normally read only the folders that changed. Diskly reads everything again once a week, or when you ask.'), h('button', { onclick: () => scan(true) }, 'Rescan everything')),
      card(h('h2', {}, 'Command-line tool'), h('p', {}, 'Use Diskly from Terminal, or from a “Run Shell Script” action in the Shortcuts app. Add --json for output scripts can read.'),
        h('pre', { class: 'code' }, 'diskly status\ndiskly top 10\ndiskly history 30\ndiskly scan'),
        h('button', { onclick: async () => { try { const p = await call('install_cli'); toast(`Installed at ${short(p)}. If Terminal says “command not found”, add ~/.local/bin to your PATH.`); } catch (e) { toast(String(e)); } } }, 'Install command-line tool')),
      card(h('h2', {}, 'Shortcuts'), table(['Key', 'Does'], [['⌘1 – ⌘9', 'Open a page from the sidebar'], ['⌘R', 'Scan now'], ['⌘,', 'Settings'], ['Space', 'Preview the file under the pointer with Quick Look']].map(([k, d]) => h('tr', {}, h('td', { class: 'num' }, k), h('td', {}, d)))), h('button', { style: 'margin-top:10px', onclick: tour }, 'Show the welcome tour')),
      h('p', { class: 'muted' }, 'History file: ' + short(s.data))];
  },
};

const ELSEWHERE = ['iPhone and iPad', 'Mail and Messages'];
async function checkUpdate(btn, out) {
  btn.disabled = true;
  try { const u = await call('check_update'); OV.update = u;
    out.replaceChildren(u ? h('div', { style: 'margin-top:10px' }, h('p', {}, h('b', {}, `Diskly ${u.version} is available.`)), u.notes && h('p', { class: 'muted', style: 'white-space:pre-line' }, u.notes.slice(0, 600)),
      h('div', { class: 'row' }, u.dmg && h('button', { class: 'primary', onclick: async () => { if (!await ask(`Install Diskly ${u.version}?`, h('p', {}, 'Diskly downloads it, checks that it is signed by its developer and approved by Apple, then restarts.'), 'Install and restart')) return; toast('Downloading the update…'); try { await call('install_update'); } catch (e) { toast(String(e)); } } }, 'Install and restart'), h('button', { onclick: () => call('open_release') }, 'Release page')))
      : h('p', { class: 'muted', style: 'margin-top:10px' }, `Diskly ${OV.version} is the latest version.`));
  } catch (e) { out.replaceChildren(h('p', { class: 'muted', style: 'margin-top:10px' }, String(e))); }
  btn.disabled = false;
}
function tour() {
  const d = $('dialog'), steps = [
    ['Overview', 'Welcome to Diskly', 'Diskly measures your SSD every day, so you can see what grew and when, and clean up safely. Your files and history never leave this Mac.'],
    ['Settings', 'Give Diskly Full Disk Access', 'Without it, macOS hides Mail, Messages, Photos, app data and the Trash, so Diskly can’t measure them. Turn Diskly on in Privacy & Security › Full Disk Access, then reopen it.', h('button', { onclick: () => call('open_privacy') }, 'Open Privacy settings')],
    ['Cleaner', 'Safe, Review and Don’t touch', '✓ Safe items are rebuilt by apps when needed. ! Review items need a look first. ✕ Don’t touch items are shown but locked. Removed items go to the Trash, and you can put them back from Cleanup history.'],
    ['Drives', 'Always there, in the menu bar', 'The menu bar shows your free space and a 7-day chart. Press Space on any file to preview it, and ⌘R to scan.'],
  ];
  let i = 0;
  const finish = () => { d.close(); call('finish_tour').catch(() => {}); };
  const draw = () => { const [ic, t, text, extra] = steps[i]; d.replaceChildren(h('div', { class: 'tour' }, icon(ic, 40), h('h2', {}, t), h('p', {}, text), extra || '', h('div', { class: 'dots', 'aria-label': `Step ${i + 1} of ${steps.length}` }, steps.map((_, n) => h('i', { class: n === i && 'on' })))),
    h('div', { class: 'row' }, h('button', { onclick: finish }, 'Skip'), h('span', { class: 'grow' }), i > 0 && h('button', { onclick: () => { i--; draw(); } }, 'Back'), h('button', { class: 'primary', autofocus: true, onclick: () => { if (i < steps.length - 1) { i++; draw(); } else finish(); } }, i < steps.length - 1 ? 'Next' : 'Get started'))); };
  d.oncancel = finish; draw(); if (!d.open) d.showModal();
}

const provider = p => { const m = p.match(/\/Library\/CloudStorage\/([^/-]+)/); return m ? ({ GoogleDrive: 'Google Drive', OneDrive: 'OneDrive', Dropbox: 'Dropbox', Box: 'Box' }[m[1]] || m[1]) : 'iCloud Drive'; };
async function devTools() {
  let l;
  try { l = await call('toolchains'); } catch { return ''; }
  const how = { trash: 'Goes to the Trash.', rustup: 'Uninstalled with rustup. This can’t be undone.', simctl: 'Deleted with Xcode’s simctl. This can’t be undone.' };
  return card(h('h2', {}, 'Developer tools'), h('p', { class: 'muted' }, 'Other versions of Node.js (nvm), Python (pyenv), Rust (rustup) and iOS simulators. The one each tool uses by default is kept.'),
    l.length ? grid(l, [{ t: 'Tool', v: t => t.tool, cell: t => h('td', {}, t.tool) }, { t: 'Version', v: t => t.version, cell: t => h('td', { class: 'path' }, h('div', { class: 'ell', tip: t.path }, t.version), t.in_use && h('span', { class: 'tag' }, 'In use')) }, colSize,
      { cell: t => h('td', { class: 'num' }, h('button', { class: t.how === 'trash' ? '' : 'danger', disabled: t.in_use, onclick: async () => { if (!await ask(`Remove ${t.tool} ${t.version}?`, h('p', {}, `${how[t.how]} ${size(t.size)} is freed${t.how === 'trash' ? ' once the Trash is emptied' : ''}. Projects that need this version will ask you to install it again.`), 'Remove', t.how !== 'trash')) return; try { toast(await call('remove_toolchain', { id: t.id })); go(page); } catch (e) { toast(String(e)); } } }, 'Remove…')) }], { sort: [-1, 1] })
      : h('p', { class: 'muted' }, 'No other versions found.'));
}

const iconCache = new Map();
function appIcon(a) {
  const e = h('div', { class: 'ico', 'aria-hidden': 'true' }, a.name[0]);
  if (!iconCache.has(a.path)) iconCache.set(a.path, call('app_icon', { path: a.path }).then(b => b.byteLength ? URL.createObjectURL(new Blob([b], { type: 'image/png' })) : null).catch(() => null));
  iconCache.get(a.path).then(u => { if (u) { e.replaceChildren(h('img', { src: u, alt: '' })); e.classList.add('has'); } });
  return e;
}

// ---- Shell ----
const needsScan = ['Explorer', 'Cache growth', 'Cleaner', 'Old projects', 'Cloud drives', 'Backups & mail', 'Large & old files', 'By type', 'Duplicates', 'Apps'];
const SECTIONS = { '': ['Overview', 'What changed', 'Explorer'], 'Clean up': ['Cleaner', 'Rules', 'Old projects', 'Cloud drives', 'Backups & mail', 'Cache growth', 'Large & old files', 'By type', 'Duplicates', 'Apps'], Drives: ['Drives', 'SSD health', 'Cleanup history', 'Settings'] };
const order = Object.values(SECTIONS).flat();
const open = p => { if (p !== page) { picked.clear(); drawBar(); } go(p); };
function drawNav() {
  const used = OV && (OV.total - OV.free) / OV.total;
  $('nav').replaceChildren(...Object.entries(SECTIONS).flatMap(([t, l]) => [t && h('div', { class: 'sect' }, t), ...l.map(p => h('button', { onclick: () => open(p), 'aria-current': p === page && 'page' }, icon(p), p))]).filter(Boolean),
    h('div', { class: 'foot' }, OV && h('div', { class: 'meter', role: 'img', 'aria-label': `${Math.round(used * 100)}% used` }, h('i', { style: `width:${used * 100}%` })), OV && h('small', { class: 'muted' }, `${size(OV.free)} free`),
      h('button', { class: 'primary', id: 'scan', onclick: scan, disabled: scanning }, scanning ? 'Scanning…' : 'Scan now')));
  $('progress').hidden = !scanning;
}
addEventListener('keydown', e => {
  if ($('dialog').open) return;
  if (e.metaKey && /^[0-9]$/.test(e.key)) { const p = order[(+e.key + 9) % 10]; if (p) { e.preventDefault(); open(p); } }
  else if (e.metaKey && e.key === 'r') { e.preventDefault(); scan(); }
  else if (e.metaKey && e.key === ',') { e.preventDefault(); open('Settings'); }
  else if (e.key === ' ' && !e.metaKey && !/^(INPUT|SELECT|TEXTAREA|BUTTON)$/.test(document.activeElement?.tagName)) {
    const r = [...document.querySelectorAll('[data-ql]')].find(x => x.matches(':hover') && x.dataset.ql);
    if (r) { e.preventDefault(); call('quick_look', { path: r.dataset.ql }).catch(x => toast(String(x))); }
  }
});
async function go(p) {
  const mine = ++visit, moved = p !== page; page = p; $('tip').hidden = true; drawNav();
  if (moved) $('view').replaceChildren(h('h1', {}, p), h('div', { class: 'card skeleton' }), h('div', { class: 'card skeleton' }));
  try {
    OV = await call('overview'); HOME = OV.home;
    drawNav();
    const notes = [!OV.full_access && OV.snapshots.length && h('div', {}, 'Some folders are hidden from Diskly. Turn on Full Disk Access, then reopen the app. ', h('button', { class: 'link', onclick: () => call('open_privacy') }, 'Open Privacy settings')),
      OV.update && h('div', {}, `Diskly ${OV.update.version} is available. `, h('button', { class: 'link', onclick: () => open('Settings') }, 'See the update'))].filter(Boolean);
    $('banner').hidden = !notes.length || p !== 'Overview'; $('banner').replaceChildren(...notes);
    const out = needsScan.includes(p) && !OV.scanned ? [...head(p, ''), empty(p, scanning ? 'Scanning your SSD' : 'Scan first', scanning ? 'This page fills in when the scan finishes.' : 'This page needs a fresh scan of your SSD.', scanButton())] : await pages[p]();
    if (mine !== visit) return;
    $('view').replaceChildren(...[out].flat(9));
    if (moved) { $('view').classList.remove('in'); void $('view').offsetWidth; $('view').classList.add('in'); }
    if (moved) document.querySelector('main').scrollTop = 0;
  } catch (e) { if (mine === visit) $('view').replaceChildren(...head(p, ''), card(String(e), ' ', p === 'Explorer' && h('button', { onclick: () => { where = null; go(p); } }, 'Go to home folder'))); }
}
let scanning = false;
async function watch() {
  if (scanning) return; scanning = true; drawNav();
  for (;;) {
    const s = await call('progress'); if (!s.scanning) break;
    const b = $('scan'); if (b) b.textContent = `${count(s.files)} files, ${size(s.bytes)}`;
    await new Promise(r => setTimeout(r, 250));
  }
  scanning = false; drawNav();
}
async function scan(full) {
  if (scanning) return;
  const done = call('scan_now', { full: full === true }); setTimeout(watch, 50);
  try { await done; } catch (e) { toast(String(e)); }
}
window.__TAURI__.event.listen('scanned', () => { if (!$('dialog').open && !picked.size) go(page); });
window.__TAURI__.event.listen('menu-bar-hidden', async () => { if (!$('dialog').open) await go('Settings'); toast('Diskly is hidden from the menu bar and still running. You can show it again here in Settings.'); });
window.__TAURI__.event.listen('reading', () => { if (page === 'Overview' && !$('dialog').open) go(page); });
setInterval(async () => { if (!scanning && (await call('progress')).scanning) watch(); }, 3000);
go('Overview').then(async () => { if (OV && OV.snapshots.length && !OV.scanned) scan(); if (!(await call('get_settings')).toured) tour(); });

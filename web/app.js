// Panes — settings app. Talks to the Rust host through `window.ipc` and
// receives state on `window.__panes` (see src/settings/bridge.rs).
import {
  html, render, useState, useEffect, useLayoutEffect, useRef, useMemo, useCallback, createContext, useContext,
} from './vendor/preact-htm.js';
import { Icon, Logo } from './icons.js';
import { installSprings, dragToDismiss } from './motion.js';

installSprings();

// ---- host bridge -------------------------------------------------------------

const pending = new Map();
let nextId = 1;
let listener = () => {};
let localCfg = null;   // optimistic edit not yet confirmed by the host
let draftSeq = 0;
let latestView = null;

function post(obj) {
  const text = JSON.stringify(obj);
  if (window.ipc && window.ipc.postMessage) window.ipc.postMessage(text);
  else if (window.__panesMock) window.__panesMock(text);
}

// Page errors end up in Panes' log file (and so in diagnostics).
window.addEventListener('error', (e) => post({ cmd: 'log', level: 'error', text: `${e.message} at ${e.filename}:${e.lineno}` }));
window.addEventListener('unhandledrejection', (e) => post({ cmd: 'log', level: 'error', text: `unhandled: ${e.reason && (e.reason.stack || e.reason.message || e.reason)}` }));

// Send a command; resolves with the reply data, rejects with the error text.
function send(cmd, args = {}) {
  const id = nextId++;
  return new Promise((resolve, reject) => {
    pending.set(id, { resolve, reject });
    post({ id, cmd, ...args });
  });
}

window.__panes = (msg) => {
  switch (msg.type) {
    case 'state': {
      latestView = msg.view;
      if (localCfg && msg.view.seq >= draftSeq) localCfg = null;
      listener({ kind: 'state' });
      break;
    }
    case 'reply': {
      const p = pending.get(msg.id);
      if (p) {
        pending.delete(msg.id);
        msg.ok ? p.resolve(msg.data) : p.reject(new Error(msg.error || 'Something went wrong.'));
      }
      break;
    }
    case 'toast': listener({ kind: 'toast', text: msg.text, tone: msg.tone }); break;
    case 'closeRequested': listener({ kind: 'close' }); break;
  }
};

if (!(window.ipc && window.ipc.postMessage)) {
  // A plain browser (design previews): use the stand-in host.
  try {
    const mock = await import('./dev/mock.js');
    await mock.install((m) => window.__panes(m));
  } catch (e) {
    console.warn('no host and no mock', e);
  }
}

// The view with any optimistic config edit applied.
function currentView() {
  if (!latestView) return null;
  return localCfg ? { ...latestView, cfg: localCfg } : latestView;
}

// Edit the draft config: applied at once, confirmed (normalised) by the host.
function editCfg(mutate) {
  const base = currentView();
  if (!base) return;
  const cfg = structuredClone(base.cfg);
  mutate(cfg);
  localCfg = cfg;
  const seq = ++draftSeq;
  listener({ kind: 'state' });
  send('draft', { cfg, seq }).catch(() => {});
}

// ---- small helpers ----------------------------------------------------------

const TINTS = ['var(--accent)', 'var(--indigo)', 'var(--teal)', 'var(--purple)', 'var(--orange)', 'var(--pink)', 'var(--green)', 'var(--gray)'];
const tintOf = (i) => TINTS[i % TINTS.length];
const MAX_STEP = 4;
const MIN_FRACTION = 0.1;
const SNAPS = [1 / 4, 1 / 3, 1 / 2, 2 / 3, 3 / 4];

const times = (a, b) => `${a} × ${b}`;
const modeText = (m) => {
  const [wh, hz] = String(m).split('@');
  const [w, h] = wh.split('x');
  return `${times(w, h)}${hz && hz !== '60' ? ` at ${hz} Hz` : ''}`;
};
const plural = (n, one, many = one + 's') => `${n} ${n === 1 ? one : many}`;
const keysOf = (s) => (s ? s.split('+') : []);
const KEY_LABEL = { Ctrl: 'Ctrl', Alt: 'Alt', Shift: 'Shift', Win: 'Win', Left: '←', Right: '→', Up: '↑', Down: '↓', Backtick: '`', Equals: '=', Minus: '-', Comma: ',', Period: '.', Slash: '/', Backslash: '\\', Semicolon: ';', Quote: "'", OpenBracket: '[', CloseBracket: ']' };

function since(unix) {
  if (!unix) return '';
  const s = Math.max(0, Date.now() / 1000 - unix);
  if (s < 60) return 'just now';
  const m = Math.round(s / 60);
  if (m < 60) return `${plural(m, 'minute')}`;
  const h = Math.floor(m / 60);
  return `${plural(h, 'hour')}${m % 60 ? ` ${m % 60} min` : ''}`;
}

// Cells per axis of a split config, as the host computes them.
function dims(sc) {
  const c = (v) => Math.min(Math.max(v || 1, 1), 8);
  switch (sc.layout) {
    case 'columns': return [c(sc.columns), 1];
    case 'rows': return [1, c(sc.rows)];
    case 'grid': return [c(sc.columns), c(sc.rows)];
    default: return [c((sc.ratios_x || []).length || 1), c((sc.ratios_y || []).length || 1)];
  }
}
const equal = (n) => Array.from({ length: Math.max(1, n) }, () => 1 / Math.max(1, n));
function fractions(sc) {
  const [nx, ny] = dims(sc);
  if (sc.layout !== 'custom') return [equal(nx), equal(ny)];
  const norm = (r, n) => {
    const ok = r && r.length && r.every((x) => x > 0 && isFinite(x));
    if (!ok) return equal(n);
    const s = r.reduce((a, b) => a + b, 0);
    return r.map((x) => x / s);
  };
  return [norm(sc.ratios_x, nx), norm(sc.ratios_y, ny)];
}
// Geometric cells (row-major) as fractions of the display.
function cellsOf(fx, fy) {
  const out = [];
  let y = 0;
  for (const h of fy) {
    let x = 0;
    for (const w of fx) { out.push({ x, y, w, h }); x += w; }
    y += h;
  }
  return out;
}
const bounds = (fr) => { let a = 0; return fr.slice(0, -1).map((f) => (a += f)); };
function fromBounds(b) {
  const pts = [0, ...b, 1];
  return pts.slice(1).map((p, i) => +(p - pts[i]).toFixed(6));
}
function repairOrder(order, n) {
  const ok = order && order.length === n && new Set(order).size === n && order.every((c) => c >= 0 && c < n);
  return ok ? order : Array.from({ length: n }, (_, i) => i);
}

// Change the layout kind keeping the visible counts (mirrors model::set_layout).
function setLayout(sc, kind) {
  if (sc.layout === kind) return;
  const [c, r] = dims(sc);
  const cl = (v) => Math.min(Math.max(v, 1), MAX_STEP);
  sc.layout = kind;
  if (kind === 'columns') sc.columns = Math.max(cl(c * r), 2);
  if (kind === 'rows') sc.rows = Math.max(cl(c * r), 2);
  if (kind === 'grid') { sc.columns = cl(c); sc.rows = cl(r); }
  if (kind === 'custom') { sc.ratios_x = equal(Math.max(cl(c), 2)); sc.ratios_y = equal(cl(r)); }
  sc.order = [];
}

const PRESETS = [
  { id: 'halves', name: 'Halves', layout: 'columns', columns: 2 },
  { id: 'thirds', name: 'Thirds', layout: 'columns', columns: 3 },
  { id: 'focus', name: 'Focus', layout: 'custom', rx: [2 / 3, 1 / 3], ry: [1] },
  { id: 'sidebar', name: 'Sidebar', layout: 'custom', rx: [3 / 4, 1 / 4], ry: [1] },
  { id: 'center', name: 'Center Stage', layout: 'custom', rx: [1 / 4, 1 / 2, 1 / 4], ry: [1] },
  { id: 'quarters', name: 'Quarters', layout: 'grid', columns: 2, rows: 2 },
  { id: 'four', name: 'Four Columns', layout: 'columns', columns: 4 },
  { id: 'six', name: 'Six', layout: 'grid', columns: 3, rows: 2 },
  { id: 'stacked', name: 'Stacked', layout: 'rows', rows: 2 },
  { id: 'rows3', name: 'Three Rows', layout: 'rows', rows: 3 },
  { id: 'topfocus', name: 'Top Focus', layout: 'custom', rx: [1], ry: [2 / 3, 1 / 3] },
];
const LANDSCAPE = ['halves', 'thirds', 'focus', 'sidebar', 'center', 'quarters', 'four', 'six', 'stacked'];
const PORTRAIT = ['stacked', 'rows3', 'topfocus', 'halves', 'quarters'];

function presetCfg(p) {
  return p.layout === 'custom'
    ? { layout: 'custom', columns: 1, rows: 1, ratios_x: p.rx, ratios_y: p.ry }
    : { layout: p.layout, columns: p.columns || 1, rows: p.rows || 1, ratios_x: [], ratios_y: [] };
}
function applyPreset(sc, p) {
  Object.assign(sc, presetCfg(p));
  sc.order = [];
}
function presetMatches(sc, p) {
  const [ax, ay] = fractions(sc);
  const [bx, by] = fractions(presetCfg(p));
  const same = (a, b) => a.length === b.length && a.every((v, i) => Math.abs(v - b[i]) < 0.004);
  return same(ax, bx) && same(ay, by);
}
function layoutName(sc) {
  const p = PRESETS.find((q) => presetMatches(sc, q));
  if (p) return p.name;
  const [c, r] = dims(sc);
  if (r === 1) return `${c} columns`;
  if (c === 1) return `${r} rows`;
  return `${c} × ${r} grid`;
}

// ---- contexts ---------------------------------------------------------------

const Ctx = createContext(null);
const useApp = () => useContext(Ctx);

function useWidth(ref) {
  const [w, setW] = useState(0);
  useLayoutEffect(() => {
    if (!ref.current) return;
    setW(ref.current.clientWidth);
    const ro = new ResizeObserver((e) => setW(e[0].contentRect.width));
    ro.observe(ref.current);
    return () => ro.disconnect();
  }, []);
  return w;
}

function useMedia(q) {
  const [m, setM] = useState(() => matchMedia(q).matches);
  useEffect(() => {
    const mq = matchMedia(q);
    const f = () => setM(mq.matches);
    mq.addEventListener('change', f);
    return () => mq.removeEventListener('change', f);
  }, [q]);
  return m;
}

// ---- primitives --------------------------------------------------------------

function Tile({ icon, tint = 'var(--gray)', size }) {
  return html`<span class=${'tile' + (size === 'lg' ? ' lg' : '')} style=${{ '--t': tint }}>
    <${Icon} name=${icon} size=${size === 'lg' ? 30 : 17} stroke=${size === 'lg' ? 1.8 : 2} />
  </span>`;
}

function Switch({ on, onChange, disabled, label }) {
  return html`<button role="switch" aria-checked=${!!on} aria-label=${label} disabled=${disabled}
    class=${'switch' + (on ? ' on' : '')}
    onClick=${(e) => { e.stopPropagation(); onChange(!on); }}></button>`;
}

function Stepper({ value, min = 1, max = MAX_STEP, onChange, label }) {
  return html`<span class="stepper" role="group" aria-label=${label}>
    <button aria-label="Fewer" disabled=${value <= min} onClick=${() => onChange(value - 1)}><svg width="14" height="14" viewBox="0 0 24 24" stroke="currentColor" stroke-width="2.4" stroke-linecap="round"><path d="M5 12h14"/></svg></button>
    <span class="val">${value}</span>
    <button aria-label="More" disabled=${value >= max} onClick=${() => onChange(value + 1)}><svg width="14" height="14" viewBox="0 0 24 24" stroke="currentColor" stroke-width="2.4" stroke-linecap="round"><path d="M12 5v14M5 12h14"/></svg></button>
  </span>`;
}

function Segmented({ options, value, onChange }) {
  const i = Math.max(0, options.findIndex((o) => o.value === value));
  const n = options.length;
  return html`<div class="segmented" role="tablist">
    <span class="thumb" style=${{ width: `calc((100% - 4px) / ${n})`, transform: `translateX(${i * 100}%)` }}></span>
    ${options.map((o) => html`<button role="tab" aria-selected=${o.value === value} class=${o.value === value ? 'on' : ''}
      onClick=${() => onChange(o.value)}>${o.label}</button>`)}
  </div>`;
}

function Group({ head, foot, children, aside }) {
  return html`<section class="group">
    ${head && html`<div class="group-head"><span>${head}</span>${aside}</div>`}
    <div class="card">${children}</div>
    ${foot && html`<div class="group-foot">${foot}</div>`}
  </section>`;
}

// A list row. `onClick` makes it a button; `chevron` shows that it opens something.
function Row({ icon, tint, glyph, label, sub, value, chevron, onClick, children, danger, accent, center, disabled, subTone }) {
  const cls = ['row', icon || glyph ? 'has-tile' : '', danger ? 'danger' : '', accent ? 'accent' : '', center ? 'center' : ''].join(' ');
  const body = html`
    ${glyph || (icon && html`<${Tile} icon=${icon} tint=${tint} />`)}
    <span class="row-main">
      <div class="row-label">${label}</div>
      ${sub && html`<div class=${'row-sub' + (subTone ? ' tone-' + subTone : '')}>${sub}</div>`}
    </span>
    ${value != null && value !== '' && html`<span class="row-value">${value}</span>`}
    ${children}
    ${chevron && html`<${Icon} class="chev" name="chevronRight" size=${16} stroke=${2.2} />`}`;
  if (!onClick) return html`<div class=${cls} aria-disabled=${disabled || null}>${body}</div>`;
  // A div, not a button: rows may hold switches and other buttons.
  const key = (e) => {
    if (e.target === e.currentTarget && (e.key === 'Enter' || e.key === ' ')) { e.preventDefault(); onClick(e); }
  };
  return html`<div class=${cls + ' tappable'} role="button" tabindex=${disabled ? -1 : 0} aria-disabled=${disabled || null}
    onClick=${disabled ? null : onClick} onKeyDown=${disabled ? null : key}>${body}</div>`;
}

function Round({ icon, label, onClick, disabled }) {
  return html`<button class="round" title=${label} aria-label=${label} disabled=${disabled} onClick=${onClick}>
    <${Icon} name=${icon} size=${22} stroke=${2.3} />
  </button>`;
}

function Chip({ tone, children }) {
  return html`<span class=${'chip ' + (tone || '')}>${children}</span>`;
}

function KeyCaps({ keys, big }) {
  const ks = keysOf(keys);
  if (!ks.length) return html`<span class="fine">None</span>`;
  return html`<span class=${'keycaps' + (big ? ' big' : '')}>${ks.map((k, i) => html`<span key=${k + i} class="keycap">${KEY_LABEL[k] || k}</span>`)}</span>`;
}

// ---- page frame ----------------------------------------------------------------

function Page({ title, back, onBack, action, children, enter, subtitle }) {
  const ref = useRef();
  const [scrolled, setScrolled] = useState(false);
  useEffect(() => {
    const el = ref.current;
    const f = () => setScrolled(el.scrollTop > 40);
    el.addEventListener('scroll', f, { passive: true });
    return () => el.removeEventListener('scroll', f);
  }, []);
  return html`<div class=${'page ' + (enter ? 'enter-' + enter : '')} ref=${ref}>
    <div class=${'nav' + (scrolled ? ' scrolled' : '')}>
      <span>${back && html`<button class="back" onClick=${onBack}><${Icon} name="chevronLeft" size=${20} stroke=${2.4} />${back}</button>`}</span>
      <span class="nav-title">${title}</span>
      <span class="nav-end"></span>
    </div>
    <div class="page-inner">
      <div class="title-row"><h1 class="large-title">${title}</h1>${action}</div>
      ${subtitle && html`<p class="subtitle">${subtitle}</p>`}
      ${children}
    </div>
  </div>`;
}

// ---- the desk: displays drawn to scale -------------------------------------------

// Panes of one display, as fractions (x, y, w, h in 0..1) in virtual order.
function panesFor(split, sc, local) {
  if (local) return local;
  if (split && split.connected && split.size && split.pieces.length) {
    const [W, H] = split.size;
    return split.pieces.map((p) => ({ ...p, fx: p.x / W, fy: p.y / H, fw: p.w / W, fh: p.h / H }));
  }
  if (!sc) return [];
  const [fx, fy] = fractions(sc);
  const cells = cellsOf(fx, fy);
  const order = repairOrder(sc.order, cells.length);
  return order.map((c, i) => ({ index: i, cell: c, fx: cells[c].x, fy: cells[c].y, fw: cells[c].w, fh: cells[c].h, status: 'builtin', main: false }));
}

function PaneTiles({ panes, live, sizeClass, onPane, showPx }) {
  return panes.map((p) => {
    const tone = p.status === 'needs' ? ' warn' : p.status === 'overflow' ? ' bad' : '';
    const style = { left: `calc(${p.fx * 100}% + 2px)`, top: `calc(${p.fy * 100}% + 2px)`, width: `calc(${p.fw * 100}% - 4px)`, height: `calc(${p.fh * 100}% - 4px)` };
    return html`<div key=${p.index} class=${'pane' + tone + (live ? ' live' : '') + (onPane ? ' tappable' : '')} style=${style}
      onClick=${onPane ? (e) => { e.stopPropagation(); onPane(p); } : null}>
      ${p.main && html`<span class="star"><${Icon} name="starFill" size=${sizeClass === 'tiny' ? 9 : 12} /></span>`}
      <span class="num">${p.index + 1}</span>
      ${showPx && p.w && html`<span class="px">${times(p.w, p.h)}</span>`}
    </div>`;
  });
}

function Desk({ view, height = 230, onPick, selectedKey }) {
  const ref = useRef();
  const width = useWidth(ref);
  const ds = view.displays.filter((d) => d.w > 0 && d.h > 0);
  let body = null;
  if (!ds.length) {
    body = html`<div class="fine" style=${{ textAlign: 'center', paddingTop: height / 2 - 10 + 'px' }}>No displays found</div>`;
  } else if (width > 0) {
    const minX = Math.min(...ds.map((d) => d.x)), minY = Math.min(...ds.map((d) => d.y));
    const maxX = Math.max(...ds.map((d) => d.x + d.w)), maxY = Math.max(...ds.map((d) => d.y + d.h));
    const bw = maxX - minX, bh = maxY - minY;
    const pad = 8;
    const s = Math.min((width - pad * 2) / bw, (height - pad * 2) / bh);
    const ox = (width - bw * s) / 2, oy = (height - bh * s) / 2;
    const gap = 4;
    body = ds.map((d) => {
      const left = ox + (d.x - minX) * s + gap / 2, top = oy + (d.y - minY) * s + gap / 2;
      const w = d.w * s - gap, h = d.h * s - gap;
      const split = d.split != null ? view.splits[d.split] : null;
      const sc = d.split != null ? view.cfg.splits[d.split] : null;
      const panes = sc && sc.enabled ? panesFor(split, sc) : [];
      const size = Math.min(w, h) < 70 ? 'tiny' : Math.min(w, h) < 120 ? 'small' : '';
      return html`<div key=${d.key} class=${['screen', onPick ? 'tappable' : '', selectedKey === d.key ? 'selected' : '', size, sc && !sc.enabled ? 'dim' : ''].join(' ')}
          style=${{ left: left + 'px', top: top + 'px', width: w + 'px', height: h + 'px', '--num-size': Math.max(13, Math.min(26, Math.min(w, h) / 5)) + 'px' }}
          onClick=${onPick ? () => onPick(d) : null}
          title=${`${d.name} · ${times(d.w, d.h)}${d.primary ? ' · main display' : ''}`}>
        <div class="wall">
          <${PaneTiles} panes=${panes} live=${d.running} sizeClass=${size} showPx=${!size} />
        </div>
      </div>`;
    });
  }
  return html`<div class="desk" ref=${ref} style=${{ height: height + 'px' }}>${body}</div>`;
}

function Legend({ view }) {
  return html`<div class="legend">${view.displays.map((d) => html`<span key=${d.key}><b>${d.name}</b>${times(d.w, d.h)}${d.primary ? ' · main' : ''}</span>`)}</div>`;
}

// The selected split's display, large, with draggable dividers.
function Editor({ split, sc, onCommit, onPane }) {
  const ref = useRef();
  const width = useWidth(ref);
  const [drag, setDrag] = useState(null); // { axis, k, b: bounds, snapped }
  const [W, H] = split && split.size ? split.size : [1920, 1080];
  const maxH = 280;
  const dispW = Math.min(width, (maxH * W) / H);
  const dispH = (dispW * H) / W;

  const [fx0, fy0] = fractions(sc);
  const fx = drag && drag.axis === 'x' ? fromBounds(drag.b) : fx0;
  const fy = drag && drag.axis === 'y' ? fromBounds(drag.b) : fy0;
  let panes;
  if (drag) {
    const cells = cellsOf(fx, fy);
    const order = repairOrder(sc.order, cells.length);
    const base = panesFor(split, sc);
    panes = order.map((c, i) => ({ ...(base[i] || {}), index: i, cell: c, fx: cells[c].x, fy: cells[c].y, fw: cells[c].w, fh: cells[c].h, w: Math.round(cells[c].w * W), h: Math.round(cells[c].h * H) }));
  } else {
    panes = panesFor(split, sc);
  }

  const startDrag = (axis, k, e) => {
    e.preventDefault();
    e.stopPropagation();
    const el = e.currentTarget;
    el.setPointerCapture(e.pointerId);
    const rect = ref.current.querySelector('.screen').getBoundingClientRect();
    const b0 = bounds(axis === 'x' ? fx0 : fy0);
    let cur = { axis, k, b: b0.slice(), snapped: null };
    setDrag(cur);
    const move = (ev) => {
      const t = axis === 'x' ? (ev.clientX - rect.left) / rect.width : (ev.clientY - rect.top) / rect.height;
      const lo = (k === 0 ? 0 : cur.b[k - 1]) + MIN_FRACTION;
      const hi = (k === cur.b.length - 1 ? 1 : cur.b[k + 1]) - MIN_FRACTION;
      let v = Math.min(Math.max(t, lo), hi);
      const snap = SNAPS.find((p) => Math.abs(p - v) < 0.012 && p >= lo && p <= hi);
      if (snap != null) v = snap;
      const b = cur.b.slice();
      b[k] = +v.toFixed(4);
      cur = { axis, k, b, snapped: snap != null ? snap : null, flash: snap != null && cur.snapped !== snap };
      setDrag(cur);
    };
    const up = () => {
      el.removeEventListener('pointermove', move);
      el.removeEventListener('pointerup', up);
      el.removeEventListener('pointercancel', up);
      const r = fromBounds(cur.b);
      setDrag(null);
      const changed = r.some((v, i) => Math.abs(v - (axis === 'x' ? fx0 : fy0)[i]) > 1e-4);
      if (changed) onCommit(axis === 'x' ? [r, fy0] : [fx0, r]);
    };
    el.addEventListener('pointermove', move);
    el.addEventListener('pointerup', up);
    el.addEventListener('pointercancel', up);
  };

  const dividers = [];
  bounds(fx).forEach((b, k) => {
    const active = drag && drag.axis === 'x' && drag.k === k;
    dividers.push(html`<div key=${'x' + k} class=${'divider v' + (active ? ' drag' : '') + (active && drag.flash ? ' snap' : '')}
      style=${{ left: b * 100 + '%' }} onPointerDown=${(e) => startDrag('x', k, e)}>
      <span class="grip"></span>
      ${active && html`<span class="tip">${Math.round(fx[k] * 100)}% · ${Math.round(fx[k] * W)} px</span>`}
    </div>`);
  });
  bounds(fy).forEach((b, k) => {
    const active = drag && drag.axis === 'y' && drag.k === k;
    dividers.push(html`<div key=${'y' + k} class=${'divider h' + (active ? ' drag' : '') + (active && drag.flash ? ' snap' : '')}
      style=${{ top: b * 100 + '%' }} onPointerDown=${(e) => startDrag('y', k, e)}>
      <span class="grip"></span>
      ${active && html`<span class="tip">${Math.round(fy[k] * 100)}% · ${Math.round(fy[k] * H)} px</span>`}
    </div>`);
  });

  const size = Math.min(dispW / Math.max(1, fx.length), dispH / Math.max(1, fy.length)) < 90 ? 'small' : '';
  return html`<div class="desk editor" ref=${ref} style=${{ height: dispH + 'px' }}>
    ${width > 0 && html`<div class=${'screen ' + size} style=${{ left: (width - dispW) / 2 + 'px', top: 0, width: dispW + 'px', height: dispH + 'px', '--num-size': '28px' }}>
      <div class=${'wall' + (drag ? ' dragging' : '')}>
        <${PaneTiles} panes=${panes} live=${split && split.running} sizeClass=${size} onPane=${drag ? null : onPane} showPx=${!size} />
        ${dividers}
      </div>
    </div>`}
  </div>`;
}

function MiniCells({ fx, fy, inset = 3, gap = 2 }) {
  return cellsOf(fx, fy).map((c, i) => html`<span key=${i} class="cell" style=${{
    left: `calc(${inset}px + (100% - ${inset * 2}px) * ${c.x} + ${gap / 2}px)`,
    top: `calc(${inset}px + (100% - ${inset * 2}px) * ${c.y} + ${gap / 2}px)`,
    width: `calc((100% - ${inset * 2}px) * ${c.w} - ${gap}px)`,
    height: `calc((100% - ${inset * 2}px) * ${c.h} - ${gap}px)`,
  }}></span>`);
}

function SplitGlyph({ sc, index }) {
  const [fx, fy] = fractions(sc);
  return html`<span class="mini-glyph" style=${{ '--t': sc.enabled ? tintOf(index) : 'var(--gray)' }}><${MiniCells} fx=${fx} fy=${fy} inset=${5} gap=${2} /></span>`;
}

function Presets({ sc, portrait, onPick }) {
  const list = (portrait ? PORTRAIT : LANDSCAPE).map((id) => PRESETS.find((p) => p.id === id));
  return html`<div class="presets">
    ${list.map((p) => {
      const c = presetCfg(p);
      const [fx, fy] = fractions(c);
      const on = presetMatches(sc, p);
      return html`<button key=${p.id} class=${'preset' + (on ? ' on' : '') + (portrait ? ' portrait' : '')} onClick=${() => onPick(p)} aria-pressed=${on}>
        <span class="mini"><${MiniCells} fx=${fx} fy=${fy} /></span>
        <span>${p.name}</span>
      </button>`;
    })}
  </div>`;
}

// ---- overlays: sheets, action sheets, toasts ------------------------------------

function Sheet({ title, onClose, closing, children }) {
  const ref = useRef();
  const grab = useRef();
  useEffect(() => dragToDismiss(grab.current, ref.current, onClose), []);
  return html`<div>
    <div class=${'scrim' + (closing ? ' out' : '')} onClick=${onClose}></div>
    <div class="sheet-wrap">
      <div class=${'sheet' + (closing ? ' out' : '')} ref=${ref} role="dialog" aria-label=${title}>
        <div class="grabber" ref=${grab}></div>
        <div class="sheet-head">
          <span></span><h2>${title}</h2>
          <button class="close" aria-label="Close" onClick=${onClose}><${Icon} name="xmark" size=${14} stroke=${2.6} /></button>
        </div>
        <div class="sheet-body">${children}</div>
      </div>
    </div>
  </div>`;
}

function ActionSheet({ title, message, actions, onPick, closing }) {
  return html`<div>
    <div class=${'scrim' + (closing ? ' out' : '')} onClick=${() => onPick(null)}></div>
    <div class="sheet-wrap">
      <div class=${'action-sheet' + (closing ? ' out' : '')} role="alertdialog" aria-label=${title}>
        <div class="card">
          ${(title || message) && html`<div class="as-head">${title && html`<b>${title}</b>`}${message && html`<p>${message}</p>`}</div>`}
          ${actions.map((a, i) => html`<button key=${i} class=${'as-btn' + (a.danger ? ' danger' : '') + (a.bold ? ' bold' : '')} onClick=${() => onPick(i)}>${a.label}</button>`)}
        </div>
        <div class="card"><button class="as-btn bold" onClick=${() => onPick(null)}>Cancel</button></div>
      </div>
    </div>
  </div>`;
}

function Toasts({ items }) {
  return html`<div class="toasts" aria-live="polite">
    ${items.map((t) => html`<div key=${t.id} class=${'toast ' + (t.tone || '') + (t.out ? ' out' : '')}>
      <${Icon} name=${t.tone === 'error' ? 'warning' : t.tone === 'ok' ? 'checkCircle' : 'info'} size=${18} />
      <span>${t.text}</span>
    </div>`)}
  </div>`;
}

// Keep something mounted a little after it is hidden, for its exit animation.
function usePresence(show, ms = 260) {
  const [state, setState] = useState(show ? 'in' : 'gone');
  useEffect(() => {
    if (show) { setState('in'); return; }
    if (state === 'gone') return;
    setState('out');
    const t = setTimeout(() => setState('gone'), ms);
    return () => clearTimeout(t);
  }, [show]);
  return state;
}

function SaveBar({ view, onSave, onDiscard, shakeKey }) {
  const presence = usePresence(view.dirty);
  const wrap = useRef();
  const errors = useRef([]);
  if (view.dirty) errors.current = view.errors;
  useEffect(() => {
    const el = wrap.current;
    if (!shakeKey || !el) return;
    el.classList.remove('shake');
    void el.offsetWidth;
    el.classList.add('shake');
  }, [shakeKey]);
  if (presence === 'gone') return null;
  const err = errors.current[0];
  return html`<div class="savebar-wrap" ref=${wrap}>
    <div class=${'savebar' + (presence === 'out' ? ' out' : '')} role="region" aria-label="Unsaved changes">
      <span class="msg">Unsaved changes</span>
      ${err && html`<span class="err" title=${errors.current.join('\n')}>${err}</span>`}
      <button class="ghost" onClick=${onDiscard}>Discard</button>
      <button class="pill-btn solid" disabled=${!!err} onClick=${onSave}>Save</button>
    </div>
  </div>`;
}

// ---- pages ---------------------------------------------------------------------------

function serviceInfo(view) {
  const s = view.service;
  const enabled = view.cfg.splits.filter((x) => x.enabled);
  const connected = view.splits.filter((x, i) => view.cfg.splits[i].enabled && x.connected);
  const virt = connected.reduce((a, x) => a + x.pieces.length, 0);
  if (s.state === 'starting') return { kind: 'busy', label: 'Starting…', sub: 'Creating virtual displays. Your screens may flicker for a moment.', icon: 'power' };
  if (s.state === 'stopping') return { kind: 'busy', label: 'Stopping…', sub: 'Putting your displays back.', icon: 'power' };
  if (s.state === 'running') {
    const n = view.splits.filter((x) => x.running).reduce((a, x) => a + x.pieces.length, 0) || virt;
    return { kind: 'on', label: 'Stop Splitting', sub: `${plural(n, 'virtual display')} · on for ${since(s.since) || 'a moment'}`, icon: 'power' };
  }
  if (!view.driver.installed) {
    const inst = view.install;
    if (inst.state === 'working') return { kind: 'busy', label: 'Installing…', sub: inst.text, icon: 'download' };
    if (inst.state === 'done') return { kind: 'check', label: 'Check Again', sub: 'Finish the driver installer, then check again.', icon: 'refresh' };
    return { kind: 'install', label: 'Install Driver', sub: inst.state === 'failed' ? inst.text : 'Panes needs Parsec’s free virtual display driver.', error: inst.state === 'failed', icon: 'download' };
  }
  if (!enabled.length) return { kind: 'empty', label: 'Add a Split', sub: 'Choose a display and how to divide it.', icon: 'plus' };
  if (s.state === 'offline') return { kind: 'offline', label: 'Turn On Panes', sub: 'Panes runs quietly in the tray and keeps your splits going.', icon: 'power' };
  if (!connected.length) return { kind: 'idle', label: 'Start Splitting', sub: 'The display of your split is not connected.', icon: 'power', disabled: true };
  const err = s.state === 'error' && s.message ? s.message : '';
  return { kind: 'idle', label: 'Start Splitting', sub: err || `Ready to make ${plural(virt, 'virtual display')}.`, error: !!err, icon: 'power' };
}

function Overview({ compact, enter }) {
  const app = useApp();
  const { view } = app;
  const info = serviceInfo(view);
  const steps = [
    { done: view.driver.installed, label: 'Install the display driver', sub: 'A free, signed driver from Parsec makes the virtual displays.', go: () => app.push('driver'), icon: 'chip', tint: 'var(--indigo)' },
    { done: view.cfg.splits.length > 0, label: 'Create your first split', sub: 'Pick a display and a layout.', go: () => app.addSplit(), icon: 'splits', tint: 'var(--accent)' },
    ...(view.slots.needsWrite || view.slots.overflow.length ? [{ done: false, label: 'Add the resolutions it needs', sub: 'One Windows prompt, once.', go: () => app.push('driver'), icon: 'sparkles', tint: 'var(--orange)' }] : []),
    { done: view.service.state !== 'offline', label: 'Turn on Panes', sub: 'It lives in the tray, next to the clock.', go: () => app.power(), icon: 'power', tint: 'var(--green)' },
  ];
  const setupLeft = steps.filter((s) => !s.done).length;
  const onPick = (d) => (d.split != null ? app.push('split:' + d.split) : app.addSplit(d.key));

  return html`<${Page} title=${compact ? view.app.name : 'Overview'} enter=${enter}>
    <div class="card hero">
      <${Desk} view=${view} onPick=${onPick} height=${compact ? 170 : 220} />
      <${Legend} view=${view} />
      <div class="power-wrap">
        <button class=${'power' + (info.kind === 'on' ? ' on' : '') + (info.kind === 'busy' ? ' busy' : '')}
          disabled=${info.kind === 'busy' || info.disabled} onClick=${() => app.power()} aria-label=${info.label}>
          <${Icon} name=${info.icon} size=${32} stroke=${2.4} />
        </button>
        <div class="power-label">${info.label}</div>
        <div class=${'power-sub' + (info.error ? ' bad' : '')}>${info.sub}</div>
      </div>
    </div>

    ${setupLeft > 0 && html`<${Group} head="Get started" foot=${`${steps.length - setupLeft} of ${steps.length} done`}>
      ${steps.map((s) => html`<${Row} key=${s.label} icon=${s.done ? 'check' : s.icon} tint=${s.done ? 'var(--green)' : s.tint}
        label=${s.label} sub=${s.done ? 'Done' : s.sub} chevron=${!s.done} onClick=${s.done ? null : s.go} />`)}
    <//>`}

    ${view.cfg.splits.length > 0 && html`<${Group} head="Splits" aside=${html`<button class="link fine" onClick=${() => app.push('splits')}>Edit</button>`}>
      ${view.cfg.splits.map((sc, i) => {
        const sv = view.splits[i];
        const sub = !sv.connected ? 'Not connected' : sv.running ? 'On now' : `${layoutName(sc)} · ${sv.displayName}`;
        return html`<${Row} key=${i} glyph=${html`<${SplitGlyph} sc=${sc} index=${i} />`} label=${sv.title} sub=${sub} onClick=${() => app.push('split:' + i)}>
          <${Switch} on=${sc.enabled} label=${'Use ' + sv.title} onChange=${(on) => editCfg((c) => { c.splits[i].enabled = on; })} />
        <//>`;
      })}
    <//>`}

    ${compact && html`<${Group}>
      <${Row} icon="splits" tint="var(--accent)" label="Splits" chevron onClick=${() => app.push('splits')} />
      <${Row} icon="chip" tint="var(--indigo)" label="Display Driver" chevron onClick=${() => app.push('driver')}
        value=${!view.driver.installed || view.slots.needsWrite ? html`<${Chip} tone="warn">Action needed<//>` : ''} />
      <${Row} icon="command" tint="var(--gray)" label="Shortcuts" chevron onClick=${() => app.push('shortcuts')} />
      <${Row} icon="sliders" tint="var(--gray)" label="General" chevron onClick=${() => app.push('general')} />
    <//>`}

    ${!compact && view.hotkeys.length > 0 && view.cfg.hotkeys.enabled && html`<${Group} head="Shortcuts">
      ${view.hotkeys.filter((h) => h.enabled && h.keys).map((h) => html`<${Row} key=${h.action} label=${h.label} onClick=${() => app.push('shortcuts')}>
        <${KeyCaps} keys=${h.keys} />
      <//>`)}
    <//>`}
  <//>`;
}

function Splits({ enter, back, onBack }) {
  const app = useApp();
  const { view } = app;
  const n = view.cfg.splits.length;
  return html`<${Page} title="Splits" back=${back} onBack=${onBack} enter=${enter}
    action=${html`<${Round} icon="plus" label="Add a split" onClick=${() => app.addSplit()} />`}>
    ${n === 0 ? html`<div class="card empty">
        <div class="illus">
          <div class="screen" style=${{ left: '0', top: '0', width: '150px', height: '92px' }}><div class="wall">
            <${PaneTiles} panes=${panesFor(null, { layout: 'columns', columns: 2, order: [] })} sizeClass="tiny" />
          </div></div>
        </div>
        <h3>Split a display</h3>
        <p>Turn one screen into several virtual displays. Apps, games and screen sharing treat each one as a real monitor.</p>
        <button class="pill-btn solid" onClick=${() => app.addSplit()}><${Icon} name="plus" size=${16} stroke=${2.4} />Add a Split</button>
      </div>`
      : html`<${Group} foot=${`Using ${view.totalPieces} of ${view.maxPieces} virtual displays.`}>
        ${view.cfg.splits.map((sc, i) => {
          const sv = view.splits[i];
          const sub = `${layoutName(sc)} · ${sv.connected ? sv.displayName : (sv.displayName || 'No display') + ' (not connected)'}`;
          const value = sv.running ? html`<${Chip} tone="ok">On<//>` : !sc.enabled ? 'Off' : sv.needsSetup ? html`<${Chip} tone="warn">Setup<//>` : '';
          return html`<${Row} key=${i} glyph=${html`<${SplitGlyph} sc=${sc} index=${i} />`} label=${sv.title} sub=${sub} value=${value} chevron onClick=${() => app.push('split:' + i)} />`;
        })}
      <//>`}
  <//>`;
}

function SplitDetail({ index, enter, onBack }) {
  const app = useApp();
  const { view } = app;
  const sc = view.cfg.splits[index];
  const sv = view.splits[index];
  if (!sc || !sv) return html`<${Page} title="Split" back="Splits" onBack=${onBack} enter=${enter}><p class="fine">This split was removed.</p><//>`;
  const edit = (f) => editCfg((c) => f(c.splits[index]));
  const [nx, ny] = dims(sc);
  const portrait = sv.size ? sv.size[1] > sv.size[0] : false;
  const needs = sv.pieces.filter((p) => p.status === 'needs');
  const over = sv.pieces.filter((p) => p.status === 'overflow');

  const pickDisplay = () => app.sheet('Display', (close) => html`<${Group} foot="Panes remembers the display by its model, so it finds it again after a restart.">
    ${view.displays.map((d) => {
      const taken = d.split != null && d.split !== index;
      return html`<${Row} key=${d.key} icon="display" tint=${d.primary ? 'var(--accent)' : 'var(--gray)'} label=${d.name}
        sub=${`${times(d.w, d.h)}${d.primary ? ' · main display' : ''}${taken ? ' · has a split' : ''}`} disabled=${taken}
        onClick=${() => { edit((s) => { const auto = !s.name.trim() || s.name === s.name_match || /^Split \d+$/.test(s.name); s.display_id = d.id; s.display_instance = d.instance || ''; s.name_match = d.name.startsWith('Built-in') ? '' : d.name; if (auto) s.name = d.name; }); close(); }}>
        ${sv.displayKey === d.key && html`<${Icon} name="check" size=${18} stroke=${2.6} class="tone-ok" />`}
      <//>`;
    })}
  <//>`);

  const rename = () => app.sheet('Name', (close) => html`<${RenameForm} value=${sc.name} onDone=${(v) => { edit((s) => { s.name = v; }); close(); }} />`);

  const pickHz = () => app.sheet('Refresh Rate', (close) => html`<${Group} foot="60 Hz suits most uses. Higher rates need a custom resolution and more GPU time.">
    ${[30, 60, 120, 144].concat([30, 60, 120, 144].includes(sc.refresh_hz) ? [] : [sc.refresh_hz]).sort((a, b) => a - b).map((hz) => html`<${Row} key=${hz} label=${hz + ' Hz'}
      onClick=${() => { edit((s) => { s.refresh_hz = hz; }); close(); }}>
      ${sc.refresh_hz === hz && html`<${Icon} name="check" size=${18} stroke=${2.6} class="tone-ok" />`}
    <//>`)}
  <//>`);

  const pieceSheet = (p) => app.sheet(`Display ${p.index + 1}`, (close) => {
    const statusText = { builtin: 'Ready: the driver offers this size.', registered: 'Ready: added to the driver.', needs: 'Needs setup: add this resolution on the Display Driver page.', overflow: `No free slot: shown at ${p.fallback ? modeText(p.fallback) : 'a larger size'} and scaled.` }[p.status];
    return html`
      <${Group}>
        <${Row} label="Size" value=${p.w ? times(p.w, p.h) : '—'} />
        <${Row} label="Position" value=${p.w ? `${p.x}, ${p.y}` : '—'} />
        <${Row} label="Resolution" value=${p.mode ? modeText(p.mode) : '—'} />
      <//>
      <${Group} foot=${statusText}>
        <${Row} label="Status" value=${html`<${Chip} tone=${p.status === 'needs' ? 'warn' : p.status === 'overflow' ? 'bad' : 'ok'}>${{ builtin: 'Ready', registered: 'Ready', needs: 'Needs setup', overflow: 'Scaled' }[p.status]}<//>`} />
      <//>
      ${sv.primary && html`<${Group} foot="The main display gets the taskbar, the desktop icons and new windows.">
        <${Row} icon="star" tint="var(--orange)" label=${p.main ? 'This is the main display' : 'Make Main Display'} accent=${!p.main}
          onClick=${p.main ? null : () => { edit((s) => { s.main_piece = p.cell; }); close(); }} />
      <//>`}`;
  });

  const remove = async () => {
    const i = await app.confirm({ title: `Delete “${sv.title}”?`, message: 'The display goes back to normal the next time Panes applies your settings.', actions: [{ label: 'Delete Split', danger: true }] });
    if (i === 0) {
      onBack();
      editCfg((c) => { c.splits.splice(index, 1); });
    }
  };

  return html`<${Page} title=${sv.title} back="Splits" onBack=${onBack} enter=${enter}>
    <div class="card hero" style=${{ paddingBottom: '16px' }}>
      <${Editor} split=${sv} sc=${sc} onPane=${pieceSheet}
        onCommit=${([rx, ry]) => edit((s) => { s.layout = 'custom'; s.ratios_x = rx; s.ratios_y = ry; })} />
      <div class="hero-status fine">${sv.connected
        ? (nx > 1 || ny > 1 ? 'Drag the lines to resize. Click a piece for details.' : 'Choose a layout below.')
        : 'This display is not connected. Sizes appear when it is.'}</div>
    </div>

    ${(needs.length > 0 || over.length > 0) && html`<div class="card banner" style=${{ marginBottom: '26px' }}>
      <${Tile} icon="sparkles" tint="var(--orange)" />
      <div class="row-main">
        <b>${needs.length ? `Add ${plural(new Set(needs.map((p) => p.mode)).size, 'resolution')}` : 'Too many custom sizes'}</b>
        <div class="row-sub">${needs.length ? 'This layout uses sizes the driver doesn’t offer yet. Windows asks for permission once.' : 'Some pieces are shown at a larger size and scaled.'}</div>
      </div>
      ${needs.length > 0 && html`<button class="pill-btn solid" disabled=${view.register.state === 'working'} onClick=${() => app.registerModes()}>
        ${view.register.state === 'working' ? html`<span class="spinner"></span>` : 'Add'}</button>`}
    </div>`}

    <${Group} head="Layouts">
      <${Presets} sc=${sc} portrait=${portrait} onPick=${(p) => edit((s) => applyPreset(s, p))} />
    <//>

    <${Group} head="Arrangement">
      <div class="seg-row">
        <${Segmented} value=${sc.layout} onChange=${(k) => edit((s) => setLayout(s, k))}
          options=${[{ value: 'columns', label: 'Columns' }, { value: 'rows', label: 'Rows' }, { value: 'grid', label: 'Grid' }, { value: 'custom', label: 'Custom' }]} />
      </div>
      ${(sc.layout !== 'rows') && html`<${Row} label="Columns">
        <${Stepper} label="Columns" value=${nx} min=${sc.layout === 'columns' ? 2 : 1} onChange=${(v) => edit((s) => {
          if (s.layout === 'custom') s.ratios_x = equal(v); else s.columns = v;
          s.order = [];
        })} />
      <//>`}
      ${(sc.layout !== 'columns') && html`<${Row} label="Rows">
        <${Stepper} label="Rows" value=${ny} min=${sc.layout === 'rows' ? 2 : 1} onChange=${(v) => edit((s) => {
          if (s.layout === 'custom') s.ratios_y = equal(v); else s.rows = v;
          s.order = [];
        })} />
      <//>`}
    <//>

    <${Group} head="Pieces" foot=${sv.connected ? (sv.primary ? 'The star marks the main display. Rotate moves each virtual display to the next piece.' : 'Rotate moves each virtual display to the next piece.') : ''}>
      ${sv.connected ? sv.pieces.map((p) => html`<${Row} key=${p.index}
          glyph=${html`<span class="tile" style=${{ '--t': tintOf(p.index), fontWeight: 600, fontSize: '13px' }}>${p.index + 1}</span>`}
          label=${html`Display ${p.index + 1}${p.main ? html`<${Icon} name="starFill" size=${12} class="inline tone-warn" />` : ''}`}
          sub=${p.status === 'needs' ? 'Needs a resolution' : p.status === 'overflow' ? `Scaled from ${modeText(p.fallback || '')}` : p.main ? 'Main display' : 'Ready'}
          subTone=${p.status === 'needs' ? 'warn' : p.status === 'overflow' ? 'bad' : ''}
          value=${times(p.w, p.h)} chevron onClick=${() => pieceSheet(p)} />`)
        : html`<${Row} label=${plural(nx * ny, 'piece')} sub="Connect the display to see their sizes." />`}
      ${nx * ny > 1 && html`<${Row} icon="rotate" tint="var(--teal)" label="Rotate Pieces" accent onClick=${() => {
        // Running and nothing pending: rotate live (Panes saves the new order).
        if (sv.running && !view.dirty) { send('cycle', { index }).catch((e) => app.toast(e.message, 'error')); return; }
        edit((s) => { const n = nx * ny; const o = repairOrder(s.order, n); s.order = o.map((_, i) => o[(i + 1) % n]); });
      }} />`}
    <//>

    <${Group} foot="Start automatically: split as soon as this display is connected, and stop when it’s unplugged.">
      <${Row} icon="display" tint="var(--accent)" label="Display" value=${sv.displayName || 'Choose…'} chevron onClick=${pickDisplay} />
      <${Row} icon="power" tint="var(--green)" label="Use This Split"><${Switch} label="Use this split" on=${sc.enabled} onChange=${(on) => edit((s) => { s.enabled = on; })} /><//>
      <${Row} icon="bolt" tint="var(--orange)" label="Start Automatically"><${Switch} label="Start automatically" on=${sc.auto_on_connect} onChange=${(on) => edit((s) => { s.auto_on_connect = on; })} /><//>
    <//>

    <${Group}>
      <${Row} icon="pencil" tint="var(--gray)" label="Name" value=${sv.title} chevron onClick=${rename} />
      <${Row} icon="wave" tint="var(--purple)" label="Refresh Rate" value=${sc.refresh_hz + ' Hz'} chevron onClick=${pickHz} />
    <//>

    <${Group}>
      <${Row} label="Delete Split" danger center onClick=${remove} />
    <//>
  <//>`;
}

function RenameForm({ value, onDone }) {
  const [v, setV] = useState(value);
  const ref = useRef();
  useEffect(() => { setTimeout(() => { ref.current && ref.current.focus(); ref.current && ref.current.select(); }, 60); }, []);
  return html`<form onSubmit=${(e) => { e.preventDefault(); onDone(v.trim()); }}>
    <input class="text-input" ref=${ref} value=${v} maxlength="60" placeholder="Name" onInput=${(e) => setV(e.currentTarget.value)} />
    <div style=${{ display: 'flex', justifyContent: 'flex-end', marginTop: '14px' }}>
      <button class="pill-btn solid" type="submit">Done</button>
    </div>
  </form>`;
}

function Driver({ enter, back, onBack }) {
  const app = useApp();
  const { view } = app;
  const d = view.driver;
  const inst = view.install;
  const sl = view.slots;
  const working = inst.state === 'working';
  const regWorking = view.register.state === 'working';
  const action = !d.installed
    ? html`<${Round} icon="download" label="Install the driver" disabled=${working} onClick=${() => app.install()} />`
    : sl.needsWrite ? html`<${Round} icon="plus" label="Add resolutions" disabled=${regWorking} onClick=${() => app.registerModes()} />` : null;
  const status = (m) => {
    if (sl.toRegister.includes(m)) return html`<${Chip} tone="warn">Needed<//>`;
    if (sl.overflow.includes(m)) return html`<${Chip} tone="bad">No slot<//>`;
    if (sl.ready.includes(m)) return html`<${Chip} tone="ok">Added<//>`;
    return html`<${Chip}>Built in<//>`;
  };
  return html`<${Page} title="Display Driver" back=${back} onBack=${onBack} enter=${enter} action=${action}>
    <div class="card hero" style=${{ display: 'flex', alignItems: 'center', gap: '16px', padding: '18px' }}>
      <${Tile} icon=${d.installed ? 'checkCircle' : 'chip'} tint=${d.installed ? 'var(--green)' : 'var(--indigo)'} size="lg" />
      <div class="row-main">
        <div style=${{ fontWeight: 600, fontSize: '16px' }}>Parsec Virtual Display Driver</div>
        <div class="row-sub">${d.installed ? `Installed${d.version != null ? ` · version ${d.version}` : ''}` : 'Not installed'}</div>
      </div>
    </div>

    <${Group} foot="Panes uses Parsec’s free, signed driver to make virtual displays. It’s downloaded from Parsec, and its signature is checked before it runs.">
      <${Row} icon="download" tint="var(--accent)" label=${d.installed ? 'Reinstall Driver' : 'Install Driver'} disabled=${working}
        sub=${inst.text || (d.installed ? '' : 'About 0.5 MB. Windows asks for permission.')} subTone=${inst.state === 'failed' ? 'bad' : inst.state === 'done' ? 'ok' : ''}
        onClick=${() => app.install()}>${working && html`<span class="spinner"></span>`}<//>
      <${Row} icon="refresh" tint="var(--gray)" label="Check Again" onClick=${() => send('recheckDriver').then(() => {
        const ok = currentView().driver.installed;
        app.toast(ok ? 'The driver is installed.' : 'The driver is not installed yet.', ok ? 'ok' : 'info');
      })} />
    <//>

    <${Group} head="Resolutions" foot=${`${sl.used} of ${sl.max} custom slots used. Adding resolutions replaces custom sizes set up in Parsec itself.`}>
      ${sl.needed.length === 0
        ? html`<${Row} label="Nothing needed" sub="Your splits use sizes the driver already offers, or no split display is connected." />`
        : sl.needed.map((m) => html`<${Row} key=${m} label=${modeText(m)} value=${status(m)} />`)}
      ${sl.needsWrite && html`<${Row} label=${regWorking ? 'Waiting for Windows…' : `Add ${plural(sl.toRegister.length, 'Resolution')}`} accent disabled=${regWorking} onClick=${() => app.registerModes()}>
        ${regWorking && html`<span class="spinner"></span>`}
      <//>`}
    <//>

    <${Group} head="Learn more">
      <${Row} icon="external" tint="var(--gray)" label="Driver installer" onClick=${() => send('openLink', { which: 'installer' })} />
      <${Row} icon="external" tint="var(--gray)" label="Driver project page" onClick=${() => send('openLink', { which: 'driverProject' })} />
      <${Row} icon="external" tint="var(--gray)" label="Parsec help article" onClick=${() => send('openLink', { which: 'driverSupport' })} />
    <//>
  <//>`;
}

function Shortcuts({ enter, back, onBack }) {
  const app = useApp();
  const { view } = app;
  const hk = view.cfg.hotkeys;
  const setBinding = (action, f) => editCfg((c) => f(c.hotkeys[action]));
  return html`<${Page} title="Shortcuts" back=${back} onBack=${onBack} enter=${enter}>
    <${Group} foot="Shortcuts work everywhere in Windows while Panes is running.">
      <${Row} icon="keyboard" tint="var(--gray)" label="Keyboard Shortcuts">
        <${Switch} label="Keyboard shortcuts" on=${hk.enabled} onChange=${(on) => editCfg((c) => { c.hotkeys.enabled = on; })} />
      <//>
    <//>
    <${Group} foot="Click a shortcut to record new keys.">
      ${view.hotkeys.map((h) => html`<${Row} key=${h.action} label=${h.label} sub=${h.live} subTone=${h.tone} disabled=${!hk.enabled}
          onClick=${() => app.record(h)}>
        <${KeyCaps} keys=${h.keys} />
        <${Switch} label=${h.label} on=${h.enabled} disabled=${!hk.enabled} onChange=${(on) => setBinding(h.action, (b) => { b.enabled = on; })} />
      <//>`)}
    <//>
  <//>`;
}

function Recorder({ h, close }) {
  const app = useApp();
  const [mods, setMods] = useState({ ctrl: false, alt: false, shift: false, win: false });
  const [keys, setKeys] = useState(h.keys);
  const [err, setErr] = useState('');
  const [shake, setShake] = useState(0);
  useEffect(() => {
    send('recording', { on: true }).catch(() => {});
    const down = (e) => {
      e.preventDefault();
      e.stopPropagation();
      const m = { ctrl: e.ctrlKey, alt: e.altKey, shift: e.shiftKey, win: e.metaKey };
      setMods(m);
      if (/^(Control|Shift|Alt|Meta|OS)/.test(e.code) || ['Control', 'Shift', 'Alt', 'Meta'].includes(e.key)) return;
      if (e.code === 'Escape' && !m.ctrl && !m.alt && !m.shift && !m.win) { close(); return; }
      send('setHotkey', { action: h.action, ...m, code: e.code })
        .then((k) => { setKeys(k); setErr(''); setTimeout(close, 380); })
        .catch((x) => { setErr(x.message); setShake((s) => s + 1); });
    };
    const up = (e) => setMods({ ctrl: e.ctrlKey, alt: e.altKey, shift: e.shiftKey, win: e.metaKey });
    window.addEventListener('keydown', down, true);
    window.addEventListener('keyup', up, true);
    return () => {
      window.removeEventListener('keydown', down, true);
      window.removeEventListener('keyup', up, true);
      send('recording', { on: false }).catch(() => {});
    };
  }, []);
  const held = ['ctrl', 'alt', 'shift', 'win'].filter((k) => mods[k]).map((k) => ({ ctrl: 'Ctrl', alt: 'Alt', shift: 'Shift', win: 'Win' }[k]));
  return html`<div style=${{ textAlign: 'center', padding: '8px 0 6px' }}>
    <div class=${shake ? 'shake' : ''} key=${shake} style=${{ minHeight: '64px', display: 'grid', placeItems: 'center' }}>
      ${held.length ? html`<${KeyCaps} big keys=${held.join('+') + '+…'} />` : html`<${KeyCaps} big keys=${keys} />`}
    </div>
    <p class=${err ? 'tone-bad' : 'fine'} style=${{ margin: '14px 0 18px', color: err ? 'var(--red)' : '' }}>${err || 'Press the new keys. Hold Ctrl, Alt, Shift or Win with a key, or use an F key.'}</p>
    <div style=${{ display: 'flex', gap: '10px', justifyContent: 'center' }}>
      <button class="pill-btn" onClick=${() => { editCfg((c) => { c.hotkeys[h.action].keys = ''; c.hotkeys[h.action].enabled = false; }); close(); }}>Clear</button>
      <button class="pill-btn" onClick=${close}>Cancel</button>
    </div>
  </div>`;
}

function General({ enter, back, onBack }) {
  const app = useApp();
  const { view } = app;
  return html`<${Page} title="General" back=${back} onBack=${onBack} enter=${enter}>
    <${Group} head="Startup" foot="Panes starts in the tray when you sign in, and splits your displays right away if you like.">
      <${Row} icon="power" tint="var(--green)" label="Open at Login">
        <${Switch} label="Open at login" on=${view.cfg.autostart} onChange=${(on) => editCfg((c) => { c.autostart = on; })} />
      <//>
      <${Row} icon="bolt" tint="var(--orange)" label="Split When Panes Opens">
        <${Switch} label="Split when Panes opens" on=${view.cfg.start_on_launch} onChange=${(on) => editCfg((c) => { c.start_on_launch = on; })} />
      <//>
    <//>
    <${Group} head="Display" foot="Text and apps in the pieces keep the size they have on the display itself (its Windows scaling, like 125 %).">
      <${Row} icon="display" tint="var(--accent)" label="Match Display Scaling">
        <${Switch} label="Match display scaling" on=${view.cfg.match_scale} onChange=${(on) => editCfg((c) => { c.match_scale = on; })} />
      <//>
    <//>
    <${Group}>
      <${Row} icon="help" tint="var(--accent)" label="Troubleshooting" chevron onClick=${() => app.push('troubleshoot')} />
      <${Row} icon="info" tint="var(--gray)" label=${'About ' + view.app.name} chevron onClick=${() => app.push('about')} />
    <//>
    <${Group} head="Files" foot=${view.paths.config}>
      <${Row} icon="folder" tint="var(--teal)" label="Settings Folder" chevron onClick=${() => send('openFolder', { which: 'config' })} />
      <${Row} icon="doc" tint="var(--gray)" label="Logs" chevron onClick=${() => send('openFolder', { which: 'logs' })} />
    <//>
  <//>`;
}

function Troubleshoot({ enter, onBack, back }) {
  const app = useApp();
  const { view } = app;
  const [log, setLog] = useState(null);
  useEffect(() => { send('recentLog').then(setLog).catch(() => setLog([])); }, [view.service.state]);
  const copy = async () => {
    try {
      const text = await send('diagnostics');
      await navigator.clipboard.writeText(text);
      app.toast('Diagnostics copied. Paste them into your bug report.', 'ok');
    } catch (e) {
      app.toast('Could not copy: ' + e.message, 'error');
    }
  };
  const tips = [
    ['The pieces don’t appear', 'Check that the driver is installed, the split is on, its display is connected, and you use no more virtual displays than the driver takes (shown on the Splits page; often 5).'],
    ['A piece looks soft', 'Its size needed a custom resolution and none was free, so a larger size is scaled down. Use fewer different sizes.'],
    ['Screens are in the wrong place after a crash', 'Open Panes and quit it from the tray. If needed, fix the arrangement in Windows Settings › System › Display.'],
    ['Video shows black in a piece', 'Protected (DRM) video can’t be captured. Play it on a display that isn’t split.'],
    ['A Windows prompt or the sign-in box is invisible', 'Windows draws admin prompts and the lock screen on your main display. When that display is split, the main piece is a virtual screen Panes can’t show there. Type your PIN or press Alt+Y without seeing it, or make a display that isn’t split your main display in Windows Settings › System › Display.'],
  ];
  return html`<${Page} title="Troubleshooting" back=${back || 'General'} onBack=${onBack} enter=${enter}
    action=${html`<${Round} icon="copy" label="Copy diagnostics" onClick=${copy} />`}>
    <${Group} foot="Copy diagnostics puts a report on the clipboard: versions, displays, settings and the recent log. Nothing is sent anywhere.">
      <${Row} icon="chip" tint="var(--indigo)" label="Display driver" value=${view.driver.installed ? 'Installed' : 'Not installed'} />
      <${Row} icon="power" tint="var(--green)" label="Panes in the tray" value=${STATE_TEXT[view.service.state] || 'Ready'} />
      <${Row} icon="display" tint="var(--accent)" label="Displays" value=${view.displays.length} />
    <//>
    <${Group} head="Recent activity">
      <div class="log">${log == null ? 'Loading…' : log.length ? log.map((l, i) => html`<div key=${i} class=${/ ERROR /.test(l) ? 'e' : / WARN /.test(l) ? 'w' : ''}>${l.replace(/^(\S+)T(\d\d:\d\d:\d\d)\.\d+Z\s+/, '$2  ')}</div>`) : 'Nothing logged yet.'}</div>
    <//>
    <${Group} head="Common questions">
      ${tips.map(([q, a]) => html`<${Row} key=${q} label=${q} sub=${a} />`)}
    <//>
  <//>`;
}

function About({ enter, onBack, back }) {
  const { view } = useApp();
  return html`<${Page} title=${'About'} back=${back || 'General'} onBack=${onBack} enter=${enter}>
    <div class="about-hero">
      <${Logo} size=${96} />
      <h1>${view.app.name}</h1>
      <p>${view.app.tagline}</p>
      <p class="fine" style=${{ marginTop: '6px' }}>Version ${view.app.version}</p>
    </div>
    <${Group} foot="Panes is free and open source. Found a bug? Copy the diagnostics (General → Troubleshooting) and paste them into a new issue.">
      <${Row} icon="external" tint="var(--accent)" label="Panes on GitHub" sub="Source code and news" chevron onClick=${() => send('openLink', { which: 'repo' })} />
      <${Row} icon="download" tint="var(--green)" label="Check for updates" sub="Latest releases" chevron onClick=${() => send('openLink', { which: 'releases' })} />
      <${Row} icon="warning" tint="var(--orange)" label="Report a problem" sub="Open an issue on GitHub" chevron onClick=${() => send('openLink', { which: 'issues' })} />
    <//>
    <${Group} foot="Nothing leaves your computer. The only network access is the optional driver download from Parsec.">
      <${Row} icon="heart" tint="var(--pink)" label="Based on Virtual Desktop Display" sub="by Tihomir Selak · MIT License" chevron onClick=${() => send('openLink', { which: 'upstream' })} />
      <${Row} icon="chip" tint="var(--indigo)" label="Parsec Virtual Display Driver" sub="by Parsec Cloud, Inc." chevron onClick=${() => send('openLink', { which: 'driverProject' })} />
      <${Row} icon="sparkles" tint="var(--purple)" label="Preact and htm" sub="MIT and Apache 2.0 licenses" />
    <//>
  <//>`;
}

// ---- the app shell ---------------------------------------------------------------

const SECTIONS = [
  { id: 'overview', label: 'Overview', icon: 'overview', tint: 'var(--accent)' },
  { id: 'splits', label: 'Splits', icon: 'splits', tint: 'var(--indigo)' },
  { id: 'driver', label: 'Display Driver', icon: 'chip', tint: 'var(--purple)' },
  { id: 'shortcuts', label: 'Shortcuts', icon: 'command', tint: 'var(--gray)' },
  { id: 'general', label: 'General', icon: 'sliders', tint: 'var(--gray)' },
];
const STATE_TEXT = { running: 'Splitting', starting: 'Starting…', stopping: 'Stopping…', error: 'Stopped with an error', idle: 'Ready', offline: 'Not running' };
const TITLES = { overview: 'Overview', splits: 'Splits', driver: 'Display Driver', shortcuts: 'Shortcuts', general: 'General', troubleshoot: 'Troubleshooting', about: 'About' };

function App() {
  const [, force] = useState(0);
  const [toasts, setToasts] = useState([]);
  const [overlay, setOverlay] = useState(null); // { kind: 'sheet'|'actions', ... }
  const [closing, setClosing] = useState(false);
  // The hash can name a starting page (design previews): #splits/split:0
  const [stack, setStack] = useState(() => {
    const h = decodeURIComponent(location.hash.slice(1));
    return h ? h.split('/') : ['overview'];
  });
  const [enter, setEnter] = useState('fade');
  const [shake, setShake] = useState(0);
  const compact = useMedia('(max-width: 719px)');
  const view = currentView();
  const overlayRef = useRef(null);
  overlayRef.current = overlay;

  const toast = useCallback((text, tone = 'info') => {
    const id = Math.random();
    setToasts((t) => [...t.slice(-2), { id, text, tone }]);
    setTimeout(() => setToasts((t) => t.map((x) => (x.id === id ? { ...x, out: true } : x))), 2600);
    setTimeout(() => setToasts((t) => t.filter((x) => x.id !== id)), 2950);
  }, []);

  const closeOverlay = useCallback((result) => {
    const o = overlayRef.current;
    if (!o || o.closing) return;
    setOverlay({ ...o, closing: true });
    setTimeout(() => { setOverlay((cur) => (cur && cur.id === o.id ? null : cur)); if (o.resolve) o.resolve(result); }, 230);
  }, []);

  const app = useMemo(() => ({}), []);
  Object.assign(app, {
    view,
    compact,
    toast,
    push(route) { setEnter('push'); setStack((s) => [...s, route]); },
    pop() { setEnter('pop'); setStack((s) => (s.length > 1 ? s.slice(0, -1) : s)); },
    go(section) { setEnter('fade'); setStack([section]); },
    sheet(title, renderBody) {
      setOverlay({ id: Math.random(), kind: 'sheet', title, renderBody });
    },
    confirm(opts) {
      return new Promise((resolve) => setOverlay({ id: Math.random(), kind: 'actions', ...opts, resolve }));
    },
    record(h) { app.sheet(h.label, (close) => html`<${Recorder} h=${h} close=${close} />`); },
    async addSplit(displayKey) {
      try {
        const i = await send('addSplit');
        if (displayKey) {
          const d = currentView().displays.find((x) => x.key === displayKey);
          if (d) editCfg((c) => { const s = c.splits[i]; s.display_id = d.id; s.display_instance = d.instance || ''; s.name_match = d.name.startsWith('Built-in') ? '' : d.name; s.name = d.name; if (d.w > d.h) setLayout(s, 'columns'); });
        }
        if (compact) { setEnter('push'); setStack((s) => [...s.filter((r) => !r.startsWith('split:')), 'split:' + i]); }
        else { setEnter('push'); setStack(['splits', 'split:' + i]); }
      } catch (e) { toast(e.message, 'error'); }
    },
    async save() {
      try {
        const msg = await send('save');
        toast(msg, 'ok');
        return true;
      } catch (e) {
        toast(e.message, 'error');
        setShake((s) => s + 1);
        return false;
      }
    },
    async power() {
      const v = currentView();
      const info = serviceInfo(v);
      try {
        if (info.kind === 'install') { app.install(); return; }
        if (info.kind === 'check') {
          await send('recheckDriver');
          if (!currentView().driver.installed) toast('The driver is not installed yet.', 'info');
          return;
        }
        if (info.kind === 'offline') { await send('launchService'); toast('Panes is starting in the tray.', 'ok'); return; }
        if (info.kind === 'empty') { app.addSplit(); return; }
        if (info.kind === 'on') { await send('stop'); return; }
        if (v.dirty && !(await app.save())) return;
        await send('start');
      } catch (e) { toast(e.message, 'error'); }
    },
    async install() {
      const i = await app.confirm({ title: 'Install the display driver?', message: 'Panes downloads Parsec’s free, signed driver (about 0.5 MB), checks its signature and starts the installer. Windows asks for permission.', actions: [{ label: 'Download and Install', bold: true }] });
      if (i !== 0) return;
      send('installDriver').catch((e) => toast(e.message, 'error'));
    },
    async registerModes() {
      const v = currentView();
      const n = v.slots.toRegister.length;
      const i = await app.confirm({ title: `Add ${plural(n, 'resolution')}?`, message: 'Windows asks for permission once. This replaces any custom resolutions you set up in Parsec.', actions: [{ label: `Add ${plural(n, 'Resolution')}`, bold: true }] });
      if (i !== 0) return;
      send('registerModes').catch((e) => toast(e.message, 'error'));
    },
  });

  if (!(window.ipc && window.ipc.postMessage)) window.__app = app;

  useEffect(() => {
    listener = (ev) => {
      if (ev.kind === 'state') force((x) => x + 1);
      else if (ev.kind === 'toast') toast(ev.text, ev.tone);
      else if (ev.kind === 'close') {
        app.confirm({ title: 'Save your changes?', message: 'You have changes that aren’t saved yet.', actions: [{ label: 'Save and Close', bold: true }, { label: 'Close Without Saving', danger: true }] })
          .then((i) => { if (i === 0) send('close', { save: true }).catch((e) => toast(e.message, 'error')); if (i === 1) send('close', { save: false }); });
      }
    };
    send('ready').then(() => {
      const h = document.querySelector('.large-title');
      post({ cmd: 'log', level: 'info', text: `rendered "${h ? h.textContent : '?'}" (${innerWidth}x${innerHeight})` });
    }).catch(() => {});
    const key = (e) => {
      if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === 's') { e.preventDefault(); if (currentView() && currentView().dirty) app.save(); }
      if (e.key === 'Escape') {
        if (overlayRef.current) closeOverlay(null);
        else app.pop();
      }
    };
    window.addEventListener('keydown', key);
    return () => window.removeEventListener('keydown', key);
  }, []);

  // Compact mode always has Overview at the root (it holds the navigation);
  // the wide layout has the rail instead.
  useEffect(() => {
    if (compact && stack[0] !== 'overview') setStack(['overview', ...stack]);
    if (!compact && stack[0] === 'overview' && stack.length > 1) setStack(stack.slice(1));
  }, [compact]);

  // Relative times ("on for 5 minutes") stay fresh.
  useEffect(() => {
    const t = setInterval(() => force((x) => x + 1), 30000);
    return () => clearInterval(t);
  }, []);

  // A split that disappears (deleted) must not stay on the stack.
  useEffect(() => {
    if (!view) return;
    const bad = stack.findIndex((r) => r.startsWith('split:') && !view.cfg.splits[+r.slice(6)]);
    if (bad >= 0) setStack(stack.slice(0, bad).length ? stack.slice(0, bad) : ['splits']);
  });

  if (!view) return html`<div></div>`;

  const top = stack[stack.length - 1];
  const prev = stack.length > 1 ? stack[stack.length - 2] : null;
  const backLabel = prev ? (prev.startsWith('split:') ? view.splits[+prev.slice(6)]?.title : (compact && prev === 'overview' ? view.app.name : TITLES[prev])) : null;
  const pageProps = { key: stack.join('/'), enter, back: backLabel, onBack: app.pop, compact };
  let page;
  if (top === 'overview') page = html`<${Overview} ...${pageProps} />`;
  else if (top === 'splits') page = html`<${Splits} ...${pageProps} />`;
  else if (top.startsWith('split:')) page = html`<${SplitDetail} ...${pageProps} index=${+top.slice(6)} />`;
  else if (top === 'driver') page = html`<${Driver} ...${pageProps} />`;
  else if (top === 'shortcuts') page = html`<${Shortcuts} ...${pageProps} />`;
  else if (top === 'general') page = html`<${General} ...${pageProps} />`;
  else if (top === 'troubleshoot') page = html`<${Troubleshoot} ...${pageProps} />`;
  else if (top === 'about') page = html`<${About} ...${pageProps} />`;

  const svc = view.service;
  const dotClass = svc.state === 'running' ? 'on' : svc.state === 'starting' || svc.state === 'stopping' ? 'busy' : svc.state === 'error' ? 'bad' : '';
  const svcText = STATE_TEXT[svc.state] || 'Ready';
  const driverBadge = !view.driver.installed || view.slots.needsWrite ? '!' : null;

  // Switching between compact and wide keeps the place.
  const section = stack[0] === 'overview' && stack.length > 1 && !compact ? stack[1] : stack[0];

  return html`<${Ctx.Provider} value=${app}>
    <div class=${'shell' + (compact ? ' compact' : '')}>
      ${!compact && html`<nav class="rail" aria-label="Sections">
        <div class="rail-brand"><${Logo} size=${28} /><b>${view.app.name}</b></div>
        ${SECTIONS.map((s) => html`<button key=${s.id} class=${'rail-item' + (section === s.id ? ' on' : '')} onClick=${() => app.go(s.id)} aria-current=${section === s.id}>
          <${Tile} icon=${s.icon} tint=${s.tint} />
          <span class="rail-label">${s.label}</span>
          ${s.id === 'driver' && driverBadge && html`<span class="rail-badge">${driverBadge}</span>`}
          ${s.id === 'splits' && view.cfg.splits.length > 0 && html`<span class="fine">${view.cfg.splits.length}</span>`}
        </button>`)}
        <div class="rail-foot"><span class="status-pill"><span class=${'dot ' + dotClass}></span>${svcText}</span></div>
      </nav>`}
      <main class="main">
        ${page}
        <${SaveBar} view=${view} shakeKey=${shake} onSave=${() => app.save()} onDiscard=${() => send('discard')} />
      </main>
    </div>
    ${overlay && overlay.kind === 'sheet' && html`<${Sheet} key=${overlay.id} title=${overlay.title} closing=${overlay.closing} onClose=${() => closeOverlay(null)}>
      ${overlay.renderBody(() => closeOverlay(null))}
    <//>`}
    ${overlay && overlay.kind === 'actions' && html`<${ActionSheet} key=${overlay.id} title=${overlay.title} message=${overlay.message} actions=${overlay.actions}
      closing=${overlay.closing} onPick=${(i) => closeOverlay(i)} />`}
    <${Toasts} items=${toasts} />
  <//>`;
}

render(html`<${App} />`, document.getElementById('app'));

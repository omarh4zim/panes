// Stand-in host for design previews in a plain browser (never shipped: the
// exe only serves the files listed in src/settings/assets.rs).
//
// URL: index.html?s=<scenario>&theme=<dark|light>#<route>/<route>
// Scenarios: fresh, ready, needs, running, error, offline, ultrawide.

const BUILTIN = [[4096, 2160], [3840, 2160], [3840, 1600], [3840, 1080], [3440, 1440], [3240, 2160], [3200, 1800], [3000, 2000], [2880, 1800], [2880, 1620], [2736, 1824], [2560, 1600], [2560, 1440], [2560, 1080], [2496, 1664], [2256, 1504], [2048, 1152], [1920, 1200], [1920, 1080], [1800, 1200], [1680, 1050], [1600, 1200], [1600, 900], [1440, 900], [1366, 768], [1280, 800], [1280, 720]];
const clone = (x) => JSON.parse(JSON.stringify(x));

const LAPTOP = { key: '98524:0:265988', name: 'Built-in Display', id: 'LGD0590', x: 0, y: 0, w: 1920, h: 1080, primary: true };
const DELL = { key: '98524:0:198171', name: 'DELL P2219H', id: 'DELA115', x: 1920, y: 0, w: 1080, h: 1920, primary: false };
const WIDE = { key: '1:0:7', name: 'LG ULTRAWIDE', id: 'GSM7714', x: -3440, y: -200, w: 3440, h: 1440, primary: false };

function split(over) {
  return Object.assign({
    name: 'Built-in Display', enabled: true, auto_on_connect: true, display_id: 'LGD0590', name_match: '',
    layout: 'columns', columns: 2, rows: 1, ratios_x: [], ratios_y: [], order: [0, 1], main_piece: 0, refresh_hz: 60,
  }, over);
}

function baseCfg() {
  return {
    version: 2, autostart: false, start_on_launch: true, match_scale: true,
    hotkeys: {
      enabled: true,
      toggle_all: { keys: 'Ctrl+Alt+S', enabled: true },
      cycle_order: { keys: 'Ctrl+Alt+W', enabled: true },
      open_settings: { keys: 'Ctrl+Alt+D', enabled: false },
    },
    splits: [],
  };
}

function scenario(name) {
  const st = {
    displays: [clone(LAPTOP), clone(DELL)],
    cfg: baseCfg(),
    driver: { installed: true, version: 45 },
    registered: ['960x1080@60'],
    service: { running: true, state: 'idle', message: '', since: 0 },
    install: { state: 'idle', text: '' },
    register: { state: 'idle', text: '' },
    firstRun: false,
    seq: 0,
  };
  if (name === 'fresh') {
    st.driver = { installed: false, version: null };
    st.registered = [];
    st.service = { running: false, state: 'offline', message: '', since: 0 };
    st.firstRun = true;
  } else {
    st.cfg.splits.push(split());
  }
  if (name === 'needs') {
    st.cfg.splits[0] = split({ layout: 'custom', ratios_x: [2 / 3, 1 / 3], ratios_y: [1], order: [] });
  }
  if (name === 'running') st.service = { running: true, state: 'running', message: '1 split(s) running', since: Date.now() / 1000 - 1460 };
  if (name === 'error') st.service = { running: true, state: 'error', message: 'Windows attached a virtual display as a copy of another one.', since: 0 };
  if (name === 'offline') st.service = { running: false, state: 'offline', message: '', since: 0 };
  if (name === 'ultrawide') {
    st.displays.unshift(clone(WIDE));
    st.cfg.splits.push(split({ name: 'LG ULTRAWIDE', display_id: 'GSM7714', name_match: 'LG ULTRAWIDE', layout: 'custom', ratios_x: [0.25, 0.5, 0.25], ratios_y: [1], order: [] }));
  }
  for (const sc of st.cfg.splits) sc.order = repair(sc.order, dimsOf(sc)[0] * dimsOf(sc)[1]);
  st.saved = clone(st.cfg);
  return st;
}

const even = (x) => Math.round(x / 2) * 2;
function axis(total, fr) {
  const n = fr.length;
  const b = [0];
  let cum = 0;
  for (let i = 0; i < n - 1; i++) {
    cum += fr[i];
    const prev = b[b.length - 1];
    const lo = prev + 1, hi = Math.max(total - (n - 1 - i), lo);
    b.push(Math.min(Math.max(even(total * cum), lo), hi));
  }
  b.push(total);
  return b;
}
function dimsOf(sc) {
  const c = (v) => Math.min(Math.max(v || 1, 1), 8);
  if (sc.layout === 'columns') return [c(sc.columns), 1];
  if (sc.layout === 'rows') return [1, c(sc.rows)];
  if (sc.layout === 'grid') return [c(sc.columns), c(sc.rows)];
  return [c(sc.ratios_x.length || 1), c(sc.ratios_y.length || 1)];
}
function fr(sc) {
  const [nx, ny] = dimsOf(sc);
  const eq = (n) => Array(n).fill(1 / n);
  if (sc.layout !== 'custom') return [eq(nx), eq(ny)];
  const norm = (r, n) => (r.length ? r.map((x) => x / r.reduce((a, b) => a + b, 0)) : eq(n));
  return [norm(sc.ratios_x, nx), norm(sc.ratios_y, ny)];
}
function repair(order, n) {
  const ok = order && order.length === n && new Set(order).size === n && order.every((c) => c >= 0 && c < n);
  return ok ? order.slice() : Array.from({ length: n }, (_, i) => i);
}
function resolve(st, sc) {
  return st.displays.find((d) => sc.display_id && d.id.toLowerCase() === sc.display_id.toLowerCase())
    || st.displays.find((d) => sc.name_match && d.name.toLowerCase().includes(sc.name_match.toLowerCase()));
}

function build(st) {
  const needed = [];
  const splits = st.cfg.splits.map((sc, i) => {
    sc.order = repair(sc.order, dimsOf(sc)[0] * dimsOf(sc)[1]);
    const d = resolve(st, sc);
    let pieces = [];
    if (d) {
      const [fx, fy] = fr(sc);
      const bx = axis(d.w, fx), by = axis(d.h, fy);
      const cells = [];
      for (let r = 0; r < fy.length; r++) for (let c = 0; c < fx.length; c++) cells.push({ x: bx[c], y: by[r], w: bx[c + 1] - bx[c], h: by[r + 1] - by[r] });
      const mainV = sc.order.indexOf(Math.min(sc.main_piece, cells.length - 1));
      pieces = sc.order.map((cell, v) => {
        const p = cells[cell];
        const mode = `${p.w}x${p.h}@${sc.refresh_hz}`;
        const builtin = sc.refresh_hz === 60 && BUILTIN.some(([w, h]) => w === p.w && h === p.h);
        const status = builtin ? 'builtin' : st.registered.includes(mode) ? 'registered' : 'needs';
        if (sc.enabled && !needed.includes(mode)) needed.push(mode);
        return { index: v, cell, ...p, mode, status, fallback: null, main: d.primary && v === mainV };
      });
    }
    const running = st.service.state === 'running' && sc.enabled && !!d;
    return {
      index: i, title: sc.name.trim() || `Split ${i + 1}`, displayKey: d ? d.key : null,
      displayName: d ? d.name : sc.name_match || sc.display_id, connected: !!d, size: d ? [d.w, d.h] : null,
      primary: !!(d && d.primary), running, pieces, needsSetup: pieces.some((p) => p.status === 'needs'),
    };
  });
  const builtin = needed.filter((m) => { const [w, h] = m.split('@')[0].split('x').map(Number); return m.endsWith('@60') && BUILTIN.some(([a, b]) => a === w && b === h); });
  const ready = needed.filter((m) => st.registered.includes(m));
  const toRegister = needed.filter((m) => !builtin.includes(m) && !ready.includes(m));
  const errors = [];
  const total = st.cfg.splits.filter((s) => s.enabled).reduce((a, s) => { const [x, y] = dimsOf(s); return a + x * y; }, 0);
  if (total > 8) errors.push(`The enabled splits need ${total} virtual displays; the driver supports at most 8.`);
  return {
    app: { name: 'Panes', tagline: 'One screen. Many displays.', version: '1.0.0' },
    seq: st.seq,
    firstRun: st.firstRun,
    cfg: st.cfg,
    dirty: JSON.stringify(st.cfg) !== JSON.stringify(st.saved),
    errors,
    displays: st.displays.map((d) => ({ ...d, split: st.cfg.splits.findIndex((sc) => resolve(st, sc) === d) < 0 ? null : st.cfg.splits.findIndex((sc) => resolve(st, sc) === d), running: st.service.state === 'running' && st.cfg.splits.some((sc) => sc.enabled && resolve(st, sc) === d) })),
    splits,
    totalPieces: total,
    maxPieces: 8,
    service: st.service,
    driver: st.driver,
    slots: { used: st.registered.length, max: 5, needed, builtin, ready, toRegister, overflow: [], registered: st.registered, needsWrite: toRegister.length > 0 },
    install: st.install,
    register: st.register,
    hotkeys: [
      ['toggle_all', 'Start or stop'], ['cycle_order', 'Rotate pieces'], ['open_settings', 'Open Panes'],
    ].map(([action, label]) => {
      const b = st.cfg.hotkeys[action];
      const on = st.cfg.hotkeys.enabled && b.enabled;
      return { action, label, keys: b.keys, enabled: b.enabled, live: !st.service.running ? 'Panes isn’t running' : on ? 'Ready' : 'Off', tone: !st.service.running ? 'muted' : on ? 'ok' : 'muted' };
    }),
    autostartActual: st.cfg.autostart,
    paths: { config: 'C:\\Users\\you\\AppData\\Roaming\\Panes\\config.toml', logs: 'C:\\Users\\you\\AppData\\Roaming\\Panes\\logs' },
  };
}

const LOG = [
  '2026-10-24T10:35:35.290805Z  INFO panes::session: before:  \\\\.\\DISPLAY1 Rect { x: 0, y: 0, w: 1920, h: 1080 }',
  '2026-10-24T10:35:35.290859Z  INFO panes::session: step 1: adding 2 virtual displays',
  '2026-10-24T10:35:38.893192Z  INFO panes::displays: new virtual displays: 2',
  '2026-10-24T10:35:39.603955Z  INFO panes::session: applying layout',
  '2026-10-24T10:35:41.413161Z  INFO panes::session: session running: 1 split(s), 2 virtual display(s)',
  '2026-10-24T10:37:30.596024Z  WARN panes::session: example warning line',
  '2026-10-24T10:37:34.114005Z ERROR panes::session_worker: example error line',
];

export async function install(deliver) {
  const q = new URLSearchParams(location.search);
  const theme = q.get('theme');
  if (theme) document.documentElement.dataset.theme = theme;
  if (q.get('s') === 'real') {
    // A view captured from the real app (PANES_SELFTEST writes it), copied
    // to dev/real-view.json: read-only preview of real data.
    const view = await (await fetch('dev/real-view.json')).json();
    window.__panesMock = (text) => {
      const m = JSON.parse(text);
      setTimeout(() => {
        deliver({ type: 'state', view });
        deliver({ type: 'reply', id: m.id, ok: true, data: m.cmd === 'recentLog' ? [] : null });
      }, 5);
    };
    return;
  }
  const st = scenario(q.get('s') || 'ready');
  const push = () => deliver({ type: 'state', view: clone(build(st)) });
  window.__panesMock = (text) => {
    const m = JSON.parse(text);
    setTimeout(() => {
      let data = null, err = null;
      switch (m.cmd) {
        case 'draft': st.cfg = m.cfg; st.seq = Math.max(st.seq, m.seq || 0); break;
        case 'save': if (build(st).errors.length) err = build(st).errors[0]; else { st.saved = clone(st.cfg); data = 'Saved.'; } break;
        case 'discard': st.cfg = clone(st.saved); break;
        case 'addSplit': {
          const used = st.cfg.splits.map((sc) => resolve(st, sc));
          const d = st.displays.find((x) => !used.includes(x));
          st.cfg.splits.push(split(d ? { name: d.name, display_id: d.id, name_match: d.name.startsWith('Built-in') ? '' : d.name, layout: d.w > d.h ? 'columns' : 'rows', columns: d.w > d.h ? 2 : 1, rows: d.w > d.h ? 1 : 2 } : { name: `Split ${st.cfg.splits.length + 1}`, display_id: '' }));
          data = st.cfg.splits.length - 1;
          break;
        }
        case 'start': st.service = { running: true, state: 'running', message: '', since: Date.now() / 1000 }; break;
        case 'stop': st.service = { running: true, state: 'idle', message: '', since: 0 }; break;
        case 'launchService': st.service = { running: true, state: 'idle', message: '', since: 0 }; break;
        case 'installDriver': st.install = { state: 'working', text: 'Downloading…' }; break;
        case 'registerModes': st.register = { state: 'working', text: 'Waiting for the Windows prompt…' }; break;
        case 'setHotkey': {
          const k = { KeyS: 'S', KeyW: 'W', KeyD: 'D', F9: 'F9' }[m.code] || m.code.replace(/^Key|^Digit/, '');
          const mods = [m.ctrl && 'Ctrl', m.alt && 'Alt', m.shift && 'Shift', m.win && 'Win'].filter(Boolean);
          if (!mods.length && !/^F\d+$/.test(k)) err = 'Hold Ctrl, Alt, Shift or Win with the key.';
          else { data = [...mods, k].join('+'); st.cfg.hotkeys[m.action].keys = data; st.cfg.hotkeys[m.action].enabled = true; }
          break;
        }
        case 'diagnostics': data = 'Panes 1.0.0 (preview)'; break;
        case 'recentLog': data = LOG; break;
        default: break;
      }
      push();
      deliver({ type: 'reply', id: m.id, ok: !err, data, error: err });
    }, 5);
  };
  // Optional scripted action for previews: ?do=record | sheet | delete | close
  const act = q.get('do');
  if (act) {
    setTimeout(() => {
      const app = window.__app;
      if (!app) return;
      const v = build(st);
      if (act === 'record') app.record(v.hotkeys[0]);
      if (act === 'close') deliver({ type: 'closeRequested' });
      if (act === 'toast') app.toast('Saved.', 'ok');
      if (act === 'edit') { st.cfg.splits[0].enabled = false; push(); }
      if (act.startsWith('click:')) {
        // Click the first row or button whose label is exactly this text.
        const text = act.slice(6);
        const hit = [...document.querySelectorAll('.row-label, button, .num')]
          .find((el) => el.textContent.trim() === text);
        const target = hit && (hit.closest('[role="button"], button, .pane') || hit);
        if (target) target.click();
      }
    }, 400);
  }
}

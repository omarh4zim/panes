// Motion: spring curves for CSS, and the drag-to-dismiss gesture of sheets.

// A damped spring from 0 to 1, sampled into a CSS `linear()` easing.
// Returns { easing, ms } where `ms` is the time the spring takes to settle.
export function spring({ stiffness = 220, damping = 22, mass = 1 } = {}) {
  const w0 = Math.sqrt(stiffness / mass);
  const zeta = damping / (2 * Math.sqrt(stiffness * mass));
  const at = (t) => {
    if (zeta < 1) {
      const wd = w0 * Math.sqrt(1 - zeta * zeta);
      return 1 - Math.exp(-zeta * w0 * t) * (Math.cos(wd * t) + (zeta * w0 / wd) * Math.sin(wd * t));
    }
    return 1 - Math.exp(-w0 * t) * (1 + w0 * t);
  };
  // Settle time: the last moment the curve is more than 0.1 % away from 1.
  let end = 0;
  for (let t = 0; t < 4; t += 0.004) {
    if (Math.abs(at(t) - 1) > 0.001) end = t;
  }
  end = Math.max(end, 0.12);
  const n = 48;
  const pts = [];
  for (let i = 0; i <= n; i++) pts.push(+at((end * i) / n).toFixed(4));
  pts[n] = 1;
  return { easing: `linear(${pts.join(', ')})`, ms: Math.round(end * 1000) };
}

// Publish the springs as CSS custom properties.
export function installSprings(root = document.documentElement) {
  const set = (name, s) => {
    root.style.setProperty(`--${name}`, s.easing);
    root.style.setProperty(`--${name}-ms`, `${s.ms}ms`);
  };
  set('spring', spring({ stiffness: 260, damping: 24 }));       // lively, a hint of overshoot
  set('spring-soft', spring({ stiffness: 170, damping: 26 }));  // calm, no visible overshoot
  set('spring-snappy', spring({ stiffness: 520, damping: 34 }));
}

// Drag a sheet down to dismiss it. `el` moves with the pointer; letting go
// far or fast enough calls `onDismiss`, otherwise it springs back.
export function dragToDismiss(handle, el, onDismiss) {
  let startY = 0, lastY = 0, lastT = 0, v = 0, dragging = false;
  const down = (e) => {
    if (e.button !== 0) return;
    dragging = true;
    startY = lastY = e.clientY;
    lastT = performance.now();
    v = 0;
    el.style.transition = 'none';
    handle.setPointerCapture(e.pointerId);
  };
  const move = (e) => {
    if (!dragging) return;
    const now = performance.now();
    const dy = e.clientY - startY;
    v = (e.clientY - lastY) / Math.max(1, now - lastT);
    lastY = e.clientY;
    lastT = now;
    // Rubber band when pulled up.
    const y = dy < 0 ? -Math.sqrt(-dy) * 2 : dy;
    el.style.transform = `translateY(${y}px)`;
  };
  const up = () => {
    if (!dragging) return;
    dragging = false;
    const dy = lastY - startY;
    el.style.transition = '';
    if (dy > el.offsetHeight * 0.3 || v > 0.6) {
      onDismiss();
    } else {
      el.style.transform = '';
    }
  };
  handle.addEventListener('pointerdown', down);
  handle.addEventListener('pointermove', move);
  handle.addEventListener('pointerup', up);
  handle.addEventListener('pointercancel', up);
  return () => {
    handle.removeEventListener('pointerdown', down);
    handle.removeEventListener('pointermove', move);
    handle.removeEventListener('pointerup', up);
    handle.removeEventListener('pointercancel', up);
  };
}

/* ── dockfill.js — one shared, oversized selection fill for the action dock ──
   The dock keeps a single accent layer instead of a fill per button. It lives
   inside #details-actions, above the buttons' own surfaces and below their
   labels (the button content carries z-index 2 in style.css), so the fill can
   travel from one control to the next without ever disappearing.

   Focus comes from the two places the dock already has:
     • the controller / arrow-key cursor (.dock-focus, set by library.js), and
     • real DOM focus the browser marks as :focus-visible (Tab, Shift+Tab).
   A pointer hover never touches the layer.

   Motion is a small damped spring on position and size (≈300 ms, about 2%
   overshoot). The loop only runs while the layer is settling, and layout is
   only read when the target changes, the dock resizes or it scrolls. */

const HOST_ID = 'details-actions';
const BUTTON_SELECTOR = '.action-dock-btn';

/* The layer is deliberately larger than the control it marks. Four pixels
   stays inside the bar's own 6px padding, so the dock's silhouette, width,
   height and radius are untouched. */
const OVERSCALE = 4;

const KEYS = ['x', 'y', 'w', 'h'];

/* Damped spring: k = 420, c = 32, m = 1 → ω ≈ 20.5 rad/s, ζ ≈ 0.78.
   It settles in about 300 ms with a slight overshoot and no visible ringing. */
const STIFFNESS = 420;
const DAMPING = 32;
const MASS = 1;
const REST_DISTANCE = 0.35;      // px
const REST_VELOCITY = 4;         // px/s
const MAX_STEP = 1 / 30;         // s, keeps the integrator stable on a slow frame

let host = null;
let layer = null;
let observer = null;

/* The element the dock cursor is on (controller / arrow keys). */
let dockTarget = null;
/* The element the layer is currently following, from either source. */
let target = null;

const box = { x: 0, y: 0, w: 0, h: 0 };
const goal = { x: 0, y: 0, w: 0, h: 0 };
const velocity = { x: 0, y: 0, w: 0, h: 0 };

let visible = false;
let frame = 0;
let lastTs = 0;
let refreshFrame = 0;
let refreshSnap = false;

function ensure() {
  if (host && layer) return true;
  host = document.getElementById(HOST_ID);
  layer = host?.querySelector('.dock-focus-fill') || null;
  if (!host || !layer) {
    host = null;
    layer = null;
    return false;
  }
  install();
  return true;
}

function install() {
  document.addEventListener('focusin', onFocusIn);
  document.addEventListener('focusout', onFocusOut);
  window.addEventListener('resize', () => requestRefresh(true), { passive: true });
  // The dock scrolls horizontally on narrow windows; the fill has to move with
  // its content instead of lagging behind.
  host.addEventListener('scroll', () => requestRefresh(true), { passive: true });
  if (typeof ResizeObserver === 'function') {
    observer = new ResizeObserver(() => requestRefresh(true));
    observer.observe(host);
    host.querySelectorAll(BUTTON_SELECTOR).forEach((button) => observer.observe(button));
  }
}

/* ── Focus sources ────────────────────────────────────────────────────────── */

function onFocusIn(event) {
  // The controller cursor owns the layer while it is set.
  if (dockTarget) return;
  const el = event.target?.closest?.(BUTTON_SELECTOR);
  if (!el || !host.contains(el)) return;
  if (el.matches(':focus-visible')) reveal(el);
  else hideLayer();
}

function onFocusOut() {
  if (dockTarget) return;
  requestAnimationFrame(() => {
    if (dockTarget) return;
    if (!domFocusTarget()) hideLayer();
  });
}

function domFocusTarget() {
  if (!host) return null;
  const el = document.activeElement;
  if (!el || !host.contains(el) || !el.matches(BUTTON_SELECTOR)) return null;
  if (!el.matches(':focus-visible')) return null;
  return el.offsetParent !== null ? el : null;
}

/* ── Public API — used by library.js for the .dock-focus cursor ───────────── */

export function showDockFill(el) {
  if (!el || !ensure()) return;
  dockTarget = el;
  reveal(el);
}

export function hideDockFill() {
  dockTarget = null;
  const focused = domFocusTarget();
  if (focused) reveal(focused);
  else hideLayer();
}

/* ── Placement ───────────────────────────────────────────────────────────── */

function measure(el) {
  if (!host || !el.isConnected) return null;
  const hostRect = host.getBoundingClientRect();
  const rect = el.getBoundingClientRect();
  if (!rect.width || !rect.height) return null;
  return {
    x: rect.left - hostRect.left - host.clientLeft + host.scrollLeft - OVERSCALE,
    y: rect.top - hostRect.top - host.clientTop + host.scrollTop - OVERSCALE,
    w: rect.width + OVERSCALE * 2,
    h: rect.height + OVERSCALE * 2,
  };
}

function reveal(el) {
  if (!ensure()) return;
  const next = measure(el);
  if (!next) {
    hideLayer();
    return;
  }
  target = el;
  assign(goal, next);

  if (!visible) {
    // First appearance: land on the control, then fade in. There is no travel
    // from a stale position, and no flash at the dock's origin.
    snapTo(next);
    setVisible(true);
    return;
  }
  if (reducedMotion()) {
    snapTo(next);
    return;
  }
  startMotion();
}

function hideLayer() {
  target = null;
  stopMotion();
  setVisible(false);
}

function setVisible(on) {
  visible = on;
  if (!layer) return;
  layer.classList.toggle('visible', on);
}

/* ── Spring ──────────────────────────────────────────────────────────────── */

function reducedMotion() {
  const wants = window.matchMedia?.('(prefers-reduced-motion: reduce)').matches;
  return Boolean(wants) && !document.body.classList.contains('force-motion');
}

function assign(to, from) {
  for (const key of KEYS) to[key] = from[key];
}

function snapTo(next) {
  stopMotion();
  assign(box, next);
  assign(velocity, { x: 0, y: 0, w: 0, h: 0 });
  apply();
}

function startMotion() {
  if (!frame) {
    lastTs = 0;
    frame = requestAnimationFrame(step);
  }
}

function stopMotion() {
  if (frame) cancelAnimationFrame(frame);
  frame = 0;
}

function step(ts) {
  frame = 0;
  const elapsed = lastTs ? (ts - lastTs) / 1000 : 1 / 60;
  lastTs = ts;
  const dt = Math.min(Math.max(elapsed, 1 / 240), MAX_STEP);

  let settled = true;
  for (const key of KEYS) {
    const displacement = box[key] - goal[key];
    const accel = (-STIFFNESS * displacement - DAMPING * velocity[key]) / MASS;
    velocity[key] += accel * dt;
    box[key] += velocity[key] * dt;
    if (Math.abs(box[key] - goal[key]) > REST_DISTANCE
      || Math.abs(velocity[key]) > REST_VELOCITY) settled = false;
  }
  apply();

  if (!settled) {
    frame = requestAnimationFrame(step);
    return;
  }
  assign(box, goal);
  assign(velocity, { x: 0, y: 0, w: 0, h: 0 });
  apply();
}

function apply() {
  if (!layer) return;
  layer.style.width = `${box.w.toFixed(2)}px`;
  layer.style.height = `${box.h.toFixed(2)}px`;
  layer.style.transform = `translate3d(${box.x.toFixed(2)}px, ${box.y.toFixed(2)}px, 0)`;
}

/* ── Layout changes ──────────────────────────────────────────────────────── */

function requestRefresh(snap) {
  refreshSnap = refreshSnap || snap;
  if (refreshFrame) return;
  refreshFrame = requestAnimationFrame(() => {
    refreshFrame = 0;
    const shouldSnap = refreshSnap;
    refreshSnap = false;
    if (!target) return;
    if (!target.isConnected || target.offsetParent === null) {
      hideLayer();
      return;
    }
    const next = measure(target);
    if (!next) {
      hideLayer();
      return;
    }
    assign(goal, next);
    if (shouldSnap || reducedMotion()) snapTo(next);
    else startMotion();
  });
}

/* Called once from the app's boot, so Tab focus gets the same indicator before
   any controller input. The module itself stays inert when imported outside a
   document (the tests import the navigation modules in Node). */
export function initDockFocusFill() {
  if (typeof document === 'undefined') return false;
  return ensure();
}

/* ── pagescroll.js — the shared scroll behaviour of the full-page screens ────
   Statistics, Add game and Settings are one shell: a fixed header, ONE
   scrollable content region marked `data-scroll`, and a fixed footer bar.
   This module is the only code that moves that region, so the controller, the
   keyboard and the mouse can never disagree about where the page is.

   It also publishes the app's UI scale. `--ui-scale` is the single number every
   page-screen size in tokens.css is multiplied by, so the pages scale as a
   whole instead of through per-rule font-size overrides.

   The right stick is read by the one existing poll loop in gamepad.js, which
   hands the frame delta and the stick's vertical axis to scrollFromStick().
   There is deliberately no second requestAnimationFrame poller here. */
import { getActiveModalScope } from './navigation.js';

/* Standard gamepad mapping: axes[3] is the right stick's vertical axis. */
const DEADZONE = 0.18;
const CURVE = 1.6;
/* Pixels per second at --ui-scale: 1, so the speed follows the page scale. */
const SPEED_1080 = 1400;
/* How long the scrollbar stays visible after the last movement. */
const FADE_MS = 1000;
/* The share of a screen one PageUp/PageDown moves. */
const PAGE_STEP = 0.85;

/* ── UI scale ───────────────────────────────────────────────────────────────
   Derived from the CSS viewport, so a Windows display scale of 125% or 150%
   simply reports a smaller viewport and the pages shrink with it — the layout
   is never fighting the DPI setting, and nothing is compensated twice. */
export function uiScale() {
  const raw = Math.min(window.innerHeight / 1080, window.innerWidth / 1920);
  return Math.min(1.2, Math.max(0.86, raw));
}

function publishScale() {
  document.documentElement.style.setProperty('--ui-scale', uiScale().toFixed(4));
}

/* ── The scroll region ──────────────────────────────────────────────────────
   The region that contains the focused control wins, so a page with more than
   one scrolling area (the Statistics game list beside its charts, for example)
   always scrolls what the user is actually in; otherwise it is the region of
   the page that is on screen. */
export function activeScrollEl() {
  const focused = document.activeElement;
  const inside = focused && focused.closest ? focused.closest('[data-scroll]') : null;
  if (inside) return inside;
  const page = document.querySelector('#page-host .page:not(.hidden)');
  return page ? page.querySelector('[data-scroll]') : null;
}

function clamp(v, min, max) {
  return Math.min(max, Math.max(min, v));
}

function maxScroll(el) {
  return Math.max(0, el.scrollHeight - el.clientHeight);
}

/* A native <select> list is drawn by the OS and owns the stick while it is
   open; a dialog owns all input while it is up. */
function stickCaptured() {
  const active = document.activeElement;
  if (active && active.tagName === 'SELECT') return true;
  return !!getActiveModalScope();
}

/* ── The scrollbar thumb ────────────────────────────────────────────────────
   One 4px thumb, drawn outside the scroll region so it can fade without
   affecting layout. It follows the region it belongs to and disappears a
   second after the scroll stops. */
let thumb = null;
let fadeTimer = null;

function ensureThumb() {
  if (thumb && thumb.isConnected) return thumb;
  thumb = document.createElement('div');
  thumb.className = 'page-scrollthumb';
  thumb.setAttribute('aria-hidden', 'true');
  document.body.appendChild(thumb);
  return thumb;
}

function paintThumb(el, visible) {
  const t = ensureThumb();
  const track = el.getBoundingClientRect();
  const room = maxScroll(el);
  if (!visible || room <= 0 || track.height <= 0) {
    t.style.opacity = '0';
    return;
  }
  const ratio = el.clientHeight / el.scrollHeight;
  const h = Math.max(28, Math.round(track.height * ratio));
  const top = track.top + (el.scrollTop / room) * (track.height - h);
  t.style.height = `${h}px`;
  t.style.transform = `translate3d(${Math.round(track.right - 12)}px, ${Math.round(top)}px, 0)`;
  t.style.opacity = '1';
}

/* Called by every scroll source: the stick, the wheel, a key, the thumb drag. */
function markScrolling(el) {
  paintThumb(el, true);
  if (fadeTimer) clearTimeout(fadeTimer);
  fadeTimer = setTimeout(() => {
    fadeTimer = null;
    if (thumb) thumb.style.opacity = '0';
  }, FADE_MS);
}

/* ── Right stick ────────────────────────────────────────────────────────────
   v = sign * ((|a| - dz) / (1 - dz)) ^ 1.6, then v * 1400 px/s * the frame
   delta, so the speed is the same at any frame rate. Stick up scrolls up. */
export function scrollFromStick(dt, axis) {
  if (!Number.isFinite(dt) || dt <= 0) return false;
  const a = Math.abs(axis || 0);
  if (a <= DEADZONE) return false;
  const el = activeScrollEl();
  if (!el || maxScroll(el) <= 0) return false;
  if (stickCaptured()) return false;
  const v = Math.sign(axis) * Math.pow((a - DEADZONE) / (1 - DEADZONE), CURVE);
  const before = el.scrollTop;
  el.scrollTop = clamp(before + v * SPEED_1080 * uiScale() * dt, 0, maxScroll(el));
  if (el.scrollTop !== before) markScrolling(el);
  return true;
}

/* ── Keyboard parity ────────────────────────────────────────────────────────
   Wheel scrolling is the browser's own (the region is simply overflow-y:auto).
   The keys are handled here so Home/End/PageUp/PageDown/Space behave the same
   way on every page screen, and the scroll never chains on to the window. */
function reduceMotion() {
  return !!window.matchMedia?.('(prefers-reduced-motion: reduce)').matches;
}

function isTextEntry(el) {
  if (!el) return false;
  if (el.isContentEditable) return true;
  const tag = el.tagName;
  if (tag === 'TEXTAREA') return true;
  if (tag !== 'INPUT') return false;
  return !['checkbox', 'radio', 'button', 'submit', 'reset', 'range', 'color', 'file'].includes(el.type);
}

function onKeyDown(e) {
  if (e.defaultPrevented || e.ctrlKey || e.altKey || e.metaKey) return;
  const el = activeScrollEl();
  if (!el || maxScroll(el) <= 0) return;
  /* A field being typed into keeps its own keys. */
  if (isTextEntry(document.activeElement)) return;

  const step = el.clientHeight * PAGE_STEP;
  const smooth = reduceMotion() ? 'auto' : 'smooth';
  let handled = true;
  switch (e.key) {
    case 'PageDown':
      el.scrollBy({ top: step, behavior: smooth });
      break;
    case 'PageUp':
      el.scrollBy({ top: -step, behavior: smooth });
      break;
    case 'Home':
      el.scrollTo({ top: 0, behavior: smooth });
      break;
    case 'End':
      el.scrollTo({ top: maxScroll(el), behavior: smooth });
      break;
    case ' ':
    case 'Spacebar':
      /* Space only scrolls while no text field has focus — and it is never
         allowed to reach the library underneath a page screen. */
      el.scrollBy({ top: step, behavior: smooth });
      break;
    default:
      handled = false;
  }
  if (!handled) return;
  e.preventDefault();
  /* The app's own capture handler must not also act on the key. */
  e.stopImmediatePropagation();
  markScrolling(el);
}

/* ── Wiring ────────────────────────────────────────────────────────────────*/
export function initPageScreens() {
  publishScale();
  /* Published immediately, not on a frame: a window that is being resized is
     often a window whose frames are throttled, and the token must still be
     right the moment the layout is measured. */
  const republish = () => {
    publishScale();
    const el = activeScrollEl();
    if (el && fadeTimer) paintThumb(el, true);
  };
  window.addEventListener('resize', republish, { passive: true });
  /* A display-scale change (moving to another monitor) does not always resize
     the window: the media query fires with it. */
  try {
    window.matchMedia(`(resolution: ${window.devicePixelRatio}dppx)`)
      .addEventListener('change', republish);
  } catch { /* older WebViews: resize alone is enough */ }

  /* Any scroll of a page region keeps the thumb up while it moves. */
  document.addEventListener('scroll', (e) => {
    const el = e.target;
    if (el && el.hasAttribute && el.hasAttribute('data-scroll')) markScrolling(el);
  }, { capture: true, passive: true });

  window.addEventListener('keydown', onKeyDown, { capture: true });

  /* A page change takes the thumb with it, so no bar is left floating over a
     screen that is no longer the one it measured. */
  const host = document.getElementById('page-host');
  if (host) {
    new MutationObserver(() => {
      if (thumb) thumb.style.opacity = '0';
    }).observe(host, { attributes: true, attributeFilter: ['class'], subtree: true });
  }
}

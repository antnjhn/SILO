import { allGames } from './state.js';
import { getSrcUrl, hasPendingOperations } from './api.js';
import { getActiveModalScope } from './navigation.js';

const delays = [1, 2.5, 5, 10];
const DEADZONE = 0.4;
let instance;
export const screensaverConsumesPad = () => instance?.consumePad() || false;
export const setScreensaverPreferences = s => instance?.preferences(s);
export function startScreensaver() { if (!instance) instance = initScreensaver(); }
export function padHasInput(pad) {
  return !!pad?.connected && (pad.buttons.some(b => b.pressed || b.value > 0.5)
    || pad.axes.some(axis => Math.abs(axis) > DEADZONE));
}

export function initScreensaver() {
  const root = document.getElementById('idle-screensaver');
  const layers = [...root.querySelectorAll('.saver-layer')];
  const clock = root.querySelector('.saver-clock');
  const time = root.querySelector('.saver-time');
  const date = root.querySelector('.saver-date');
  const battery = root.querySelector('.saver-battery');
  let enabled = true, minutes = 2.5, lastInput = performance.now();
  let visible = false, dismissing = false, generation = 0, front = 0, order = [], cursor = 0;
  let cycleTimer = 0, hideTimer = 0, clockTimer = 0, batteryTimer = 0, pollTimer = 0, disposed = false;
  let checking = false, padBlocked = false, pointerBlocked = false;
  const keysBlocked = new Set();
  const animations = new Set();
  const fadeTimers = new Set();
  const reduced = matchMedia('(prefers-reduced-motion: reduce)');
  const pads = () => { try { return [...(navigator.getGamepads?.() || [])].some(padHasInput); } catch { return false; } };
  function updateClock() {
    const now = new Date();
    time.textContent = now.toLocaleTimeString(undefined, { hour: '2-digit', minute: '2-digit', hourCycle: 'h23' });
    date.textContent = now.toLocaleDateString(undefined, { weekday: 'long', month: 'long', day: 'numeric' });
  }
  async function updateBattery() {
    try {
      const percent = await window.__TAURI__.core.invoke('get_battery_percent');
      if (disposed || !visible) return;
      battery.hidden = !Number.isInteger(percent) || percent < 0 || percent > 100;
      if (!battery.hidden) battery.textContent = `Battery ${percent}%`;
    } catch { battery.hidden = true; }
  }
  function clearLayer(layer) {
    layer.getAnimations({ subtree: true }).forEach(a => a.cancel());
    layer.replaceChildren(); layer.style.opacity = '0';
  }
  function reset() { lastInput = performance.now(); }
  function hide(immediate = false) {
    if (!visible && !immediate) return;
    visible = false; generation++; reset();
    dismissing = !immediate;
    clearTimeout(cycleTimer); clearTimeout(hideTimer); clearInterval(clockTimer); clearInterval(batteryTimer);
    fadeTimers.forEach(clearTimeout); fadeTimers.clear();
    root.classList.remove('shown');
    const finish = () => {
      dismissing = false; root.hidden = true; layers.forEach(clearLayer);
      animations.forEach(a => a.cancel()); animations.clear();
    };
    if (immediate) finish();
    else hideTimer = setTimeout(finish, 600);
  }
  function blocked() {
    return !enabled || !document.hasFocus() || document.hidden || hasPendingOperations()
      || !!getActiveModalScope() || document.body.classList.contains('onboarding-open')
      || !!document.querySelector('#onboarding-overlay:not(.hidden), #category-wheel-overlay:not(.hidden), #osk-overlay:not(.hidden)');
  }
  async function prepare(game) {
    if (!game?.wallpaper) return null;
    const load = async (path) => {
      const img = new Image(); img.src = getSrcUrl(path);
      await img.decode(); return img;
    };
    try {
      const art = await load(game.wallpaper);
      const logo = game.logoPath ? await load(game.logoPath).catch(() => null) : null;
      return { game, art, logo };
    } catch { return null; }
  }
  async function nextValid(token) {
    for (let i = 0; i < order.length; i++) {
      const game = order[cursor++ % order.length];
      const result = await prepare(game);
      if (token !== generation) return null;
      if (result) return result;
    }
    return null;
  }
  function mount(layer, item) {
    clearLayer(layer);
    if (!item) return;
    item.art.className = 'saver-art'; layer.append(item.art);
    if (item.logo) { item.logo.className = 'saver-logo'; layer.append(item.logo); }
    else {
      const title = document.createElement('div'); title.className = 'saver-title';
      title.textContent = item.game.name; layer.append(title);
    }
    if (!reduced.matches) {
      const a = item.art.animate([{ transform: 'scale(1)' }, { transform: 'scale(1.06)' }],
        { duration: 15000, fill: 'forwards', easing: 'linear' });
      animations.add(a); a.finished.catch(() => {}).finally(() => animations.delete(a));
    }
  }
  async function start() {
    const token = ++generation;
    order = allGames.filter(g => g.wallpaper).slice();
    for (let i = order.length - 1; i > 0; i--) {
      const j = Math.floor(Math.random() * (i + 1)); [order[i], order[j]] = [order[j], order[i]];
    }
    cursor = 0; front = 0;
    const first = await nextValid(token);
    if (token !== generation || blocked() || performance.now() - lastInput < minutes * 60000) return;
    clearTimeout(hideTimer); layers.forEach(clearLayer);
    mount(layers[0], first); layers[0].style.opacity = '1';
    root.hidden = false; visible = true; updateClock();
    battery.hidden = true; updateBattery();
    batteryTimer = setInterval(updateBattery, 60000);
    clockTimer = setInterval(updateClock, 1000);
    requestAnimationFrame(() => { if (visible && token === generation) root.classList.add('shown'); });
    if (first && order.length > 1) scheduleNext(token);
  }
  async function scheduleNext(token) {
    const next = await nextValid(token);
    if (!visible || token !== generation || !next) return;
    cycleTimer = setTimeout(() => {
      if (!visible || token !== generation) return;
      const back = 1 - front, old = front; mount(layers[back], next);
      layers[old].style.zIndex = '1'; layers[back].style.zIndex = '2';
      layers[back].style.opacity = '0'; void layers[back].offsetWidth;
      layers[back].style.opacity = '1'; front = back;
      // Keep the outgoing image opaque until the incoming image covers it.
      const fade = setTimeout(() => {
        fadeTimers.delete(fade);
        if (token === generation && front !== old) layers[old].style.opacity = '0';
      }, 3000);
      fadeTimers.add(fade);
      scheduleNext(token);
    }, 12000);
  }
  function input(e) {
    reset();
    const key = e.code || e.key;
    if (visible || dismissing || keysBlocked.has(key) || pointerBlocked) {
      if (e.type === 'keydown') keysBlocked.add(key);
      if (e.type === 'keyup') keysBlocked.delete(key);
      if (e.type === 'pointerdown') pointerBlocked = true;
      if (e.type === 'pointerup' || e.type === 'pointercancel') setTimeout(() => { pointerBlocked = false; }, 0);
      e.preventDefault(); e.stopImmediatePropagation();
      if (visible) hide();
    }
  }
  const events = ['pointermove', 'pointerdown', 'pointerup', 'pointercancel', 'click', 'wheel', 'keydown', 'keyup', 'touchstart', 'touchend'];
  events.forEach(e => window.addEventListener(e, input, { capture: true, passive: false }));
  const onBlur = () => { generation++; hide(true); keysBlocked.clear(); pointerBlocked = false; };
  window.addEventListener('blur', onBlur); document.addEventListener('visibilitychange', onBlur);
  pollTimer = setInterval(async () => {
    const active = pads();
    if (active) {
      reset();
      if (visible) { padBlocked = true; hide(); }
    } else if (padBlocked) padBlocked = false;
    if (visible) {
      if (blocked()) { hide(true); return; }
      if (!checking) {
        checking = true;
        try { if (await window.__TAURI__.core.invoke('is_gaming_session_active')) hide(true); }
        catch { hide(true); } finally { checking = false; }
      }
      return;
    }
    if (blocked() || checking || active || performance.now() - lastInput < minutes * 60000) return;
    checking = true;
    try {
      const running = await window.__TAURI__.core.invoke('is_gaming_session_active');
      if (running) reset();
      else if (!blocked() && performance.now() - lastInput >= minutes * 60000) await start();
    } catch { reset(); } finally { checking = false; }
  }, 250);
  const dispose = () => {
    disposed = true; generation++; hide(true); clearInterval(pollTimer);
    events.forEach(e => window.removeEventListener(e, input, true));
    window.removeEventListener('blur', onBlur); document.removeEventListener('visibilitychange', onBlur);
  };
  window.addEventListener('pagehide', dispose, { once: true });
  return {
    preferences(s) { enabled = s.screensaverEnabled !== false; minutes = delays.includes(s.screensaverMinutes) ? s.screensaverMinutes : 2.5; reset(); if (!enabled) hide(true); },
    consumePad() { return visible || padBlocked; },
    dispose,
  };
}

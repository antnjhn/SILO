/* ── nav.js — the auto-hiding top navigation ────────────────────────────────
   The navigation is hidden by default so the game artwork owns the screen.
   It is revealed by the pointer approaching the top edge, by an upward
   controller input, or by an explicit shortcut, and it hides itself again
   after a short idle.

   The navigation never takes layout space: it is an overlay, so revealing it
   cannot shift or resize the game content underneath.

   The buttons keep the ids the rest of the app already binds (btn-stats,
   btn-search-toggle, btn-add-game, btn-settings), so this module only owns
   the reveal/hide behaviour and the active-state underline — it does not
   duplicate any of the existing action handlers. */
import { showAllGames } from './library.js';
import { showPage, currentPage } from './pages.js';
import { showToast } from './utils.js';
import { games, selectedIndex } from './state.js';

/* How close to the top edge the pointer has to come to reveal the bar. */
const TOP_ZONE = 130;
/* How long the bar lingers after the last interaction. */
const IDLE_MS = 2600;

const NAV_ITEMS = ['home', 'stats', 'import', 'settings'];

let idleTimer = null;
let pointerInside = false;
let focusInside = false;
let revealed = false;
let settingsNavPinned = false;
/* With no games saved there is nothing to look at and the bar is the only way
   into the app, so it stays on screen instead of timing out. The first game
   added releases it back to the ordinary reveal-on-approach behaviour. */
let pinned = false;

function navEl() { return document.getElementById('topnav'); }

/* ── Navigation hover blur ────────────────────────────────────────────────────
   One shared blur layer spans the whole top navigation bar while any icon is
   hovered. The layer is clipped to the bar by the row's own overflow, and the
   icons, labels and separators sit above it, so they stay sharp.

   Settings, Statistics and Add Game are pages rather than overlays: their
   panels have to stay sharp, so the effect is switched off entirely while any
   of them is open. The CSS mirrors this rule, so the effect is off even if the
   pointer is already over an icon when the page changes. */
function navBlurBlocked() {
  const page = currentPage();
  return page === 'settings' || page === 'stats' || page === 'import';
}

const navRow = () => document.querySelector('#topnav .topnav-row');

let hoveredNavItems = 0;

function setNavBlur(on) {
  const row = navRow();
  if (!row) return;
  if (on && navBlurBlocked()) {
    row.classList.remove('nav-blur-active');
    return;
  }
  row.classList.toggle('nav-blur-active', on);
}

/* ── Reveal / hide ─────────────────────────────────────────────────────────*/
export function revealNav() {
  const nav = navEl();
  if (!nav) return;
  // Idempotent: the class, the body flag and the module flag are always set
  // together, so they can never drift apart.
  revealed = true;
  nav.classList.add('revealed');
  document.body.classList.add('nav-open');
  scheduleHide();
}

export function hideNav() {
  const nav = navEl();
  if (!nav) return;
  if (pinned || settingsNavPinned) return;
  // Never hide while the pointer or the keyboard focus is on the bar, while
  // a search is open, or while a full-screen overlay is up.
  if (pointerInside || focusInside) return;
  if (isBusy()) return;
  revealed = false;
  nav.classList.remove('revealed');
  document.body.classList.remove('nav-open');
  releaseNavKeyboard();
}

/* Hides the bar immediately, with no idle wait. Hiding always hands the
   keyboard back to the library: otherwise the arrow keys would stay captured
   by a bar that is no longer on screen. It is the one place that decides where
   focus goes, so every hide path agrees. */
export function hideNavNow() {
  const nav = navEl();
  if (settingsNavPinned) {
    clearTimeout(idleTimer);
    releaseNavKeyboard();
    focusInside = false;
    restoreFocusFromNav();
    return;
  }
  if (pinned) {
    clearTimeout(idleTimer);
    return;
  }
  revealed = false;
  if (nav) nav.classList.remove('revealed');
  document.body.classList.remove('nav-open');
  clearTimeout(idleTimer);
  releaseNavKeyboard();
  focusInside = false;
  restoreFocusFromNav();
}

/* The bar is an overlay: when it goes away the focus it borrowed comes back to
   whatever is on screen. Focus is only moved when the bar actually owns it —
   taking it from anywhere else would close whatever the user is using.
   preventScroll keeps the rail exactly where it was left, and no game, page or
   selection is touched. */
function restoreFocusFromNav() {
  const nav = navEl();
  const active = document.activeElement;
  if (!nav || !active || !nav.contains(active)) return;
  const details = document.getElementById('details-panel');
  const detailsOnScreen = !!(details && !details.classList.contains('hidden'));
  const page = document.querySelector('#page-host .page:not(.hidden)');
  const target = detailsOnScreen ? details : page;
  if (!target) {
    if (typeof active.blur === 'function') active.blur();
    return;
  }
  // The details panel is not in the tab order; -1 makes it focusable without
  // adding it to it.
  if (!target.hasAttribute('tabindex')) target.setAttribute('tabindex', '-1');
  target.focus({ preventScroll: true });
}

/* Escape closes the bar even though the focus is inside it. A pinned bar stays:
   there is nothing behind it to go back to. */
export function dismissNav() {
  focusInside = false;
  pointerInside = false;
  if (pinned) {
    releaseNavKeyboard();
    return;
  }
  hideNavNow();
}

/* Pinning is about the empty library, nothing else: it only holds the bar on
   screen and never changes the page, the selection or the focus. */
export function setNavPinned(on) {
  const next = !!on;
  if (next === pinned) return;
  pinned = next;
  navEl()?.classList.toggle('pinned', pinned);
  if (pinned) {
    revealNav();
    return;
  }
  // Back to normal: the bar can fade again on the next idle or pointer leave.
  scheduleHide();
}

/* One toggle for the controller's START button: show if hidden, hide if shown.
   The selected game is never touched, so the bar comes and goes over exactly
   the same focus. */
export function toggleNav() {
  if (revealed) hideNavNow();
  else revealNavAndFocus();
}

/* The bar stays up while something that lives inside it is in use. */
function isBusy() {
  if (document.getElementById('game-list-panel')?.classList.contains('search-mode')) return true;
  if (document.getElementById('filter-panel')?.classList.contains('open')) return true;
  return false;
}

function scheduleHide() {
  clearTimeout(idleTimer);
  if (pinned) return;
  idleTimer = setTimeout(() => {
    // Re-check inside the timer: the pointer may have come back.
    hideNav();
  }, IDLE_MS);
}

/* ── Active state ──────────────────────────────────────────────────────────
   A restrained white underline under the active item. */
export function setActiveNav(id) {
  document.querySelectorAll('#topnav .topnav-item').forEach((el) => {
    const active = el.dataset.navId === id;
    el.classList.toggle('active', active);
    // The active item is the page that is on screen.
    if (active) el.setAttribute('aria-current', 'page');
    else el.removeAttribute('aria-current');
  });
  // The cursor follows the destination, unless the keyboard has moved it.
  if (!isNavKeyboardActive()) {
    const items = navItems();
    const active = items.findIndex((el) => el.dataset.navId === id);
    if (active >= 0) {
      navCursor = active;
      items.forEach((el, n) => el.classList.toggle('cursor', n === active));
    }
  }
}

/* ── Keyboard navigation ───────────────────────────────────────────────────
   The bar is a single row, so the arrow keys walk along it.

   The keyboard cursor is deliberately NOT DOM focus. Moving real focus into
   the bar would (a) keep the bar on screen for ever, because a focused
   control counts as "in use", and (b) steal the left and right arrows from
   the library, which already use them to open the category wheel and to
   step into a game. The cursor instead drives the selection, and the DOM
   focus stays where the user left it. */
function navItems() {
  return [...document.querySelectorAll('#topnav .topnav-item')];
}

let navCursor = 0;
let navKeyboardMode = false;

/* True when the keyboard is driving the bar: either the user has asked for
   it with the up arrow, or the focus is genuinely inside the bar. */
export function isNavKeyboardActive() {
  const nav = navEl();
  return navKeyboardMode || !!(nav && nav.contains(document.activeElement));
}

function setNavCursor(index) {
  const items = navItems();
  if (!items.length) return;
  const i = ((index % items.length) + items.length) % items.length;
  navCursor = i;
  items.forEach((el, n) => el.classList.toggle('cursor', n === i));
  revealNav();
}

/* Moves the cursor along the row. */
export function moveNavFocus(delta) {
  const items = navItems();
  if (!items.length) return;
  const current = items.findIndex((el) => el.classList.contains('cursor'));
  const from = current < 0 ? items.findIndex((el) => el.classList.contains('active')) : current;
  setNavCursor(from + delta);
}

/* Activates the item the cursor is on. */
export function activateNavItem() {
  const items = navItems();
  const el = items.find((item, i) => i === navCursor && item.classList.contains('cursor'))
    || items.find((item) => item.classList.contains('active'));
  el?.click();
}

/* Reveals the bar and puts the keyboard cursor on its active item, so the arrow
   keys (and the controller's d-pad) can go straight on to drive it. Idempotent:
   calling it again never reloads anything, never resets the selected game and
   never changes the page — it only re-asserts that the bar is up. */
export function revealNavAndFocus() {
  const hadCursor = navKeyboardMode
    && !!document.querySelector('#topnav .topnav-item.cursor');
  revealNav();
  const items = navItems();
  if (!items.length) return;
  navKeyboardMode = true;
  // The cursor is already where the user left it: do not snap it back.
  if (hadCursor) return;
  const active = items.findIndex((el) => el.classList.contains('active'));
  setNavCursor(active < 0 ? 0 : active);
}

/* Leaves keyboard mode: the pointer or the library takes over again. */
export function releaseNavKeyboard() {
  navKeyboardMode = false;
  navItems().forEach((el) => el.classList.remove('cursor'));
}

function syncActiveNav() {
  const page = currentPage();
  if (page === 'settings' && !settingsNavPinned) {
    settingsNavPinned = true;
    revealNav();
  } else if (page !== 'settings' && settingsNavPinned) {
    settingsNavPinned = false;
    scheduleHide();
  }
  // Opening Settings or Statistics drops the hover blur: their panels must
  // stay sharp, and the pointer may already be over a nav icon.
  if (navBlurBlocked()) setNavBlur(false);
  if (page === 'stats') return setActiveNav('stats');
  if (page === 'settings') return setActiveNav('settings');
  if (page === 'import') return setActiveNav('import');
  return setActiveNav('home');
}

/* ── Wiring ────────────────────────────────────────────────────────────────*/
export function initNav() {
  const nav = navEl();
  if (!nav) return;

  // Give each item a stable id for the active-state logic.
  const ids = {
    'nav-home': 'home',
    'btn-stats': 'stats',
    'btn-add-game': 'import',
    'btn-settings': 'settings',
  };
  Object.entries(ids).forEach(([elId, navId]) => {
    const el = document.getElementById(elId);
    if (el) el.dataset.navId = navId;
  });

  // The navigation switches pages: each item activates its own page, and
  // the page that was left is gone once the transition is over.
  document.getElementById('nav-home')?.addEventListener('click', () => {
    showAllGames();
    showPage('home');
    setActiveNav('home');
  });

  // Power menu: opens a focused overlay with Sleep, Shut down and Quit SILO.
  const powerOverlay = document.getElementById('power-overlay');
  const shutdown = document.getElementById('btn-power-shutdown');
  let shutdownFrame = 0, shutdownSource = null, powerBusy = false;
  const cancelShutdown = () => {
    cancelAnimationFrame(shutdownFrame); shutdownFrame = 0; shutdownSource = null;
    shutdown?.style.setProperty('--hold-progress', '0');
  };
  const startShutdown = (source) => {
    if (shutdownSource || powerBusy || powerOverlay?.classList.contains('hidden') || document.activeElement !== shutdown) return;
    shutdownSource = source;
    shutdown.querySelector('.close-choice-desc').textContent = 'Hold to turn off this PC';
    const start = performance.now();
    const tick = (now) => {
      if (document.activeElement !== shutdown || powerOverlay.classList.contains('hidden') || !document.hasFocus()) return cancelShutdown();
      const progress = Math.min(1, (now - start) / 1200);
      shutdown.style.setProperty('--hold-progress', String(progress));
      if (progress < 1) shutdownFrame = requestAnimationFrame(tick);
      else {
        cancelShutdown(); powerBusy = true; closePowerMenu();
        window.vault.systemShutdown().catch(err => showToast('error', 'Shutdown Failed', String(err)))
          .finally(() => { powerBusy = false; });
      }
    };
    shutdownFrame = requestAnimationFrame(tick);
  };
  if (shutdown) {
    shutdown._startGamepadHold = () => startShutdown('pad');
    shutdown._resetGamepadHold = () => { if (shutdownSource === 'pad') cancelShutdown(); };
    shutdown.addEventListener('pointerdown', e => {
      if (e.button !== 0) return;
      shutdown.focus(); shutdown.setPointerCapture(e.pointerId); startShutdown('pointer');
    });
    for (const event of ['pointerup', 'pointercancel', 'lostpointercapture'])
      shutdown.addEventListener(event, () => { if (shutdownSource === 'pointer') cancelShutdown(); });
    shutdown.addEventListener('click', e => { e.preventDefault(); e.stopImmediatePropagation(); });
    shutdown.addEventListener('blur', cancelShutdown);
    window.addEventListener('blur', cancelShutdown);
    window.addEventListener('keydown', e => {
      if (powerOverlay.classList.contains('hidden')) return;
      if (e.repeat && (e.key === 'Enter' || e.key === ' ')) { e.preventDefault(); e.stopImmediatePropagation(); return; }
      if (document.activeElement === shutdown && (e.key === 'Enter' || e.key === ' ')) {
        e.preventDefault(); e.stopImmediatePropagation(); startShutdown('key');
      }
    }, true);
    window.addEventListener('keyup', e => {
      if (shutdownSource === 'key' && (e.key === 'Enter' || e.key === ' ')) {
        e.preventDefault(); e.stopImmediatePropagation(); cancelShutdown();
      }
    }, true);
  }
  const openPowerMenu = () => {
    if (!powerOverlay) return;
    const accent = games[selectedIndex]?.wallpaper
      ? document.documentElement.style.getPropertyValue('--accent').trim() || '#c9d6ff'
      : '#c9d6ff';
    powerOverlay.style.setProperty('--power-accent', accent);
    hideNavNow();
    powerOverlay.classList.remove('hidden');
    requestAnimationFrame(() => document.getElementById('btn-power-sleep')?.focus({ preventScroll: true }));
  };
  const closePowerMenu = () => {
    cancelShutdown();
    powerOverlay?.classList.add('hidden');
  };
  document.getElementById('btn-power')?.addEventListener('click', openPowerMenu);
  document.getElementById('btn-power-cancel')?.addEventListener('click', closePowerMenu);
  powerOverlay?.addEventListener('click', (e) => {
    if (e.target.id === 'power-overlay') closePowerMenu();
  });
  document.getElementById('btn-power-sleep')?.addEventListener('click', () => {
    closePowerMenu();
    window.vault.systemSleep().catch((err) => {
      showToast('error', 'Sleep Failed', String(err));
    });
  });
  document.getElementById('btn-power-quit')?.addEventListener('click', () => {
    closePowerMenu();
    window.vault.quitApp().catch((err) => {
      showToast('error', 'Quit Failed', String(err));
    });
  });

  // The pointer near the top edge reveals the bar; leaving it starts the
  // idle countdown.
  window.addEventListener('pointermove', (e) => {
    if (e.clientY <= TOP_ZONE) {
      revealNav();
    } else if (revealed && !pointerInside) {
      scheduleHide();
    }
  }, { passive: true });

  nav.addEventListener('pointerenter', () => { pointerInside = true; releaseNavKeyboard(); revealNav(); });
  nav.addEventListener('pointerleave', () => { pointerInside = false; scheduleHide(); });
  nav.addEventListener('focusin', () => { focusInside = true; revealNav(); });
  nav.addEventListener('focusout', (e) => {
    // Focus may have moved to another control inside the bar.
    if (nav.contains(e.relatedTarget)) return;
    focusInside = false;
    scheduleHide();
  });

  // Any click on a navigation item keeps it up for a moment and refreshes
  // the active state.
  nav.addEventListener('click', () => {
    releaseNavKeyboard();
    revealNav();
    // The overlay that opened may need a frame to appear.
    requestAnimationFrame(() => requestAnimationFrame(syncActiveNav));
  });

  // Other parts of the app can ask for the bar (the search shortcut uses it).
  document.addEventListener('silo:reveal-nav', () => revealNav());

  // Global top-nav hover blur: activate a shared blur layer across the whole
  // bar when any icon is hovered, keep it active while moving between icons,
  // and remove it when the pointer leaves the nav region. The blur layer sits
  // behind the icons (z-index -1) so they stay sharp, and it is switched off
  // entirely on the Settings and Statistics pages.
  document.querySelectorAll('#topnav .topnav-item').forEach((item) => {
    item.addEventListener('mouseenter', () => {
      hoveredNavItems += 1;
      if (hoveredNavItems === 1) setNavBlur(true);
    });
    item.addEventListener('mouseleave', () => {
      hoveredNavItems = Math.max(0, hoveredNavItems - 1);
      if (hoveredNavItems === 0) setNavBlur(false);
    });
  });

  // The bar can be hidden through the same code path the UI uses, so its
  // internal state can never drift out of sync with the class list.
  window.__hideNavNow = hideNavNow;

  // The active item follows the page that is on screen.
  const host = document.getElementById('page-host');
  if (host) {
    new MutationObserver(syncActiveNav).observe(host, { attributes: true, attributeFilter: ['class', 'hidden'], subtree: true });
  }

  // The empty state is the single signal for "library has no games": keeping
  // the bar up follows it, so every add, import and delete is covered without
  // this module reaching into the library.
  const emptyState = document.getElementById('empty-state');
  if (emptyState) {
    const syncPinned = () => setNavPinned(emptyState.style.display === 'flex');
    syncPinned();
    new MutationObserver(syncPinned).observe(emptyState, { attributes: true, attributeFilter: ['style'] });
  }

  syncActiveNav();
}

/* The controller reveals the bar with START. It lands with the cursor already
   on the active item, so the focus indicator is visible the moment it appears.
   The gamepad handler stays a thin input mapping. */
export function revealNavFromController() {
  revealNavAndFocus();
}

/* Whether the bar is currently on screen. While it is up the controller gives
   it the d-pad and nothing else runs, so the rail never scrolls underneath. */
export function isNavRevealed() {
  return revealed;
}

/* ── structure.test.mjs — the dock and settings skeleton, checked ────────────
   Bugs in this area have all looked the same: an element moved out of the
   container its CSS targets, a duplicate id, a rule that could never win, a
   button that quietly lost its class. None of them need a browser to catch, so
   these read index.html and style.css and assert the structure the styles
   depend on. Run with:

       node --test src/renderer/js/structure.test.mjs
   ───────────────────────────────────────────────────────────────────────────*/

import * as assert from 'node:assert';
import { test, describe } from 'node:test';
import { readFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';
import { dirname, join } from 'node:path';

const here = dirname(fileURLToPath(import.meta.url));
const root = join(here, '..');
const html = readFileSync(join(root, 'index.html'), 'utf8');
const css = readFileSync(join(root, 'style.css'), 'utf8');
const app = readFileSync(join(root, 'js', 'app.js'), 'utf8');
const gamepad = readFileSync(join(root, 'js', 'gamepad.js'), 'utf8');
const navigation = readFileSync(join(root, 'js', 'navigation.js'), 'utf8');
const library = readFileSync(join(root, 'js', 'library.js'), 'utf8');
const pagescroll = readFileSync(join(root, 'js', 'pagescroll.js'), 'utf8');

function idAt(id) {
  const index = html.indexOf(`id="${id}"`);
  assert.ok(index >= 0, `#${id} is missing from index.html`);
  return index;
}

function countId(id) {
  return html.split(`id="${id}"`).length - 1;
}

/* The bar's own span in the document, found by walking div depth from its
   opening tag. Assertions about what is inside the bar need real bounds, not
   the next id that happens to appear. */
function barBounds() {
  const start = html.indexOf('<div class="action-bar"');
  assert.ok(start > 0, 'the compact action bar exists');
  const tags = /<\/?div\b/g;
  tags.lastIndex = start;
  let depth = 0;
  let match;
  while ((match = tags.exec(html))) {
    depth += match[0] === '<div' ? 1 : -1;
    if (depth === 0) return { start, end: match.index };
  }
  throw new Error('the action bar is never closed');
}

const bar = barBounds();
const detailsStart = html.indexOf('id="details-actions"');

describe('the dock', () => {
  test('the action bar holds the dock actions', () => {
    for (const id of [
      'btn-launch',
      'btn-edit-game',
      'btn-restore-save',
      'btn-backup-save',
      'btn-toggle-favorite',
    ]) {
      const index = idAt(id);
      assert.ok(index > bar.start && index < bar.end, `#${id} is outside the action bar`);
    }
  });

  test('delete sits outside the bar, in the same row', () => {
    const index = idAt('btn-delete-game');
    assert.ok(detailsStart > 0 && detailsStart < bar.start, 'the row starts before the bar');
    assert.ok(index > bar.end, 'delete is inside the action bar, which styles it as one of them');
  });

  test('no dock id is declared twice', () => {
    for (const id of [
      'btn-launch',
      'btn-edit-game',
      'btn-restore-save',
      'btn-backup-save',
      'btn-toggle-favorite',
      'btn-delete-game',
    ]) {
      assert.equal(countId(id), 1, `#${id} is declared more than once`);
    }
  });

  test('the launch arrow leaves its weight to CSS', () => {
    const start = idAt('btn-launch');
    const block = html.slice(start, html.indexOf('</button>', start));
    assert.ok(/dock-launch-arrow/.test(block), 'the arrow wrapper is inside the button');
    assert.ok(!/stroke-width=/.test(block), 'the arrow carries an inline stroke width again');
  });
});

describe('library input convergence', () => {
  test('keyboard and controller RIGHT both use the details transition', () => {
    assert.match(
      app,
      /case 'ArrowRight':[\s\S]*?if \(detailsOpen\) focusDock\(1\);\s*else openDetails\(\);/,
      'keyboard RIGHT no longer opens the shared details state',
    );
    assert.match(
      gamepad,
      /if \(right && !prevAxes\.right\) openDetails\(\);/,
      'controller RIGHT no longer opens the shared details state',
    );
  });

  test('keyboard arrows cannot switch games while the details dock is active', () => {
    assert.match(app, /case 'ArrowUp':[\s\S]*?if \(detailsOpen\) break;/,
      'ArrowUp can still change the selected game from details');
    assert.match(app, /case 'ArrowDown':[\s\S]*?if \(detailsOpen\) break;/,
      'ArrowDown can still change the selected game from details');
  });

  test('every top-level dialog owns its input through the shared scope', () => {
    assert.match(app, /const modalScope = getActiveModalScope\(\);[\s\S]*?trapTabInScope\(e, modalScope\);[\s\S]*?dismissActiveModal\(modalScope\);/,
      'keyboard dialog guard is not wired to the shared scope');
    assert.match(gamepad, /const modalScope = getActiveModalScope\(\);[\s\S]*?dismissActiveModal\(modalScope\);[\s\S]*?moveFocusInScope\(modalScope/,
      'controller dialog guard is not wired to the shared scope');
    assert.match(app, /import \{[\s\S]*?getActiveModalScope, getPageNavigationScope, moveFocusInScope, trapTabInScope,[\s\S]*?\} from '\.\/navigation\.js';/,
      'the keyboard handler does not import the shared navigation module');
  });

  test('focused details keep the logo prominent and the block on its centre line', () => {
    assert.ok(!/#game-list-panel\.focused \.game-item img,[\s\S]{0,160}?transform: none;/.test(css),
      'focused details still flatten the logo back to its resting scale');
    assert.match(css, /scale\(calc\(var\(--rail-scale, 1\) \* 1\.04\)\)/,
      'the focused logo no longer gets its subtle enlargement');
    assert.match(css, /#details-panel:not\(\.is-preview\) \{[\s\S]{0,300}?padding: var\(--rail-head-h, 70px\) 60px 0;/,
      'the details block is not anchored to the logo head offset');
  });

  test('launch uses the shared dock metrics and one shared fill marks focus', () => {
    // Launch is a normal dock button, so these live in the shared rule once and
    // the launch-specific block stays gone rather than drifting out of step.
    const shared = css.match(/#details-actions \.action-bar \.action-dock-btn \{([^}]*)\}/)?.[1] ?? '';
    assert.match(shared, /padding: 0 14px;/, 'the shared dock padding is missing');
    assert.match(shared, /gap: 9px;/, 'the shared dock gap is missing');
    assert.match(shared, /background: transparent;/, 'the shared dock surface is missing');
    assert.ok(!/#details-actions \.action-bar #btn-launch \{\s*padding/.test(css),
      'launch still carries its own dock styling');

    // The indicator is one layer for the whole dock, never a fill per button.
    assert.ok(!/#details-actions \.action-bar \.action-dock-btn::after/.test(css),
      'a per-button focus fill is still declared');
    const layerAt = html.indexOf('class="dock-focus-fill"');
    assert.ok(layerAt > detailsStart && layerAt < bar.start,
      'the shared focus fill is not the dock\'s first child');
    const fill = css.match(/\.dock-focus-fill \{([^}]*)\}/)?.[1] ?? '';
    assert.match(fill, /position: absolute;/, 'the shared fill is not an independent layer');
    assert.match(fill, /background: var\(--accent\);/, 'the shared fill lost the accent colour');
    assert.match(fill, /z-index: 1;/, 'the shared fill is not stacked above the button surfaces');
    assert.match(css, /#details-actions \.action-dock-btn > \* \{[^}]*z-index: 2;/,
      'dock content is not lifted above the shared fill');
    assert.match(library, /import \{ showDockFill, hideDockFill \} from '\.\/dockfill\.js';/,
      'the dock cursor is not wired to the shared fill');
    assert.match(app, /initDockFocusFill\(\);/,
      'the shared fill is not initialised at boot');

    // Motion is a spring the module can skip for reduced-motion users.
    const dockfill = readFileSync(join(root, 'js', 'dockfill.js'), 'utf8');
    assert.match(dockfill, /STIFFNESS|DAMPING/, 'the fill has no spring motion');
    assert.match(dockfill, /prefers-reduced-motion: reduce/, 'the fill ignores reduced motion');
    assert.match(dockfill, /OVERSCALE/, 'the fill is not larger than the control');

    assert.ok(!/box-shadow: inset 0 0 0 2px var\(--accent\)/.test(css),
      'a ring is still used as the dock focus indicator');
  });

  test('the dock is one dark glass surface and the fill still paints above it', () => {
    const barRule = css.match(/\n\.action-bar \{([^}]*)\}/)?.[1] ?? '';
    // The silhouette is untouched: still one 56px rounded rectangle.
    assert.match(barRule, /height: 56px;/, 'the dock height changed');
    assert.match(barRule, /border-radius: 14px;/, 'the dock is no longer the same rounded rectangle');
    assert.match(barRule, /background: transparent;/, 'the bar still paints an opaque surface');
    // The blur may not live on the bar: backdrop-filter would make it a
    // stacking context and paint the labels under the selection layer.
    assert.ok(!/backdrop-filter/.test(barRule), 'the bar itself carries the backdrop filter');
    const glass = css.match(/\.action-bar::before \{([^}]*)\}/)?.[1] ?? '';
    assert.match(glass, /position: absolute;/, 'the glass is not its own layer');
    assert.match(glass, /z-index: 0;/, 'the glass is not beneath the shared fill');
    assert.match(glass, /background: rgba\(14, 14, 16, 0\.55\);/, 'the glass lost its dark translucency');
    assert.match(glass, /backdrop-filter: blur\(20px\) saturate\(140%\);/, 'the glass has no backdrop blur');
    assert.match(glass, /-webkit-backdrop-filter: blur\(20px\)/, 'the WebView prefix is missing');
    assert.match(barRule, /box-shadow: 0 14px 34px/, 'the dock has no shadow to separate it from the wallpaper');
    // Delete is the same material, in its own square control.
    assert.match(css, /#details-actions \.dock-delete::before \{[^}]*backdrop-filter: blur\(20px\)/,
      'the delete tile is not glass');
  });

  test('no dock control paints its own selection fill or ring', () => {
    assert.match(css, /\.action-dock-btn:focus-visible \{\s*outline: none;/,
      'dock buttons still draw a focus ring beside the shared fill');
    assert.ok(!/\.action-dock-btn:focus-visible \{\s*outline: 2px/.test(css),
      'a per-button focus outline is back');
    assert.ok(!/#details-actions \.dock-delete:is\(:focus-visible, \.dock-focus\) \{[^}]*background: var\(--accent\)/.test(css),
      'the delete control still fills itself, so it snaps instead of travelling');
  });

  test('favourite and delete keep their own columns and never meet', () => {
    assert.match(css, /column-gap: 22px;/, 'the bar and the delete control are too close');
    assert.match(css, /#details-actions \{\s*grid-template-columns: max-content max-content;/,
      'the bar track can shrink under the delete control again');
    assert.match(css, /#details-actions \.dock-delete::before \{[^}]*border-radius: inherit;/,
      'the delete glass lost the tile radius');
  });

  test('a pointer hover lifts the dock button instead of filling it', () => {
    assert.ok(!/\.action-dock-btn:hover::after/.test(css),
      'hooking hover up to the selection fill paints the whole button');
    assert.ok(!/#details-actions \.action-dock-btn:is\(:hover/.test(css),
      'hover still swaps the label to the selection ink');
    assert.match(css, /#details-actions \.action-bar \.action-dock-btn:hover,\s*\n#details-actions \.action-bar \.dock-fav:hover \{ background: rgba\(255, 255, 255, 0\.09\); \}/,
      'the hover lift off the bar is missing');
  });

  test('browsing state hides details controls and the instruction strip names keyboard controls', () => {
    assert.match(css, /#details-panel\.is-preview #details-actions,[\s\S]*?opacity:\s*0;/,
      'browsing still exposes the action dock');
    const instructions = html.slice(idAt('details-actions'), html.indexOf('id="btn-delete-game"'));
    assert.match(instructions, /<kbd>Enter<\/kbd>/, 'keyboard Select hint is missing');
    assert.match(instructions, /<kbd>Esc<\/kbd>/, 'keyboard Back hint is missing');
    assert.match(css, /#details-actions > \.action-bar \{ grid-column: 1; grid-row: 1; \}[\s\S]*#details-actions > \.dock-delete \{ grid-column: 2; grid-row: 1; \}/,
      'dock controls no longer keep their shared row');
    assert.match(css, /\.controller-instructions \{[^}]*grid-column: 1;[^}]*grid-row: 2;/,
      'control instructions no longer sit beneath the dock');
  });
});

describe('launch arrow', () => {
  test('the bar glyph is a solid arrow, not an outline', () => {
    assert.match(
      css,
      /#details-actions \.action-bar #btn-launch \.dock-launch-arrow svg \{[^}]*fill: currentColor;[^}]*stroke: none;/,
      'the launch arrow is still drawn as an outline',
    );
  });

  test('the bar still sets one weight for the icons beside it', () => {
    assert.match(
      css,
      /#details-actions \.action-bar \.action-icon-tile svg \{[^}]*stroke-width: 1\.7;/,
      'the shared icon weight is missing',
    );
  });
});

describe('dock material arrives with the first frame', () => {
  test('the dock is not inside an opacity ramp', () => {
    // An opacity < 1 on an ancestor flattens the subtree into a group, and a
    // backdrop filter in a group has nothing to sample: the bar paints its flat
    // dark tint (which reads as opaque black over dark artwork) and only turns
    // to glass when the ramp ends. That was the delay.
    assert.ok(
      !/#details-panel #details-stats,\s*#details-panel #save-path-status,\s*#details-panel #details-actions,/.test(css),
      'the dock is back inside the shared opacity fade',
    );
    assert.ok(
      !/#details-panel\.is-preview\.fx-buttons-in #details-actions \{[^}]*transition: opacity/.test(css),
      'showing the dock animates opacity again, which disables its backdrop filter',
    );
    // The details crossfade must not sit on the dock's parent either.
    assert.ok(
      !/#details-panel:not\(\.is-preview\) #details-content \{ animation: detailsFade/.test(css),
      'the dock\'s parent fades as a whole again, which disables the glass',
    );
    assert.match(css, /#details-panel:not\(\.is-preview\) #details-content > :not\(#details-actions\) \{\s*animation: detailsFade/,
      'the detail content lost its fade');
    // Hiding may still fade; only the entrance has to be instant.
    assert.match(css, /#details-panel\.is-preview #details-actions,[\s\S]{0,400}?opacity: 0;/,
      'browsing still needs to hide the dock');
  });
});

describe('shoulder hints are supplied artwork', () => {
  test('top navigation uses the LB/RB image files, not letters', () => {
    const nav = html.slice(html.indexOf('id="topnav"'), html.indexOf('</nav>'));
    assert.match(nav, /class="topnav-shoulder topnav-shoulder-left"[^>]*src="assets\/xbox-lb-removebg-preview\.png"/,
      'the LB hint is not the supplied LB artwork');
    assert.match(nav, /class="topnav-shoulder topnav-shoulder-right"[^>]*src="assets\/xbox-rb-removebg-preview\.png"/,
      'the RB hint is not the supplied RB artwork');
    assert.ok(!/>\s*LB\s*</.test(nav), 'the textual LB label is still in the bar');
    assert.ok(!/>\s*RB\s*</.test(nav), 'the textual RB label is still in the bar');
  });

  test('the artwork keeps its ratio and is never cropped', () => {
    const rule = css.match(/\.topnav-shoulder \{([^}]*)\}/)?.[1] ?? '';
    assert.match(rule, /object-fit: contain;/, 'the shoulder art can be stretched or cropped');
    assert.match(rule, /width: 34px;[^}]*height: 34px;/, 'the two shoulder hints are not the same size');
    assert.ok(!/font-size|font-weight/.test(rule), 'the shoulder slot still carries text styling');
  });

  test('LB/RB keep their navigation jobs', () => {
    assert.match(gamepad, /if \(pressed\.lb\) openCategories\(\);/,
      'LB no longer moves to the previous tab');
    assert.match(gamepad, /moveNavFocus\(pressed\.rb \? 1 : -1\);/,
      'RB no longer moves to the next tab');
  });
});

describe('the delete hold is the hover animation, not a ring', () => {
  test('the conventional progress ring is gone', () => {
    assert.ok(!/conic-gradient\(var\(--accent\) calc\(var\(--hold-progress/.test(css),
      'the hold still paints a circular progress ring');
    assert.ok(!/#btn-delete-game\.holding::after/.test(css),
      'the hold still adds its own progress layer');
  });

  test('hold progress drives the existing hover animation', () => {
    assert.match(css, /#details-actions #btn-delete-game\.holding \.delete-x \{[^}]*transform: scale\(calc\(1 \+ var\(--hold-progress, 0\)\)\)/,
      'the held X does not grow with the hold');
    assert.match(css, /#details-actions #btn-delete-game\.holding \.delete-arrow--top,[\s\S]*?transform: translateX\(-50%\) scale\(calc\(1 \+ 0\.6 \* var\(--hold-progress, 0\)\)\)/,
      'the arrowheads do not converge with the hold');
  });

  test('the hold lasts five seconds and is configured in one place', () => {
    assert.match(library, /export const DELETE_HOLD_MS = 5000;/,
      'the delete hold duration is not 5 s in one constant');
    assert.match(library, /setupHoldButton\('btn-delete-game', DELETE_HOLD_MS,/,
      'the delete control no longer uses the shared duration');
    assert.match(library, /performance\.now\(\) - actionHoldStart/,
      'hold progress is not measured against a monotonic clock');
    assert.match(library, /actionHoldFrame = requestAnimationFrame\(tick\);/, 'the hold has no frame loop');
    assert.ok(!/actionHoldInterval/.test(library), 'the hold ticks on its own timer instead of the clock');
  });

  test('a lost control or input cancels the hold', () => {
    assert.match(library, /const unavailable = \(\) => \(!btn\.isConnected \|\| btn\.offsetParent === null\);/,
      'a hold survives its control going away');
    assert.match(gamepad, /if \(actionHoldTarget\) document\.getElementById\(actionHoldTarget\)\?._resetGamepadHold\?\.\(\);/,
      'a disconnect can strand a hold');
    assert.match(library, /function clearDockFocus\(\) \{[\s\S]*?cancelActionHold\(\);/,
      'closing the dock does not cancel a hold');
  });
});

describe('settings', () => {
  const advanced = html.indexOf('id="settings-advanced"');
  const about = html.indexOf('class="set-about"');

  test('the snapshot picker and its button live in Advanced', () => {
    for (const id of ['snapshot-block', 'snapshot-select', 'btn-restore-snapshot']) {
      const index = idAt(id);
      assert.ok(index > advanced && index < about, `#${id} is outside the Advanced block`);
    }
  });

  test('Restore is the same button as Export and Import', () => {
    const start = idAt('btn-restore-snapshot');
    const tag = html.slice(html.lastIndexOf('<button', start), html.indexOf('>', start));
    assert.match(tag, /class="settings-btn"/, 'Restore lost the shared button class');
    assert.ok(!/settings-ghost/.test(tag), 'Restore is still a ghost control');
  });

  test('each toggle is a direct child of its item', () => {
    assert.match(
      html,
      /<div class="set-item">\s*<label class="settings-toggle-row" for="input-show-game-titles">/,
      'Show game titles is nested too deep for the alignment rule',
    );
    assert.match(
      html,
      /<div class="set-item">\s*<label class="settings-toggle-row" for="input-force-motion">/,
      'Always animate is nested too deep for the alignment rule',
    );
    assert.match(
      html,
      /<div class="set-item set-item-stack">\s*<label class="settings-toggle-row" for="input-discovery-enabled">/,
      'Scan folders at startup is nested too deep for the alignment rule',
    );
  });

  test('the alignment rule and the header hierarchy survive', () => {
    assert.match(
      css,
      /#settings-modal \.set-item > \.settings-toggle-row \{ width: 100%; \}/,
      'the toggle alignment rule is gone',
    );
    assert.match(
      css,
      /#settings-modal \.settings-head \.settings-title \{[^}]*font-size: 27px;[^}]*font-weight: 700;/,
      'the settings title hierarchy is gone',
    );
  });
});

describe('shared modal and page navigation', () => {
  test('keyboard and gamepad use the same active-scope focus helpers', () => {
    assert.match(navigation, /export function getActiveModalScope/);
    assert.match(navigation, /export function moveFocusInScope/);
    assert.match(navigation, /export function dismissActiveModal/);
    assert.match(app, /getActiveModalScope\(\)/);
    assert.match(gamepad, /getActiveModalScope\(\)/);
  });

  test('Escape and controller B dismiss active dialogs before page navigation', () => {
    assert.match(app, /dismissActiveModal\(modalScope\)/);
    assert.match(gamepad, /dismissActiveModal\(modalScope\)/);
    assert.match(navigation, /btn-backup-manager-close/);
    assert.match(navigation, /btn-online-art-cancel/);
    assert.match(navigation, /target\._siloOpener \|\| modalOpeners\.get\(target\)/,
      'a controller-opened dialog loses its opener on dismissal');
  });

  test('settings and import pages walk the same controls on keyboard and pad', () => {
    assert.match(app, /getPageNavigationScope\(pageId\)/);
    assert.match(gamepad, /getPageNavigationScope\(pageId\)/);
    assert.match(app, /moveFocusInScope\(pageScope, e\.key\)/);
    assert.match(gamepad, /moveFocusInScope\(scope, right \? 'ArrowRight' : 'ArrowDown'\)/);
    assert.match(gamepad, /if \(pressed\.b\) showPage\('home'\);/);
  });

  test('Enter in a dialog text field confirms the dialog primary action', () => {
    assert.match(navigation, /btn-backup-name-ok/);
    assert.match(navigation, /export function submitActiveModal/);
    assert.match(app, /submitActiveModal\(modalScope\)/);
  });

  test('holding X develops the hover animation instead of opening the delete dialog', () => {
    assert.match(css, /#details-actions #btn-delete-game\.holding \.delete-x \{[^}]*--hold-progress/);
    assert.match(library, /setupHoldButton\('btn-delete-game', DELETE_HOLD_MS/);
    assert.match(library, /--hold-progress/);
    assert.match(gamepad, /hold\('btn-delete-game', xHeld, pressed\.x\)/,
      'the pad hold no longer starts on the X press edge');
  });

  test('a mouse click opens the removal dialog; only pad X needs a hold', () => {
    assert.ok(!/event\.detail !== 0/.test(library), 'mouse clicks are still swallowed by the hold guard');
    assert.match(library, /getElementById\('uninstall-overlay'\)[\s\S]{0,160}?classList\.contains\('hidden'\)/,
      'the dialog can be re-opened while it is already up');
  });

  test('a pointer-revealed bar cannot swallow the pad RIGHT', () => {
    assert.match(gamepad, /isNavRevealed, isNavKeyboardActive, hideNavNow/,
      'the pad does not know when the bar is actually driving navigation');
    const gate = gamepad.indexOf('if (isNavKeyboardActive()) {');
    const railRight = gamepad.indexOf('if (right && !prevAxes.right) openDetails();');
    assert.ok(gate > 0, 'the d-pad branch is not gated on controller navigation mode');
    assert.ok(gate < railRight, 'RIGHT still never reaches the details while the bar is merely on screen');
  });

  test('the right stick scrolls the page screens and walks the details stats', () => {
    assert.match(gamepad, /const ry = pad\.axes\[3\];/, 'the right stick is not read');
    assert.match(gamepad, /if \(rDown && !prevAxes\.rDown\) focusDetailsStat\(1\);/,
      'the right stick does not reach the details stats');
    // The page screens scroll continuously from the same poll loop, with the
    // frame time, instead of jumping the focus one control per stick edge.
    assert.match(gamepad, /scrollFromStick\(dt, ry\);/, 'the right stick never scrolls a page');
    assert.match(gamepad, /handlePad\(pad, frameDelta\(performance\.now\(\)\)\)/,
      'the stick is not given a frame delta');
    assert.ok(!/if \(rDown && !prevAxes\.rDown\) moveFocusInScope\(/.test(gamepad),
      'the right stick still steps the focus instead of scrolling');
    assert.match(library, /export function focusDetailsStat/, 'the stats focus helper is missing');
  });

  test('one scroll owner: the deadzone, the curve and the speed live in pagescroll.js', () => {
    assert.match(pagescroll, /const DEADZONE = 0\.18;/);
    assert.match(pagescroll, /Math\.pow\(\(a - DEADZONE\) \/ \(1 - DEADZONE\), CURVE\)/);
    assert.match(pagescroll, /const SPEED_1080 = 1400;/);
    assert.match(pagescroll, /\* dt/, 'the scroll is not applied per second');
    assert.match(pagescroll, /closest\('\[data-scroll\]'\)/, 'the focused region is not preferred');
    assert.match(pagescroll, /getActiveModalScope\(\)/, 'a dialog does not hold the stick');
    assert.ok(!/requestAnimationFrame\(\s*\(?\)?\s*=>\s*\{\s*const pads/.test(pagescroll),
      'pagescroll.js opened a second gamepad poll loop');
  });

  test('the page shell is one header, one data-scroll body and one footer bar', () => {
    for (const id of ['stats-overlay', 'modal-overlay', 'settings-overlay']) {
      const start = idAt(id);
      const end = html.indexOf('</section>', start);
      const page = html.slice(start, end);
      assert.equal((page.match(/data-scroll/g) || []).length, 1, `#${id} does not have exactly one scroll region`);
      assert.match(page, /class="page-panel/, `#${id} lost its page panel`);
      assert.match(page, /<footer class="page-foot/, `#${id} has no fixed footer bar`);
      assert.match(page, /class="page-head/, `#${id} has no fixed header`);
      assert.match(page, /class="page-pad-hint"/, `#${id} has no controller hint`);
    }
    assert.match(css, /padding: calc\(var\(--nav-h\) \+ 28px - var\(--titlebar-h\)\)/,
      'the panel is not placed below the navigation');
    assert.match(css, /#page-host #stats-modal \.stats-chart-section \.sp-trend \{ height: calc\(170px/,
      'the chart height did not follow the page scale');
  });
});

describe('ids the scripts ask for', () => {
  test('every id a script depends on exists exactly once', () => {
    const required = [
      'settings-modal', 'details-panel', 'details-actions', 'onboarding-card',
      'btn-launch', 'btn-edit-game', 'btn-delete-game', 'btn-settings',
      'snapshot-select', 'btn-restore-snapshot', 'btn-check-updates',
      'btn-verify-backups', 'input-sgdb-key', 'input-name',
      'input-show-game-titles', 'input-force-motion',
    ];
    for (const id of required) {
      assert.equal(countId(id), 1, `#${id} is missing or duplicated`);
    }
  });

  test('the removed update toggle is not still in the markup', () => {
    assert.equal(countId('input-check-updates'), 0, 'the auto update toggle is back');
  });
});

describe('controller navigation and the on-screen keyboard', () => {
  const osk = readFileSync(join(here, 'osk.js'), 'utf8');

  test('the top bar walks with LB and RB while it is up', () => {
    assert.match(gamepad, /rb: btnPressed\(pad, 5, 'RB'\)/, 'RB is never sampled');
    // The shoulder rule has to run before the page branches, or the shoulders
    // would do nothing while Settings or Import is open.
    const shoulders = gamepad.indexOf('isNavRevealed() && (pressed.lb || pressed.rb)');
    const pages = gamepad.indexOf("pageId === 'settings' || pageId === 'import'");
    assert.ok(shoulders > 0, 'the shoulders are not wired to the navigation cursor');
    assert.ok(shoulders < pages, 'the shoulders are consumed by the page before the bar sees them');
    assert.match(gamepad, /if \(isNavRevealed\(\) && \(pressed\.lb \|\| pressed\.rb\)\) \{\s*moveNavFocus\(pressed\.rb \? 1 : -1\);/,
      'the shoulders do not move the navigation cursor');
  });

  test('page focus steps bring the control into view', () => {
    assert.match(
      navigation,
      /function focusInView\(element\) \{\s*element\.focus\(\{ preventScroll: true \}\);\s*element\.scrollIntoView\(\{ block: 'nearest', inline: 'nearest' \}\);/,
      'a pad step can land on a control that is off screen',
    );
  });

  test('the on-screen keyboard keeps the field it edits above itself', () => {
    assert.match(osk, /setProperty\('--osk-h'/, 'the keyboard height is not published');
    assert.match(osk, /requestAnimationFrame\(keepInputVisible\)/, 'the field is never scrolled clear');
    assert.match(css, /body\.osk-open \.page \{[^}]*padding-bottom: calc\(var\(--osk-h, 280px\) \+ 32px\)/,
      'the page reserves no room for the keyboard');
  });

  test('the statistics page is walked and activated with the pad', () => {
    const stats = gamepad.slice(gamepad.indexOf('if (statsOpen)'), gamepad.indexOf('if (statsOpen)') + 1600);
    assert.match(stats, /getPageNavigationScope\('stats'\)/, 'the statistics page has no focus scope');
    assert.match(stats, /const stepFocus = \(dir\) => \{[\s\S]{0,400}?focusInView\(controls\[next\]\)/, 'the pad cannot walk the statistics page');
    assert.match(stats, /if \(pressed\.a\)[\s\S]{0,300}?\.click\?\.\(\)/, 'A cannot activate a statistics control');
  });

  test('the bar shows the shoulder keys only for a controller', () => {
    assert.match(html, /class="topnav-shoulder topnav-shoulder-left"[^>]*src="assets\/xbox-lb-removebg-preview\.png"/, 'the LB hint is missing');
    assert.match(html, /class="topnav-shoulder topnav-shoulder-right"[^>]*src="assets\/xbox-rb-removebg-preview\.png"/, 'the RB hint is missing');
    assert.match(css, /body\.gamepad-active #topnav\.revealed \.topnav-shoulder \{ display: block; \}/,
      'the shoulder hints are not tied to a connected controller');
    assert.match(css, /body\.gamepad-active \.page :is\(button, input, select, a\[href\]\):focus \{/,
      'pad focus on a page has no visible mark');
  });

  test('the top bar includes a power button opening the Sleep / Shut down / Quit menu', () => {
    assert.equal(countId('btn-power'), 1, 'power button is missing or duplicated');
    assert.equal(countId('power-overlay'), 1, 'power overlay is missing or duplicated');
    for (const id of ['btn-power-sleep', 'btn-power-shutdown', 'btn-power-quit', 'btn-power-cancel']) {
      assert.equal(countId(id), 1, `#${id} is missing or duplicated`);
    }
    assert.match(navigation, /'power-overlay': '#btn-power-cancel'/, 'power overlay Escape binding is missing');
  });

  test('post-game route restore matches against the sorted games list', () => {
    assert.match(
      app,
      /function restoreRouteMemory\(\) \{[\s\S]*?const index = games\.findIndex\(game => game\.id === rememberedId\);/,
      'restoreRouteMemory must index into the sorted games list, not allGames',
    );
  });
});

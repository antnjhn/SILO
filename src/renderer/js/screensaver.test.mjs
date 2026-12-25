import test from 'node:test';
import assert from 'node:assert/strict';

globalThis.window = { __TAURI__: { core: { invoke() {} }, event: { listen() {} } } };
const { padHasInput } = await import('./screensaver.js');

test('idle controllers and stick noise do not prevent the screensaver', () => {
  assert.equal(padHasInput(null), false);
  assert.equal(padHasInput({ connected: false, buttons: [], axes: [1] }), false);
  assert.equal(padHasInput({ connected: true, buttons: [{ pressed: false, value: 0 }], axes: [0.1, -0.4] }), false);
});

test('buttons, triggers and sticks outside the deadzone count as input', () => {
  for (const pad of [
    { buttons: [{ pressed: true, value: 1 }], axes: [] },
    { buttons: [{ pressed: false, value: 0.8 }], axes: [] },
    { buttons: [], axes: [-0.41] },
  ]) assert.equal(padHasInput({ connected: true, ...pad }), true);
});

import * as assert from 'node:assert';
import { test, describe } from 'node:test';
import { fmtDate } from './utils.js';

describe('fmtDate relative last played labels', () => {
  const now = new Date('2026-12-23T12:00:00Z');
  const ago = (ms) => new Date(now.getTime() - ms).toISOString();

  test('missing or invalid dates return Never', () => {
    assert.equal(fmtDate(null, now), 'Never');
    assert.equal(fmtDate('', now), 'Never');
    assert.equal(fmtDate('not-a-date', now), 'Never');
  });

  test('recent timestamps show relative minutes and hours instead of Today', () => {
    assert.equal(fmtDate(ago(10_000), now), 'Just now');
    assert.equal(fmtDate(ago(60_000), now), '1 min ago');
    assert.equal(fmtDate(ago(20 * 60_000), now), '20 mins ago');
    assert.equal(fmtDate(ago(60 * 60_000), now), '1 hour ago');
    assert.equal(fmtDate(ago(5 * 60 * 60_000), now), '5 hours ago');
  });

  test('older timestamps use Yesterday, days, weeks, and date', () => {
    assert.equal(fmtDate(ago(25 * 60 * 60_000), now), 'Yesterday');
    assert.equal(fmtDate(ago(3 * 86_400_000), now), '3d ago');
    assert.equal(fmtDate(ago(14 * 86_400_000), now), '2w ago');
    assert.equal(fmtDate('2026-10-05T12:00:00Z', now), '5 Oct');
  });

  test('future clock skew clamps to Just now', () => {
    assert.equal(fmtDate(new Date(now.getTime() + 60_000).toISOString(), now), 'Just now');
  });
});

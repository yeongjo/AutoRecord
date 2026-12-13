import assert from 'node:assert/strict';
import { test } from 'node:test';
import { scoreHeight, scoreTicks } from './scoreScale.ts';

test('linear scale puts the maximum at the top with evenly spaced ticks', () => {
  assert.equal(scoreHeight(0, .2), 0);
  assert.equal(scoreHeight(.1, .2), .5);
  assert.equal(scoreHeight(.2, .2), 1);
  scoreTicks(.2).forEach((tick, i) => assert.ok(Math.abs(tick - i * 5) < 1e-10));
  assert.equal(scoreHeight(.5), .5);
  assert.equal(scoreHeight(-1), 0);
  assert.equal(scoreHeight(2), 1);
  assert.equal(scoreHeight(NaN), 0);
});

import assert from 'node:assert/strict';
import { test } from 'node:test';
import { entries, fit, graphSegments, sourceTime, split, trim, validClips } from './timeline.ts';

test('trimming preserves order and can expand into excluded intervals', () => {
  const clips = [{ start: 0, end: 3, selected: false }, { start: 3, end: 7, selected: true }, { start: 7, end: 9, selected: true }];
  const expanded = trim(clips, 1, 'start', 1, 9);
  assert.equal(expanded[0].end, 1);
  assert.equal(expanded[1].start, 1);
  assert.equal(trim(expanded, 1, 'end', 10, 9)[1].end, 7);
  assert.equal(validClips(expanded, 9), true);
  assert.equal(clips[0].end, 3);
});
test('split avoids empty pieces and concatenated positions skip gaps', () => {
  const clips = [{ start: 1, end: 3, selected: true }, { start: 3, end: 8, selected: false }, { start: 8, end: 9, selected: true }];
  assert.equal(split(clips, 1).length, 3);
  assert.equal(split(clips, 2).length, 4);
  assert.deepEqual(entries(clips).map(entry => entry.position), [0, 2]);
  assert.equal(validClips(split(clips, 2), 9), true);
  assert.equal(validClips([{ start: 0, end: NaN, selected: true }], 9), false);
  assert.equal(validClips([{ start: 0, end: 4, selected: true }, { start: 3, end: 5, selected: true }], 9), false);
});
test('fitting long recordings shows the first selected clip and fits the selected span', () => {
  const clips = [{ start: 3600, end: 7200, selected: true }, { start: 8000, end: 8100, selected: true }];
  const source = fit(clips, 10000, 900, 'source');
  assert.equal((8100 - 3600) * source.scale, 900);
  assert.equal(source.scrollLeft, 3600 * source.scale);
  assert.equal(fit(clips, 10000, 900, 'clips').scrollLeft, 0);
  assert.equal(fit([], 10000, 900, 'source').scale * 10000, 900);
  assert.ok(Number.isFinite(fit([], 0, 0, 'clips').scale));
});
test('score curves and graph seeking remove excluded gaps without connecting unrelated clips', () => {
  const clips = [{ start: 1, end: 3, selected: true }, { start: 3, end: 8, selected: false }, { start: 8, end: 9, selected: true }];
  const points = [[0, .1], [1, .2], [2, .8], [3, .6], [8, .9]];
  assert.deepEqual(graphSegments(points, clips, 'clips'), [[[0, .2], [1, .8]], [[2, .9]]]);
  assert.deepEqual(graphSegments(points, clips, 'source'), [points]);
  assert.equal(sourceTime(clips, 'clips', 2, 9), 8);
  assert.equal(sourceTime(clips, 'clips', 10, 9), 9);
  assert.equal(sourceTime([], 'clips', 2, 9), 0);
  assert.equal(sourceTime(clips, 'source', -2, 9), 0);
});

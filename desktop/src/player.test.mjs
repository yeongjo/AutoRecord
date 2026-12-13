import assert from 'node:assert/strict';
import { test } from 'node:test';
import { createPlayer, partAt } from './player.ts';
import { dropPoints, nextJump } from './timeline.ts';

const clips = [{ start: 2, end: 4, selected: true }, { start: 4, end: 6, selected: false }, { start: 6, end: 9, selected: true }];

test('a recording can be dropped before the first clip, between clips and after the last', () => {
  assert.deepEqual(dropPoints(clips, 10, 'source'), [{ at: 2, x: 2 }, { at: 4, x: 4 }, { at: 9, x: 9 }]);
  assert.deepEqual(dropPoints(clips, 10, 'clips'), [{ at: 2, x: 0 }, { at: 4, x: 2 }, { at: 9, x: 5 }]);
  assert.deepEqual(dropPoints([], 10, 'clips'), [{ at: 10, x: 0 }]);
});

const parts = [{ start: 0, in: 0, out: 4, url: 'a' }, { start: 4, in: 0, out: 3, url: 'b' }, { start: 7, in: 4, out: 10, url: 'a2' }];

// Like a media element: a new source or a seek leaves it without a picture until `load()`.
function fake() {
  let source = '', time = 0;
  return {
    style: {}, paused: true, ended: false, seeking: false, readyState: 0, playbackRate: 1, defaultPlaybackRate: 1, muted: false, volume: 1, sources: 0,
    get src() { return source; },
    set src(value) { source = value; this.sources++; time = 0; this.readyState = 0; this.playbackRate = this.defaultPlaybackRate; this.paused = true; this.ended = false; },
    get currentTime() { return time; },
    set currentTime(value) { time = value; this.seeking = true; this.ended = false; },
    load() { this.seeking = false; this.readyState = 4; },
    play() { this.paused = false; return Promise.resolve(); },
    pause() { this.paused = true; },
    advance(value) { time = value; },
  };
}
function setup() {
  const a = fake(), b = fake();
  const player = createPlayer([() => a, () => b], parts);
  player.start(); a.load();
  return { a, b, player };
}
const front = (a, b) => a.style.zIndex === '1' ? a : b;

test('the next source is loaded ahead and takes the screen at the boundary at the same speed', () => {
  const { a, b, player } = setup();
  assert.deepEqual([0, 3.9, 4, 6.9, 7, 99].map(time => partAt(parts, time)), [0, 0, 1, 1, 2, 2]);
  void player.play();
  player.playbackRate = player.defaultPlaybackRate = 1.6;
  player.plan({ from: 4, to: 4 });
  assert.equal(b.src, 'b');
  assert.equal(front(a, b), a);
  b.load();
  a.advance(3.9); player.tick();
  assert.equal(front(a, b), a, 'not before the boundary');
  a.advance(4); player.tick();
  assert.equal(front(a, b), b);
  assert.deepEqual([b.paused, a.paused, b.playbackRate, player.currentTime, player.seeking], [false, true, 1.6, 4, false]);
  // And back into the first element for the part after.
  player.plan({ from: 7, to: 7 });
  assert.equal(a.src, 'a2');
  assert.equal(a.currentTime, 4, 'the third part starts four seconds into its source');
  a.load(); b.advance(3); b.ended = true; b.paused = true; player.tick();
  assert.equal(front(a, b), a);
  assert.deepEqual([a.paused, a.playbackRate, player.currentTime], [false, 1.6, 7]);
});

test('a boundary reached before the preload finished keeps the old picture and then continues', () => {
  const { a, b, player } = setup();
  void player.play();
  player.plan({ from: 4, to: 4 });
  a.advance(4); a.ended = true; a.paused = true; player.tick();
  assert.equal(front(a, b), a, 'the last picture stays');
  assert.deepEqual([player.paused, player.seeking, player.readyState, player.currentTime], [false, true, 0, 4]);
  player.plan(null); player.tick();
  b.load(); player.tick();
  assert.equal(front(a, b), b);
  assert.equal(b.paused, false);
});

test('seeking to another source, play and pause while it loads', () => {
  const { a, b, player } = setup();
  player.plan({ from: 4, to: 4 }); b.load();
  player.currentTime = 8;
  assert.equal(player.currentTime, 8, 'the target is reported while the other source loads');
  assert.equal(front(a, b), a);
  assert.equal(b.currentTime, 5);
  void player.play(); player.pause(); b.load(); player.tick();
  assert.equal(front(a, b), b);
  assert.equal(b.paused, true);
  // Backwards again, into the part before.
  player.currentTime = 5;
  assert.equal(a.src, 'b');
  void player.play(); a.load(); player.tick();
  assert.equal(front(a, b), a);
  assert.deepEqual([a.paused, player.currentTime], [false, 5]);
});

test('seeking within a source moves the element on screen, and forgets the planned jump', () => {
  const { a, b, player } = setup();
  void player.play();
  player.plan({ from: 1, to: 3 }); b.load();
  player.currentTime = 2; a.load();
  player.tick();
  assert.equal(front(a, b), a, 'seeking past the jump does not take it');
  assert.equal(a.currentTime, 2);
  player.plan({ from: 2.5, to: 8 }); b.load();
  a.advance(2.5); player.tick();
  assert.equal(front(a, b), b, 'a gap inside the clips view is jumped without waiting');
  assert.equal(player.currentTime, 8);
});

test('going back to where an element was first prepared seeks it again', () => {
  const { a, b, player } = setup();
  void player.play();
  player.currentTime = 5; b.load(); player.tick();
  b.advance(2); player.plan({ from: 7, to: 7 }); a.load(); b.advance(3); player.tick();
  assert.equal(front(a, b), a);
  player.currentTime = 5;
  assert.equal(b.currentTime, 1);
  b.load(); player.tick();
  assert.deepEqual([front(a, b) === b, player.currentTime], [true, 5]);
});

test('a paused seek to the end does not jump ahead', () => {
  const { a, player } = setup();
  player.currentTime = 4 - .001; a.load();
  player.tick();
  assert.equal(a.src, 'a');
});

test('the next jump is the next change of source, however many clips come before it', () => {
  const at = [{ start: 0 }, { start: 10 }, { start: 20 }];
  const list = [{ start: 1, end: 3, selected: true }, { start: 4, end: 5, selected: true }, { start: 8, end: 12, selected: true }, { start: 14, end: 15, selected: false }, { start: 16, end: 20, selected: true }, { start: 25, end: 27, selected: true }];
  assert.deepEqual(nextJump(list, 'source', 2, at), { from: 10, to: 10 });
  assert.equal(nextJump(list, 'source', 21, at), null);
  assert.deepEqual(nextJump(list, 'clips', 2, at), { from: 10, to: 10 }, 'gaps inside a source are not preloaded');
  assert.deepEqual(nextJump(list, 'clips', 17, at), { from: 20, to: 25 }, 'a clip that ends on the boundary goes straight to the next clip');
  assert.deepEqual(nextJump([list[0], list[4]], 'clips', 2, at), { from: 3, to: 16 }, 'a later clip in another source');
  assert.equal(nextJump(list, 'clips', 26, at), null);
});

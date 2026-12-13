import assert from 'node:assert/strict';
import { test } from 'node:test';
import { scrubHandlers } from './scrub.ts';

test('scrubbing seeks immediately and throughout captured drag, then releases', () => {
  const positions = [];
  let captured = false;
  const element = { getBoundingClientRect: () => ({ left: 20 }), setPointerCapture: () => { captured = true; }, hasPointerCapture: () => captured, releasePointerCapture: () => { captured = false; } };
  const event = { currentTarget: element, target: { closest: () => null }, pointerId: 1, button: 0, clientX: 30, preventDefault() { this.prevented = true; } };
  const handlers = scrubHandlers((x, left) => positions.push(x - left));
  handlers.onPointerMove(event);
  assert.equal(positions.length, 0);
  handlers.onPointerDown(event);
  assert.equal(event.prevented, true);
  event.clientX = 60;
  handlers.onPointerMove(event);
  event.clientX = 90;
  handlers.onPointerUp(event);
  assert.deepEqual(positions, [10, 40, 70]);
  assert.equal(captured, false);
  handlers.onPointerMove(event);
  assert.equal(positions.length, 3);
  event.target.closest = () => ({});
  handlers.onPointerDown(event);
  assert.equal(captured, false);
});

test('cancel ends drag and secondary buttons do not seek', () => {
  let captured = false;
  let updates = 0;
  const handlers = scrubHandlers(() => updates++);
  const event = { button: 2, pointerId: 1, target: { closest: () => null }, currentTarget: { hasPointerCapture: () => captured, releasePointerCapture: () => { captured = false; } } };
  handlers.onPointerDown(event);
  assert.equal(updates, 0);
  captured = true;
  handlers.onPointerCancel(event);
  assert.equal(captured, false);
});

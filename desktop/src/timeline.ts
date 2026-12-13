import type { Clip } from './api';

export function sourceTime(clips: Clip[], view: 'source' | 'clips', seconds: number, duration: number) {
  if (view === 'source') return Math.max(0, Math.min(duration, seconds));
  const chosen = entries(clips);
  const entry = chosen.find(item => seconds < item.position + item.clip.end - item.clip.start);
  return entry ? entry.clip.start + Math.max(0, seconds - entry.position) : (chosen.at(-1)?.clip.end ?? 0);
}

export function graphSegments(points: [number, number][], clips: Clip[], view: 'source' | 'clips') {
  if (view === 'source') return [points];
  let cursor = 0;
  return entries(clips).map(({ clip, position }) => {
    while (cursor < points.length && points[cursor][0] < clip.start) cursor++;
    const segment: [number, number][] = [];
    while (cursor < points.length && points[cursor][0] < clip.end) {
      segment.push([position + points[cursor][0] - clip.start, points[cursor][1]]);
      cursor++;
    }
    return segment;
  }).filter(segment => segment.length);
}

export function entries(clips: Clip[]) {
  let position = 0;
  return clips.flatMap((clip, index) => {
    if (!clip.selected) return [];
    const entry = { clip, index, position };
    position += clip.end - clip.start;
    return [entry];
  });
}

export function fit(clips: Clip[], duration: number, width: number, view: 'source' | 'clips') {
  const selected = entries(clips);
  const start = view === 'source' && selected.length ? selected[0].clip.start : 0;
  const end = view === 'source'
    ? (selected.length ? selected[selected.length - 1].clip.end : duration)
    : selected.reduce((total, item) => total + item.clip.end - item.clip.start, 0) || 1;
  const scale = Math.max(1, width) / Math.max(.05, end - start);
  return { scale, scrollLeft: start * scale };
}

export function trim(clips: Clip[], index: number, edge: 'start' | 'end', value: number, duration: number) {
  const result = clips.map(clip => ({ ...clip }));
  const clip = result[index], previous = result[index - 1], next = result[index + 1];
  const low = edge === 'start' ? (previous ? (previous.selected ? previous.end : previous.start + .05) : 0) : clip.start + .05;
  const high = edge === 'start' ? clip.end - .05 : (next ? (next.selected ? next.start : next.end - .05) : duration);
  if (low > high) return clips;
  clip[edge] = Math.max(low, Math.min(high, value));
  if (edge === 'start' && previous && !previous.selected) previous.end = clip.start;
  if (edge === 'end' && next && !next.selected) next.start = clip.end;
  return result;
}

export function validClips(value: unknown, duration: number): value is Clip[] {
  if (!Array.isArray(value) || value.length > 10000) return false;
  let end = 0;
  for (const clip of value) {
    if (!clip || !Number.isFinite(clip.start) || !Number.isFinite(clip.end) || typeof clip.selected !== 'boolean'
      || clip.start < end || clip.start < 0 || clip.start >= clip.end || clip.end > duration) return false;
    end = clip.end;
  }
  return true;
}

/** Shift+click: every visible clip between the anchor and the target, in either direction. */
export function rangeSelect(clips: Clip[], anchor: number, target: number) {
  const low = Math.min(anchor, target), high = Math.max(anchor, target);
  return entries(clips).map(entry => entry.index).filter(index => index >= low && index <= high);
}

/**
 * Where playback of a joined timeline next changes source: at the next boundary, or in the clips view
 * when the following clips continue in another one. Gaps within a source are ordinary seeks.
 */
export function nextJump(clips: Clip[], view: 'source' | 'clips', time: number, parts: { start: number }[]) {
  const boundary = parts.find(part => part.start > time + .005)?.start;
  if (boundary === undefined) return null;
  if (view === 'source') return { from: boundary, to: boundary };
  let from = time;
  for (const { clip } of entries(clips)) {
    if (clip.end - .005 <= time) continue;
    if (clip.start >= boundary - .005) return { from, to: clip.start };
    if (clip.end > boundary + .005) return { from: boundary, to: boundary };
    from = clip.end;
  }
  return null;
}

/** The clip under the playhead. At a shared boundary the clip that starts there wins. */
export function clipAt(clips: Clip[], at: number, preferred: number | null) {
  const hit = clips.findIndex(clip => clip.selected && clip.start - .005 <= at && at < clip.end - .005);
  if (hit >= 0) return hit;
  const atEnd = (clip: Clip | undefined) => !!clip?.selected && clip.start <= at && at <= clip.end + .005;
  if (preferred !== null && atEnd(clips[preferred])) return preferred;
  const index = clips.findIndex(atEnd);
  return index < 0 ? null : index;
}

/** Q / W: cut the current clip's head or tail at the playhead. */
export function trimAt(clips: Clip[], at: number, edge: 'start' | 'end', duration: number, preferred: number | null) {
  const inside = (clip: Clip | undefined) => !!clip?.selected && clip.start < at && at < clip.end;
  const index = preferred !== null && inside(clips[preferred]) ? preferred : clips.findIndex(inside);
  return index < 0 ? null : { index, clips: trim(clips, index, edge, at, duration) };
}

/**
 * Where a dragged recording can go: before the first clip or after any clip.
 * `at` is the timeline second to insert at, `x` where that shows in the current view.
 */
export function dropPoints(clips: Clip[], duration: number, view: 'source' | 'clips') {
  const chosen = entries(clips);
  if (!chosen.length) return [{ at: duration, x: view === 'source' ? duration : 0 }];
  return [{ at: chosen[0].clip.start, x: view === 'source' ? chosen[0].clip.start : 0 },
    ...chosen.map(({ clip, position }) => ({ at: clip.end, x: view === 'source' ? clip.end : position + clip.end - clip.start }))];
}

export function split(clips: Clip[], at: number) {
  return clips.flatMap(clip => clip.selected && clip.start < at && at < clip.end
    ? [{ ...clip, end: at }, { ...clip, start: at }] : [clip]);
}

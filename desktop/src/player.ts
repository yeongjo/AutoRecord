/** One source range of a joined timeline: it starts at `start` and plays `url` from `in` to `out`. */
export type Part = { part_id: string; title: string; start: number; in: number; out: number; url: string; thumbnail?: string };

/** While playing, reaching timeline second `from` continues at `to`. */
export type Jump = { from: number; to: number };

export function partAt(parts: Part[], time: number) {
  let index = parts.length - 1;
  while (index > 0 && time < parts[index].start - .0005) index--;
  return index;
}

/**
 * Makes two media elements play several sources as one timeline. It offers the parts of
 * HTMLMediaElement the editor uses, with `currentTime` in timeline seconds.
 *
 * One element is on screen. The other is loaded and seeked to where playback goes next, then they
 * swap. A jump it is not ready for leaves the last picture up and continues when the other one is.
 */
export function createPlayer(elements: (() => HTMLMediaElement | null)[], parts: Part[]) {
  let front = 0;
  const holds = [{ part: 0, time: 0 }, { part: -1, time: 0 }];
  let waiting: { time: number; playing: boolean } | null = null;
  let jump: Jump | null = null;
  const shown = () => elements[front]();
  const spare = () => elements[1 - front]();
  const local = (part: number, time: number) => parts[part].in + time - parts[part].start;
  const prepared = (time: number) => holds[1 - front].part === partAt(parts, time) && Math.abs(holds[1 - front].time - time) < .05;
  const prepare = (time: number) => {
    const media = spare();
    if (!media || prepared(time)) return;
    const part = partAt(parts, time);
    if (holds[1 - front].part !== part) media.src = parts[part].url;
    // Before the metadata has loaded this sets where loading starts.
    media.currentTime = local(part, time);
    holds[1 - front] = { part, time };
  };
  /** Puts the prepared element on screen once it has a picture to show. */
  const swap = () => {
    const old = shown(), media = spare();
    if (!waiting || !old || !media || media.seeking || media.readyState < 2) return;
    const { playing } = waiting;
    waiting = null;
    // Loading a source resets the rate, so it is copied over at the last moment.
    media.defaultPlaybackRate = old.defaultPlaybackRate;
    media.playbackRate = old.playbackRate;
    media.muted = old.muted;
    media.volume = old.volume;
    front = 1 - front;
    // The element going off screen keeps its source but no longer sits where it was prepared.
    holds[1 - front].time = NaN;
    if (playing) void media.play().catch(() => {});
    media.style.zIndex = '1'; old.style.zIndex = '0';
    old.pause();
  };
  const player = {
    element: shown,
    get currentTime() {
      if (waiting) return waiting.time;
      const media = shown(), part = holds[front].part;
      return media ? parts[part].start + media.currentTime - parts[part].in : 0;
    },
    set currentTime(time: number) {
      jump = null;
      const media = shown(), part = partAt(parts, time);
      if (!media) return;
      if (!waiting && part === holds[front].part && !prepared(time)) {
        holds[front].time = time;
        media.currentTime = local(part, time);
        return;
      }
      waiting = { time, playing: !player.paused };
      media.pause();
      prepare(time);
      swap();
    },
    get paused() { return waiting ? !waiting.playing : shown()?.paused ?? true; },
    get seeking() { return !!waiting || !!shown()?.seeking; },
    get readyState() { return waiting ? 0 : shown()?.readyState ?? 0; },
    get muted() { return shown()?.muted ?? false; },
    get volume() { return shown()?.volume ?? 1; },
    get playbackRate() { return shown()?.playbackRate ?? 1; },
    set playbackRate(rate: number) { const media = shown(); if (media) media.playbackRate = rate; },
    get defaultPlaybackRate() { return shown()?.defaultPlaybackRate ?? 1; },
    set defaultPlaybackRate(rate: number) { const media = shown(); if (media) media.defaultPlaybackRate = rate; },
    play(): Promise<void> {
      if (waiting) { waiting.playing = true; return Promise.resolve(); }
      const media = shown();
      if (!media) return Promise.resolve();
      // Play after the very end starts over, like a single file does.
      if (media.ended && holds[front].part === parts.length - 1 && parts.length > 1) { player.currentTime = 0; return player.play(); }
      return media.play();
    },
    pause() { if (waiting) waiting.playing = false; shown()?.pause(); },
    /** Where playback will have to go next, so that it can be loaded ahead of time. */
    plan(next: Jump | null) {
      if (waiting) return;
      jump = next;
      if (next) prepare(next.to);
    },
    /** Call every frame and on media events. */
    tick() {
      if (waiting) { swap(); return; }
      const media = shown();
      if (!media || (media.paused && !media.ended)) return;
      const part = holds[front].part, end = parts[part].start + parts[part].out - parts[part].in;
      if (jump && player.currentTime >= jump.from - .005) { const { to } = jump; go(to); }
      else if (part < parts.length - 1 && (media.ended || media.currentTime >= parts[part].out - .005)) go(jump && jump.from >= end - .5 ? jump.to : end);
    },
    start() {
      const media = shown(), other = spare();
      if (!media) return;
      media.src = parts[0].url;
      media.style.zIndex = '1'; if (other) other.style.zIndex = '0';
    },
  };
  /** An automatic jump: playback carries on, even from an element that has just ended. */
  const go = (time: number) => {
    player.currentTime = time;
    if (waiting) { waiting.playing = true; swap(); } else void shown()?.play().catch(() => {});
  };
  return player;
}

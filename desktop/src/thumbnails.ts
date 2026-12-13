import { partAt, type Part } from './player';

export function createThumbnails(url: string, frameWidth = 160, quality = .65) {
  const video = document.createElement('video');
  const canvas = document.createElement('canvas');
  const controller = new AbortController();
  const cache = new Map<number, string>();
  let queue: Promise<void> = Promise.resolve();
  video.crossOrigin = 'anonymous';
  video.muted = true;
  video.preload = 'auto';
  canvas.width = frameWidth; canvas.height = Math.round(frameWidth * 9 / 16);

  const wait = (event: string, start: () => void) => new Promise<void>((resolve, reject) => {
    const finish = (error?: string) => {
      clearTimeout(timer);
      video.removeEventListener(event, loaded);
      video.removeEventListener('error', failed);
      controller.signal.removeEventListener('abort', aborted);
      if (error) reject(new Error(error)); else resolve();
    };
    const loaded = () => finish();
    const failed = () => finish('썸네일을 읽지 못했습니다. 영상과 코덱을 확인하세요.');
    const aborted = () => finish('썸네일 생성을 종료했습니다.');
    const timer = setTimeout(() => finish('썸네일 생성 시간이 초과됐습니다.'), 10000);
    video.addEventListener(event, loaded, { once: true });
    video.addEventListener('error', failed, { once: true });
    controller.signal.addEventListener('abort', aborted, { once: true });
    if (controller.signal.aborted) { aborted(); return; }
    try { start(); } catch { failed(); }
  });
  // Decode only when a visible clip first requests a frame.
  let ready: Promise<void> | undefined;
  return {
    frame(at: number, active: () => boolean): Promise<string | null> {
      const task = queue.then(async () => {
        if (!active() || controller.signal.aborted) return null;
        ready ??= wait('loadeddata', () => { video.src = url; });
        await ready;
        if (!active() || controller.signal.aborted) return null;
        const seconds = Math.max(0, Math.min(video.duration - .02, Math.floor(at * 4) / 4));
        if (cache.has(seconds)) return cache.get(seconds)!;
        if (Math.abs(video.currentTime - seconds) > .01 || video.readyState < 2) {
          await wait('seeked', () => { video.currentTime = seconds; });
        }
        if (!active() || controller.signal.aborted) return null;
        const context = canvas.getContext('2d')!;
        const scale = Math.min(canvas.width / video.videoWidth, canvas.height / video.videoHeight);
        const width = video.videoWidth * scale, height = video.videoHeight * scale;
        context.fillStyle = '#08090d'; context.fillRect(0, 0, canvas.width, canvas.height);
        context.drawImage(video, (canvas.width - width) / 2, (canvas.height - height) / 2, width, height);
        const image = canvas.toDataURL('image/jpeg', quality);
        if (cache.size >= 200) cache.delete(cache.keys().next().value!);
        cache.set(seconds, image);
        return image;
      });
      queue = task.then(() => {}, () => {});
      return task;
    },
    close() { controller.abort(); cache.clear(); video.removeAttribute('src'); video.load(); },
  };
}

export type Thumbnails = ReturnType<typeof createThumbnails>;

/** Thumbnails of a joined timeline: each time is read from the source that covers it. */
export function joinThumbnails(parts: Part[]): Thumbnails {
  const sources = parts.map(part => createThumbnails(part.thumbnail ?? part.url));
  return {
    frame(at, active) { const index = partAt(parts, at); return sources[index].frame(parts[index].in + at - parts[index].start, active); },
    close() { sources.forEach(source => source.close()); },
  };
}

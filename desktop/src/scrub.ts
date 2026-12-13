import type { PointerEvent } from 'react';

export function scrubHandlers(seek: (clientX: number, left: number) => void) {
  const update = (event: PointerEvent<HTMLElement>) => seek(event.clientX, event.currentTarget.getBoundingClientRect().left);
  return {
    onPointerDown(event: PointerEvent<HTMLElement>) {
      if (event.button !== 0 || (event.target as HTMLElement).closest('button,input')) return;
      event.preventDefault();
      // preventDefault keeps focus in a number field, which would then take Delete and the shortcuts.
      (globalThis.document?.activeElement as HTMLElement | null)?.blur?.();
      event.currentTarget.setPointerCapture(event.pointerId);
      update(event);
    },
    onPointerMove(event: PointerEvent<HTMLElement>) {
      if (event.currentTarget.hasPointerCapture(event.pointerId)) update(event);
    },
    onPointerUp(event: PointerEvent<HTMLElement>) {
      if (event.currentTarget.hasPointerCapture(event.pointerId)) {
        update(event);
        event.currentTarget.releasePointerCapture(event.pointerId);
      }
    },
    onPointerCancel(event: PointerEvent<HTMLElement>) {
      if (event.currentTarget.hasPointerCapture(event.pointerId)) event.currentTarget.releasePointerCapture(event.pointerId);
    },
  };
}

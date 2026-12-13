export function scoreHeight(score: number, maximum = 1): number {
  const value = Number.isFinite(score) ? Math.max(0, Math.min(1, score)) : 0;
  return Math.min(1, value / maximum);
}

export const scoreTicks = (maximum: number) => [0, .25, .5, .75, 1].map(fraction => fraction * maximum * 100);

"""Bound the graph payload while preserving short laughter peaks."""
import math


def score_series(project):
    duration = project['duration']
    if type(duration) not in (int, float) or not math.isfinite(duration) or duration <= 0:
        raise ValueError('Invalid recording duration')
    samples = project.get('samples', [])
    sources = sorted({row['source'] for row in samples})
    if len(sources) > 64:
        raise ValueError('Too many audio sources')
    bins = min(2000, 8000 // max(1, len(sources)))
    step = duration / bins
    buckets = {source: {} for source in sources}
    for row in samples:
        at, score = row['seconds'], row['laughter_score']
        if (type(at) not in (int, float) or type(score) not in (int, float)
                or not math.isfinite(at) or not math.isfinite(score)
                or not 0 <= at <= duration or not 0 <= score <= 1):
            raise ValueError('Invalid saved laughter score')
        bucket = min(bins - 1, int(at / step))
        previous = buckets[row['source']].get(bucket)
        if previous is None or score > previous[1]:
            buckets[row['source']][bucket] = [at, score]
    return dict(available='samples' in project, step=step,
                series=[dict(source=source, points=[values[key] for key in sorted(values)])
                        for source, values in buckets.items()])

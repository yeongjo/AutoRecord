import unittest

from score_graph import score_series


class ScoreGraphTests(unittest.TestCase):
    def test_bounded_points_preserve_a_short_peak_and_separate_sources(self):
        samples = [dict(seconds=index / 10, source=source, laughter_score=.05)
                   for source in ('mic', 'desktop') for index in range(30000)]
        samples.append(dict(seconds=100.03, source='mic', laughter_score=.99))
        graph = score_series(dict(duration=3000, samples=samples))
        self.assertTrue(graph['available'])
        self.assertEqual(len(graph['series']), 2)
        self.assertTrue(all(len(series['points']) <= 2000 for series in graph['series']))
        mic = next(series for series in graph['series'] if series['source'] == 'mic')
        self.assertIn([100.03, .99], mic['points'])
        self.assertEqual(mic['points'], sorted(mic['points']))

    def test_old_projects_and_invalid_saved_scores(self):
        self.assertFalse(score_series(dict(duration=10))['available'])
        for score in (float('nan'), 1.1, -1, True):
            with self.assertRaises(ValueError):
                score_series(dict(duration=10, samples=[dict(seconds=1, source='mic', laughter_score=score)]))


if __name__ == '__main__':
    unittest.main()

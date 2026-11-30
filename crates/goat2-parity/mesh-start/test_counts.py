import unittest

from counts import count, gates
from fake_pen import first_response


class CountsTest(unittest.TestCase):
    def test_unknown_first_control_op(self):
        self.assertEqual(first_response({'op': 'nonesuch'}, {}), {'error': 'unknown op "nonesuch"'})
        self.assertEqual(first_response({'op': 'watch.snapshot'}, {'t': 'snapshot'}), {'t': 'snapshot'})
        self.assertEqual(first_response({'op': 'service.register', 'name': 'goat2', 'port': 5}, {})['t'], 'registered')
    def test_cutoffs_and_probe(self):
        events = [
            {'at': 1, 'kind': 'dial_start', 'streamId': 1},
            {'at': 2, 'kind': 'stream_open', 'streamId': 1},
            {'at': 3, 'kind': 'hello_sent', 'streamId': 1},
            {'at': 4, 'kind': 'stream_close', 'streamId': 1},
            {'at': 5, 'kind': 'dial_start', 'streamId': 2},
            {'at': 6, 'kind': 'stream_open', 'streamId': 2},
            {'at': 7, 'kind': 'subscribe_cards', 'streamId': 2},
        ]
        self.assertEqual(count(events, 3)['bindingProbes'], 0)
        self.assertEqual(count(events, 4)['bindingProbes'], 1)
        result = count(events, 7)
        self.assertEqual((result['peerLines'], result['cardSubscriptions'], result['dialStarts']), (1, 1, 2))
        self.assertEqual(result['peerLinesOpened'], 2)
        self.assertEqual(result['startsWithoutOpen'], 0)
        self.assertFalse(gates(result)['zeroPeerLinesOpened'])
        self.assertFalse(gates(result)['zeroCardSubscriptions'])

    def test_each_gate_fails_independently(self):
        self.assertEqual(gates({'peerLinesOpened': 1, 'cardSubscriptions': 0}),
                         {'zeroPeerLinesOpened': False, 'zeroCardSubscriptions': True})
        self.assertEqual(gates({'peerLinesOpened': 0, 'cardSubscriptions': 1}),
                         {'zeroPeerLinesOpened': True, 'zeroCardSubscriptions': False})

    def test_closed_probe_still_fails_cumulative_gate(self):
        events = [{'at': 1, 'kind': 'stream_open', 'streamId': 1},
                  {'at': 2, 'kind': 'hello_sent', 'streamId': 1},
                  {'at': 3, 'kind': 'stream_close', 'streamId': 1}]
        sample = count(events, 3)
        self.assertEqual(sample['peerLines'], 0)
        self.assertFalse(gates(sample)['zeroPeerLinesOpened'])

    def test_missing_open_is_error(self):
        with self.assertRaises(ValueError):
            count([{'at': 1, 'kind': 'stream_close', 'streamId': 7}], 1)


if __name__ == '__main__':
    unittest.main()

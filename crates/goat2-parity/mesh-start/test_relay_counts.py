import unittest
from counts import count, relay_counts, relay_sessions


class RelayCountsTest(unittest.TestCase):
    def test_counts_and_window_bound(self):
        relay = [{'ev': 'start', 'ts_ms': 0, 'wall_ms': 1000},
                 {'ev': 'msg', 'node': 'n1', 'sid': 1, 'kind': 'data', 'role': 'client', 'ts_ms': 2},
                 {'ev': 'session_open', 'from': 'self', 'to': 'n1', 'ts_ms': 3},
                 {'ev': 'service_open', 'from': 'self', 'to': 'n1', 'name': 'goat2', 'ts_ms': 4},
                 {'ev': 'msg', 'node': 'n1', 'sid': 1, 'kind': 'data', 'role': 'client', 'ts_ms': 5},
                 {'ev': 'msg', 'node': 'n1', 'sid': 1, 'kind': 'data', 'role': 'client', 'ts_ms': 6},
                 {'ev': 'service_close', 'from': 'self', 'to': 'n1', 'name': 'goat2', 'result': 'piped', 'ts_ms': 7},
                 {'ev': 'msg', 'node': 'n1', 'sid': 1, 'kind': 'data', 'role': 'client', 'ts_ms': 9}]
        remote = [{'kind': 'cards_caught_up', 'member': '1', 'at': 1006}]
        r = relay_counts(relay, remote, {1: 'n1'}, 'self', 1008)
        self.assertEqual((r['relayMessages'], r['meshSessionsOpenedByObserved'], r['serviceStreamsOpenedByObserved']), (3, 1, 1))
        self.assertEqual(r['serviceCloseResults'], {'piped': 1})
        self.assertEqual(r['dialWindowBoundsPerMember']['1']['messagesUpperBound'], 2)
        self.assertIn('not round trips', r['dialWindowBoundsPerMember']['1']['label'])
        self.assertEqual(r['relayPairsTotal'], 0)
        r = relay_counts(relay, remote, {1: 'n1'}, 'self', 1008, 1001)
        self.assertEqual(r['dialWindowBoundsPerMember']['1']['messagesUpperBound'], 3)

    def test_interleaved_sessions_and_sid_zero(self):
        lines = [
            {'node': 'a', 'sid': 1, 'role': 'client', 'kind': 'data'},
            {'node': 'a', 'sid': 2, 'role': 'client', 'kind': 'data'},
            {'node': 'a', 'sid': 1, 'role': 'node', 'kind': 'data'},
            {'node': 'a', 'sid': 2, 'role': 'node', 'kind': 'data'},
            {'node': 'a', 'sid': 1, 'role': 'client', 'kind': 'data'},
            {'node': 'a', 'sid': 1, 'role': 'node', 'kind': 'data'},
            {'node': 'a', 'sid': 0, 'role': 'node', 'kind': 'auth'},
        ]
        grouped = relay_sessions(lines)
        self.assertEqual(grouped[('a', 1)]['clientToNodeTransitions'], 2)
        self.assertEqual(grouped[('a', 2)]['clientToNodeTransitions'], 1)
        self.assertEqual(grouped[('a', 0)]['messages'], 1)
        self.assertEqual(grouped[('a', 0)]['directionChanges'], 0)

    def test_probe_and_live_link(self):
        remote = [{'kind': 'stream_open', 'at': 1, 'streamId': 1},
                  {'kind': 'hello_sent', 'at': 2, 'streamId': 1},
                  {'kind': 'stream_close', 'at': 3, 'streamId': 1},
                  {'kind': 'stream_open', 'at': 4, 'streamId': 2},
                  {'kind': 'hello_sent', 'at': 5, 'streamId': 2},
                  {'kind': 'subscribe_cards', 'at': 6, 'streamId': 2}]
        r = count(remote, 6)
        self.assertEqual((r['bindingProbes'], r['peerLines'], r['cardSubscriptions']), (1, 1, 1))


if __name__ == '__main__':
    unittest.main()

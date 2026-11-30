import json
import unittest
from pathlib import Path
from counts import count, relay_counts, relay_sessions


class RelayCountsTest(unittest.TestCase):
    def test_counts_and_window_bound(self):
        relay = [{'ev': 'start', 'ts_ms': 0, 'wall_ms': 1000},
                 {'ev': 'msg', 'node': 'n1', 'sid': 1, 'kind': 'data', 'role': 'client', 'ts_ms': 2},
                 {'ev': 'session_open', 'from': 'self', 'to': 'n1', 'ts_ms': 3},
                 {'ev': 'service_open', 'from': 'self', 'to': 'n1', 'sid': 1, 'name': 'goat2', 'ts_ms': 4},
                 {'ev': 'msg', 'node': 'n1', 'sid': 1, 'kind': 'data', 'role': 'client', 'ts_ms': 5},
                 {'ev': 'msg', 'node': 'n1', 'sid': 1, 'kind': 'data', 'role': 'client', 'ts_ms': 6},
                 {'ev': 'service_close', 'from': 'self', 'to': 'n1', 'sid': 1, 'name': 'goat2', 'result': 'piped', 'ts_ms': 7},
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
        lines = [json.loads(json.dumps(dict(ev='msg', ts_ms=i, bytes=61, text=False, **event))) for i, event in enumerate(lines)]
        grouped = relay_sessions(lines)
        self.assertEqual(grouped[('a', 1)]['clientToNodeTransitions'], 2)
        self.assertEqual(grouped[('a', 2)]['clientToNodeTransitions'], 1)
        self.assertEqual(grouped[('a', 0)]['messages'], 1)
        self.assertEqual(grouped[('a', 0)]['directionChanges'], 0)

    def test_recorded_messages_interleaved(self):
        # Two recorded sessions interleaved deterministically; node ID and timestamps anonymized.
        path = Path(__file__).with_name('interleaved-recorded.jsonl')
        messages = [json.loads(line) for line in path.read_text().splitlines()]
        grouped = relay_sessions(messages)
        self.assertEqual(grouped[('member', 1)]['clientToNodeTransitions'], 2)
        self.assertEqual(grouped[('member', 2)]['clientToNodeTransitions'], 2)
        self.assertEqual(grouped[('member', 1)]['nodeToClientTransitions'], 2)

    def test_service_sid_attribution_on_recorded_messages(self):
        messages = [json.loads(line) for line in Path(__file__).with_name('interleaved-recorded.jsonl').read_text().splitlines()]
        # Non-overlapping service lifetimes make the remote stream attribution unambiguous.
        events = [{'ev': 'start', 'wall_ms': 1000, 'ts_ms': 0},
                  {'ev': 'service_open', 'from': 'self', 'to': 'member', 'name': 'goat2', 'sid': 1, 'ts_ms': 0},
                  {'ev': 'service_close', 'from': 'self', 'to': 'member', 'name': 'goat2', 'sid': 1, 'ts_ms': 3, 'result': 'piped'},
                  {'ev': 'service_open', 'from': 'self', 'to': 'member', 'name': 'goat2', 'sid': 2, 'ts_ms': 20}] + messages
        remote = [{'kind': 'stream_open', 'member': '1', 'streamId': 1, 'at': 1001},
                  {'kind': 'hello_sent', 'member': '1', 'streamId': 1, 'at': 1002},
                  {'kind': 'stream_close', 'member': '1', 'streamId': 1, 'at': 1003},
                  {'kind': 'stream_open', 'member': '1', 'streamId': 2, 'at': 1021},
                  {'kind': 'subscribe_cards', 'member': '1', 'streamId': 2, 'at': 1022}]
        entries = relay_counts(events, remote, {1: 'member'}, 'self', 1100)['serviceSessionsPerMember']['1']
        self.assertEqual([(e['sid'], e['classification']) for e in entries], [(1, 'probe'), (2, 'link')])
        self.assertEqual([e['clientToNodeTransitions'] for e in entries], [2, 2])

        # Overlapping intervals cannot be assigned by timestamp alone.
        events[2]['ts_ms'] = 30
        entries = relay_counts(events, remote, {1: 'member'}, 'self', 1100)['serviceSessionsPerMember']['1']
        self.assertEqual(entries[1]['classification'], 'unattributed')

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

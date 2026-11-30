"""Count fake Pen events as of a timestamp, without inferring unobserved probes."""


def count(events, cutoff):
    streams = {}
    dials = set()
    subscriptions = 0
    for event in events:
        if event['at'] > cutoff:
            continue
        kind = event['kind']
        if kind == 'dial_start':
            ident = event['streamId']
            if ident in dials:
                raise ValueError(f'duplicate dial {ident}')
            dials.add(ident)
        if kind == 'stream_open':
            ident = event['streamId']
            if ident in streams:
                raise ValueError(f'duplicate stream {ident}')
            streams[ident] = {'open': True, 'hello': False, 'subscribed': False}
        elif kind in ('hello_sent', 'subscribe_cards', 'stream_close'):
            ident = event['streamId']
            if ident not in streams:
                raise ValueError(f'{kind} without stream {ident}')
            stream = streams[ident]
            if not stream['open']:
                raise ValueError(f'{kind} after stream closed {ident}')
            if kind == 'hello_sent':
                stream['hello'] = True
            elif kind == 'subscribe_cards':
                stream['subscribed'] = True
                subscriptions += 1
            else:
                stream['open'] = False
    return {
        'peerLines': sum(s['open'] for s in streams.values()),
        'peerLinesOpened': len(streams),
        'cardSubscriptions': subscriptions,
        'bindingProbes': sum(not s['open'] and s['hello'] and not s['subscribed'] for s in streams.values()),
        'dialStarts': len(dials),
        'startsWithoutOpen': len(dials - streams.keys()),
        'unfinishedNoSubscription': sum(s['open'] and not s['subscribed'] for s in streams.values()),
        'closedWithoutHello': sum(not s['open'] and not s['hello'] for s in streams.values()),
    }


def gates(sample):
    return {
        'zeroPeerLinesOpened': sample['peerLinesOpened'] == 0,
        'zeroCardSubscriptions': sample['cardSubscriptions'] == 0,
    }


def relay_counts(relay, remote, members, observed, cutoff_wall, host_start_wall=None):
    """Count observed relay traffic; member windows are upper bounds, not RTTs."""
    starts = [e for e in relay if e.get('ev') == 'start']
    if len(starts) != 1:
        raise ValueError('relay log must contain one start event')
    origin = starts[0]['wall_ms']
    cutoff = cutoff_wall - origin
    relay = [e for e in relay if e['ts_ms'] <= cutoff]
    remote = [e for e in remote if e['at'] <= cutoff_wall]
    ids = set(members.values())
    msgs = [e for e in relay if e['ev'] == 'msg']
    sessions = relay_sessions(msgs)
    per_member = {str(i): sum(e['node'] == node for e in msgs) for i, node in members.items()}
    mesh = [e for e in relay if e['ev'] == 'session_open' and e.get('from') == observed and e.get('to') in ids]
    services = [e for e in relay if e['ev'] == 'service_open' and e.get('from') == observed and e.get('to') in ids and e.get('name') == 'goat2']
    closed = [e for e in relay if e['ev'] == 'service_close' and e.get('from') == observed and e.get('to') in ids and e.get('name') == 'goat2']
    result = {}
    for e in closed:
        result[e['result']] = result.get(e['result'], 0) + 1
    bounds = {}
    for index, node in members.items():
        dial = [e['ts_ms'] for e in services if e['to'] == node]
        caught = [e['at'] - origin for e in remote if e['member'] == str(index) and e['kind'] == 'cards_caught_up']
        if dial and caught:
            start, end = ((host_start_wall - origin) if host_start_wall is not None else min(dial)), min(caught)
            bounds[str(index)] = {'messagesUpperBound': sum(e['node'] == node and start <= e['ts_ms'] <= end for e in msgs),
                                  'startRelayMs': start, 'endRelayMs': end,
                                  'label': 'all member-node messages from host start to caught-up; upper bound, not round trips'}
    pairs_by_member = {str(i): sum(v['clientToNodeTransitions'] for (n, sid), v in sessions.items() if n == node and sid != 0) for i, node in members.items()}
    service_sessions = {}
    for index, node in members.items():
        opened = [e for e in services if e['to'] == node]
        records = [e for e in remote if e.get('member') == str(index)]
        remote_opens = [e for e in records if e['kind'] == 'stream_open']
        entries = []
        for e in opened:
            sid = e['sid']
            end = next((c['ts_ms'] for c in closed if c['to'] == node and c['sid'] == sid), cutoff)
            # Relay monotonic offsets and remote wall timestamps are separately truncated to ms.
            matches = [r for r in remote_opens if e['ts_ms'] - 2 <= r['at'] - origin <= end + 2]
            # Only attribute when exactly one service interval contains this remote open.
            matched = []
            for r in matches:
                active = [s for s in opened if s['ts_ms'] - 2 <= r['at'] - origin <= next((c['ts_ms'] for c in closed if c['to'] == node and c['sid'] == s['sid']), cutoff) + 2]
                if len(active) == 1:
                    matched.append(r)
            classification = 'unattributed'
            if len(matched) == 1:
                stream = matched[0]['streamId']
                kinds = {r['kind'] for r in records if r.get('streamId') == stream}
                if 'subscribe_cards' in kinds:
                    classification = 'link'
                elif 'hello_sent' in kinds and 'stream_close' in kinds:
                    classification = 'probe'
            entries.append({'sid': sid, 'classification': classification, **sessions.get((node, sid), {'messages': 0, 'kinds': {}, 'directionChanges': 0, 'clientToNodeTransitions': 0, 'nodeToClientTransitions': 0})})
        service_sessions[str(index)] = entries
    return {'relayMessages': len(msgs), 'relayMessagesPerMember': per_member,
            'serviceSessionsPerMember': service_sessions,
            'sessionMessages': [{'node': n, 'sid': sid, **v} for (n, sid), v in sorted(sessions.items())],
            'relayPairsPerMember': pairs_by_member,
            'relayPairsTotal': sum(v['clientToNodeTransitions'] for (n, sid), v in sessions.items() if sid != 0),
            'meshSessionsOpenedByObserved': len(mesh), 'serviceStreamsOpenedByObserved': len(services),
            'sessionRefusalsUnattributed': sum(e['ev'] == 'session_refused' for e in relay),
            'socketOpens': sum(e['ev'] == 'socket_open' for e in relay),
            'serviceStreamsClosedByObserved': len(closed), 'serviceCloseResults': result,
            'dialWindowBoundsPerMember': bounds,
            'note': 'Pairs count client-to-node data direction transitions within each (node, sid); sid 0 is separate. Includes all sessions, including Pen mesh sync.'}


def relay_sessions(messages):
    """Group wire messages by node and SID; retain auth/text in SID zero."""
    sessions = {}
    for e in messages:
        if 'sid' not in e or 'kind' not in e:
            raise ValueError('relaytest must provide sid and kind on every message')
        key = (e['node'], e['sid'])
        s = sessions.setdefault(key, {'messages': 0, 'kinds': {}, 'directionChanges': 0,
                                      'clientToNodeTransitions': 0, 'nodeToClientTransitions': 0,
                                      '_last': None})
        s['messages'] += 1
        s['kinds'][e['kind']] = s['kinds'].get(e['kind'], 0) + 1
        if e['sid'] and e['kind'] in ('data', 'open'):
            role = e['role']
            if s['_last'] is not None and s['_last'] != role:
                s['directionChanges'] += 1
                direction = 'clientToNodeTransitions' if s['_last'] == 'client' else 'nodeToClientTransitions'
                s[direction] += 1
            s['_last'] = role
    for s in sessions.values():
        del s['_last']
    return sessions

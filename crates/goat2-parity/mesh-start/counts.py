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
    return {'relayMessages': len(msgs), 'relayMessagesPerMember': per_member,
            'meshSessionsOpenedByObserved': len(mesh), 'serviceStreamsOpenedByObserved': len(services),
            'sessionRefusalsUnattributed': sum(e['ev'] == 'session_refused' for e in relay),
            'socketOpens': sum(e['ev'] == 'socket_open' for e in relay),
            'serviceStreamsClosedByObserved': len(closed), 'serviceCloseResults': result,
            'dialWindowBoundsPerMember': bounds, 'perSessionRequestAnswerPairs': None,
            'note': 'Per-session pairs not measured: message events omit socket/session ID and frame type.'}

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

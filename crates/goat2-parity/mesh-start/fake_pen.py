#!/usr/bin/env python3
"""Fake Pen for startup measurement: pen/protocol/CONTRACT.md Registration, Snapshot watch, Exact dial.

Local IPC and synthetic peers only; no network or relay is simulated.
"""
import argparse
import asyncio
import base64
import hashlib
import json
import os
import select
import signal
import socket
import struct
import sys
import time
from pathlib import Path


def node(i):
    return base64.b32encode(i.to_bytes(16, 'big')).decode().lower().rstrip('=')


def noise(i):
    return base64.urlsafe_b64encode(hashlib.sha256(f'noise-{i}'.encode()).digest()).decode().rstrip('=')


def encode(value):
    return json.dumps(value, separators=(',', ':')).encode()


def first_response(request, snapshot):
    op = request.get('op')
    if op == 'watch.snapshot':
        return snapshot
    if op == 'service.register' and request.get('name') == 'goat2':
        return dict(t='registered', id='fake-registration', name='goat2', port=request['port'])
    return {'error': f'unknown op "{op}"'}


def event(log, kind, **fields):
    log.write(encode(dict(at=time.time_ns() // 1_000_000, kind=kind, **fields)).decode() + '\n')
    log.flush()


def pipe(args):
    if len(args) != 8 or args[0] != 'pipe' or args[1] != '--node' or args[3] != '--noise' or args[5] != '--home' or args[7] != '@goat2':
        raise ValueError('expected pipe --node ID --noise KEY --home DIR @goat2')
    log_path = (Path(args[6]) / 'fake-pen-log').read_text()
    with open(log_path, 'a') as log:
        event(log, 'dial_start', member=args[2], streamId=os.getpid(), argv=['pipe', '--node', args[2], '--noise', '<redacted>', '--home', args[6], '@goat2'])
    s = socket.socket(socket.AF_UNIX)
    s.connect(str(Path(args[6]) / 'fake-stream.sock'))
    s.sendall(encode({'nodeId': args[2], 'noisePub': args[4], 'streamId': os.getpid()}) + b'\n')
    # The host refuses stdout before this exact line.
    sys.stderr.write(f'pen-ready v1 {args[2]} {args[4]}\n')
    sys.stderr.flush()
    try:
        while True:
            ready, _, _ = select.select([sys.stdin.buffer, s], [], [])
            if sys.stdin.buffer in ready:
                data = os.read(0, 65536)
                if not data:
                    break
                s.sendall(data)
            if s in ready:
                data = s.recv(65536)
                if not data:
                    break
                view = memoryview(data)
                while view:
                    view = view[os.write(1, view):]
    finally:
        s.close()


async def ws_send(w, obj, opcode=1):
    payload = encode(obj) if opcode == 1 else obj
    n = len(payload)
    size = bytes([n]) if n < 126 else (b'\x7e' + struct.pack('!H', n) if n < 65536 else b'\x7f' + struct.pack('!Q', n))
    w.write(bytes([0x80 | opcode]) + size + payload)
    await w.drain()


async def ws_read(r):
    a, b = await r.readexactly(2)
    if not a & 0x80 or not b & 0x80:
        raise ValueError('fragmented or unmasked client frame')
    n = b & 127
    if n == 126:
        n = struct.unpack('!H', await r.readexactly(2))[0]
    elif n == 127:
        n = struct.unpack('!Q', await r.readexactly(8))[0]
    if n > 1048576:
        raise ValueError('client frame too large')
    mask = await r.readexactly(4)
    data = await r.readexactly(n)
    return a & 15, bytes(c ^ mask[i % 4] for i, c in enumerate(data))


async def serve_cards(r, w, log, member, ident, i, state):
    """Serve the shared remote side of a Pen service stream."""
    headers = await r.readuntil(b'\r\n\r\n')
    lines = headers.decode('ascii').split('\r\n')
    if lines[0].split()[:2] != ['GET', '/mesh/cards']:
        raise ValueError('unexpected WebSocket path')
    hdr = dict(line.split(':', 1) for line in lines[1:] if ':' in line)
    key = next(v.strip() for k, v in hdr.items() if k.lower() == 'sec-websocket-key')
    accept = base64.b64encode(hashlib.sha1((key + '258EAFA5-E914-47DA-95CA-C5AB0DC85B11').encode()).digest()).decode()
    w.write(f'HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {accept}\r\n\r\n'.encode())
    await w.drain()
    await ws_send(w, dict(type='mesh_hello', hello=dict(protocolVersion=1, minProtocolVersion=1, capabilities=['cards'], hostVersion='fake-pen'), machine=dict(nodeId=f'fake-machine-{i}', name=f'Peer {i}')))
    event(log, 'hello_sent', member=member, streamId=ident)
    while True:
        opcode, payload = await ws_read(r)
        if opcode == 8:
            break
        if opcode == 9:
            await ws_send(w, payload, 10)
        elif opcode == 1:
            frame = json.loads(payload)
            if frame.get('type') == 'subscribe_cards':
                state['subscribed'] = True
                event(log, 'subscribe_cards', member=member, streamId=ident, frame=frame)
                await ws_send(w, dict(type='cards_caught_up', subId=frame['subId'], cursor=dict(epoch=f'fake-epoch-{i}', cardSeq=0)))
                event(log, 'cards_caught_up', member=member, streamId=ident)
            else:
                event(log, 'client_frame', member=member, streamId=ident, frame=frame)


async def run(opts):
    home = Path(opts.data) / 'pen'
    home.mkdir(parents=True, exist_ok=True)
    channel = home / 'channel'
    if channel.exists() and channel.read_text().strip() != 'release':
        raise ValueError('existing channel is not release')
    if not channel.exists():
        channel.write_text('release\n')
    peers = {node(i): (i, noise(i)) for i in range(1, opts.peers + 1)}
    members = [dict(nodeId=node(0), noisePub=noise(0), name='Self', online=True)] + [dict(nodeId=n, noisePub=k, name=f'Peer {i}', online=True) for n, (i, k) in peers.items()]
    snapshot = dict(t='snapshot', gen=1, mesh=node(4095), self=node(0), members=members, revoked=[], relays=[])
    paths = [home / 'control.sock', home / 'fake-stream.sock']
    log_marker = home / 'fake-pen-log'
    for path in [*paths, log_marker]:
        if path.exists() or path.is_symlink():
            raise FileExistsError(f'refusing to replace {path}')
    log_path = Path(opts.log).resolve()
    with open(log_path, 'x'):
        pass
    log = open(log_path, 'a', buffering=1)
    with open(log_marker, 'x') as marker:
        marker.write(str(log_path))

    async def control(r, w):
        try:
            request = json.loads(await r.readline())
            op = request.get('op')
            event(log, 'control', op=op)
            answer = first_response(request, snapshot)
            w.write(encode(answer) + b'\n')
            await w.drain()
            if answer.get('t') == 'registered':
                while line := await r.readline():
                    request = json.loads(line)
                    event(log, 'control', op=request.get('op'))
                    if request.get('op') == 'service.clients':
                        w.write(encode(dict(t='clients', gen=request['gen'])) + b'\n')
                    else:
                        w.write(encode(dict(t='refused', op=request.get('op'), reason='unsupported operation')) + b'\n')
                    await w.drain()
            elif answer.get('t') == 'snapshot':
                await r.read()  # keep the watch alive until host closes
        except (ValueError, KeyError, ConnectionError, asyncio.IncompleteReadError) as e:
            event(log, 'control_error', error=str(e))
        finally:
            w.close()
            await w.wait_closed()

    async def stream(r, w):
        ident = None
        state = {'subscribed': False}
        member = None
        try:
            route = json.loads(await r.readline())
            member = route['nodeId']
            if member not in peers or route['noisePub'] != peers[member][1]:
                raise ValueError('unknown node or incorrect noise key')
            ident = route['streamId']
            event(log, 'stream_open', member=member, streamId=ident)
            await serve_cards(r, w, log, member, ident, peers[member][0], state)
        except asyncio.IncompleteReadError as e:
            # A first-use probe intentionally closes after hello without a WS close frame.
            if ident is None or e.partial:
                event(log, 'stream_error', member=member, streamId=ident, error=str(e))
        except (ValueError, KeyError, StopIteration, ConnectionError, asyncio.LimitOverrunError) as e:
            event(log, 'stream_error', member=member, streamId=ident, error=str(e))
        finally:
            if ident is not None:
                event(log, 'stream_close', member=member, streamId=ident, classification='subscription' if state['subscribed'] else 'no_subscription')
            w.close()
            try:
                await w.wait_closed()
            except ConnectionError:
                pass

    servers = []
    tasks = set()
    def handler(fn):
        def accept(r, w):
            task = asyncio.create_task(fn(r, w))
            tasks.add(task)
            task.add_done_callback(tasks.discard)
        return accept
    try:
        for path, fn in zip(paths, [control, stream]):
            servers.append(await asyncio.start_unix_server(handler(fn), str(path)))
        stop = asyncio.Event()
        loop = asyncio.get_running_loop()
        for sig in (signal.SIGTERM, signal.SIGINT):
            loop.add_signal_handler(sig, stop.set)
        event(log, 'ready', peers=opts.peers, control=str(paths[0]), stream=str(paths[1]))
        print(encode(dict(ready=True, peers=opts.peers, control=str(paths[0]), stream=str(paths[1]), log=opts.log)).decode(), flush=True)
        await stop.wait()
    finally:
        for server in servers:
            server.close()
        for task in list(tasks):
            task.cancel()
        await asyncio.gather(*list(tasks), return_exceptions=True)
        for server in servers:
            await server.wait_closed()
        for path in paths[:len(servers)]:
            path.unlink(missing_ok=True)
        log_marker.unlink(missing_ok=True)
        log.close()


def main():
    if len(sys.argv) > 1 and sys.argv[1] == 'pipe':
        pipe(sys.argv[1:])
    else:
        parser = argparse.ArgumentParser(description=__doc__)
        parser.add_argument('--data', required=True, help='host data directory (release channel)')
        parser.add_argument('--peers', type=int, required=True, help='number of other members, 0..999')
        parser.add_argument('--log', required=True, help='new JSONL event log path')
        opts = parser.parse_args()
        if not 0 <= opts.peers <= 999:
            parser.error('--peers must be 0..999')
        asyncio.run(run(opts))


if __name__ == '__main__':
    main()

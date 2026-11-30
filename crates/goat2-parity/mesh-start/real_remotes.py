#!/usr/bin/env python3
"""Per-member raw service listeners for relaytest."""
import argparse
import asyncio
import itertools
import json
import signal
from pathlib import Path

from fake_pen import event, serve_cards


async def run(args):
    ids = itertools.count(1)
    tasks = set()
    servers = []
    log = open(args.log, 'x', buffering=1)

    async def stream(r, w, index):
        ident = next(ids)
        member = str(index)
        state = {'subscribed': False}
        event(log, 'stream_open', member=member, streamId=ident)
        try:
            await serve_cards(r, w, log, member, ident, index, state)
        except asyncio.IncompleteReadError as exc:
            if exc.partial:
                event(log, 'stream_error', member=member, streamId=ident, error=str(exc))
        except (ValueError, KeyError, ConnectionError, asyncio.LimitOverrunError) as exc:
            event(log, 'stream_error', member=member, streamId=ident, error=str(exc))
        finally:
            event(log, 'stream_close', member=member, streamId=ident,
                  classification='subscription' if state['subscribed'] else 'no_subscription')
            w.close()
            try:
                await w.wait_closed()
            except ConnectionError:
                pass

    def accept(index):
        def handler(r, w):
            task = asyncio.create_task(stream(r, w, index))
            tasks.add(task)
            task.add_done_callback(tasks.discard)
        return handler

    try:
        for i in range(1, args.peers + 1):
            servers.append(await asyncio.start_server(accept(i), '127.0.0.1', 0))
        Path(args.map).write_text(''.join(f'#{i} 127.0.0.1:{server.sockets[0].getsockname()[1]}\n'
                                          for i, server in enumerate(servers, 1)))
        print(json.dumps({'ready': True}), flush=True)
        stopped = asyncio.Event()
        for sig in (signal.SIGTERM, signal.SIGINT):
            asyncio.get_running_loop().add_signal_handler(sig, stopped.set)
        await stopped.wait()
    finally:
        for server in servers:
            server.close()
        for task in tasks:
            task.cancel()
        await asyncio.gather(*tasks, return_exceptions=True)
        for server in servers:
            await server.wait_closed()
        log.close()


if __name__ == '__main__':
    parser = argparse.ArgumentParser()
    parser.add_argument('--peers', type=int, required=True)
    parser.add_argument('--log', required=True)
    parser.add_argument('--map', required=True)
    asyncio.run(run(parser.parse_args()))

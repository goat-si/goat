#!/usr/bin/env python3
"""Run a host and real Pen against the relaytest fleet."""
import json
import os
from pathlib import Path
import secrets
import signal
import subprocess
import sys
import time

from run import ROOT, debug, events, ready, stop
from counts import count, gates, relay_counts

HERE = Path(__file__).parent


def await_condition(description, fn, processes, timeout=120):
    end = time.monotonic() + timeout
    while time.monotonic() < end:
        for p in processes:
            if p.poll() is not None:
                raise RuntimeError(f'{description}: child {p.pid} exited {p.returncode}')
        value = fn()
        if value:
            return value
        time.sleep(.05)
    raise RuntimeError(f'{description}: timed out after {timeout}s')


def run_real(work, out, peers, binaries, pen_only=False, enforce_zero=False, seed_bindings=False):
    load = subprocess.check_output(['uptime'], text=True).strip()
    work.mkdir(parents=True, exist_ok=False)
    out.mkdir(parents=True, exist_ok=False)
    data = work / 'data'
    data.mkdir()
    home = work / 'home'
    home.mkdir()
    env = os.environ.copy()
    token = secrets.token_urlsafe(24)
    env.update(HOME=str(home), GOAT2_DATA_DIR=str(data), GOAT2_HOST_PORT='0',
               GOAT2_HOST_TOKEN=token, GOAT2_MESH_TEST='1',
               RUST_LOG='info,goat2_host::pen_service=debug', GOAT2_LOG='info,goat2_host::pen_service=debug',
               PATH=str(binaries) + os.pathsep + os.environ.get('PATH', ''),
               XDG_STATE_HOME=str(home / 'state'))
    for key in ('GOAT2_MESH_REMOTES', 'GOAT2_PEN_HOME', 'GOAT2_PEN_SERVICE', 'GOAT2_PEN_HOSTKEYS', 'GOAT2_PEN_SSH_DIR'):
        env.pop(key, None)
    pen_env = env.copy()
    pen_env.update(GOAT2_PEN_HOME=str(data / 'pen'), GOAT2_PEN_SERVICE='none',
                   GOAT2_PEN_HOSTKEYS='none', GOAT2_PEN_SSH_DIR=str(data / 'pen' / 'ssh'))
    children = []
    handles = []
    old_handlers = {}
    def interrupt(signum, _frame):
        raise RuntimeError(f'interrupted by signal {signum}')
    for sig in (signal.SIGTERM, signal.SIGINT, signal.SIGHUP):
        old_handlers[sig] = signal.signal(sig, interrupt)
    def start(argv, label, pipe=False, stdin=None, child_env=None):
        log = (out / (label + '.log')).open('w')
        handles.append(log)
        p = subprocess.Popen(argv, env=child_env or env, stdout=subprocess.PIPE if pipe else log,
                             stderr=log, stdin=stdin, text=True, start_new_session=True)
        children.append(p)
        return p
    try:
        remote = start([sys.executable, '-B', str(HERE / 'real_remotes.py'), '--peers', str(peers),
                        '--log', str(out / 'remote.jsonl'), '--map', str(work / 'service-map')], 'remote', True)
        ready(remote, 'remotes')
        relay_log = out / 'relay.jsonl'
        relay_stdout = out / 'relay-stdout.log'
        stdout = relay_stdout.open('w')
        stderr = (out / 'relay.log').open('w')
        handles.extend([stdout, stderr])
        relay = subprocess.Popen([str(binaries / 'relaytest'), '-members', str(peers),
                                  '-home-out', str(data / 'pen'), '-name', 'box',
                                  '-events', str(relay_log), '-service-map', str(work / 'service-map'),
                                  '-members-out', str(out / 'members.txt')], env=env,
                                 stdout=stdout, stderr=stderr, text=True, start_new_session=True)
        children.append(relay)
        fleet_started = time.monotonic()
        def fleet_ready():
            lines = relay_stdout.read_text().splitlines()
            return next((s for s in lines if s.startswith('mesh ')), None)
        line = await_condition('fleet ready', fleet_ready, [relay], 180)
        members_ms = round((time.monotonic() - fleet_started) * 1000)
        observed = line.split()[3]
        members = {int(i): n for i, n in (line.split() for line in (out / 'members.txt').read_text().splitlines())}
        if set(members) != set(range(1, peers + 1)) or len(set(members.values())) != peers:
            raise RuntimeError('invalid member list')
        if seed_bindings:
            mesh = data / 'mesh'
            mesh.mkdir()
            bindings = [{'deviceId': f'fake-machine-{i}', 'penNodeId': node,
                         'firstSeenAt': '2026-12-01T00:00:00Z'} for i, node in members.items()]
            bindings.sort(key=lambda b: b['deviceId'])
            (mesh / 'cache.json').write_text(json.dumps({'machines': [], 'bindings': bindings}))
        pen = start([str(binaries / 'goat2-pen'), 'up', '--foreground', '--no-service'], 'pen', child_env=pen_env)
        await_condition('Pen control socket', lambda: (data / 'pen' / 'control.sock').exists(), [pen, relay])
        started = time.monotonic()
        start_wall = time.time_ns() // 1_000_000
        host = None
        if not pen_only:
            host = start([str(ROOT / 'target/debug/goat2-host')], 'host', True, subprocess.PIPE)
            host_info = ready(host, 'host')
            base = 'http://' + host_info['wsUrl'].removeprefix('ws://').split('/')[0]
        ready_mono = time.monotonic()
        ready_wall = time.time_ns() // 1_000_000
        samples, synced_at, member_synced = {}, None, {}
        until = ready_mono + 180
        while time.monotonic() < until:
            for p in children:
                if p.poll() is not None:
                    raise RuntimeError(f'child {p.pid} exited {p.returncode}')
            now = time.monotonic()
            state = debug(base, token) if host else None
            if state and synced_at is None:
                expected = {f'fake-machine-{i}' for i in members}
                got = {m['nodeId'] for m in state['machines'] if m.get('synced') is True}
                for m in got:
                    member_synced.setdefault(m, round((time.monotonic() - started) * 1000))
                if got == expected:
                    synced_at = round((time.monotonic() - started) * 1000)
            for label, delay in [('ready', 0), ('plus5s', 5), ('plus10s', 10), ('plus20s', 20),
                                 ('plus30s', 30), ('plus40s', 40), ('plus60s', 60)]:
                if label not in samples and now >= ready_mono + delay:
                    samples[label] = {'cutoffWallMs': ready_wall + delay * 1000,
                                      'observedDelayMs': round((time.monotonic() - ready_mono - delay) * 1000),
                                      'debug': state}
            if len(samples) == 7 and (pen_only or synced_at is not None):
                break
            time.sleep(.1)
        if len(samples) != 7 or (host and synced_at is None):
            raise RuntimeError('sampling or all-synced deadline exceeded')
        result = {'peers': peers, 'penOnly': pen_only, 'seedBindings': seed_bindings, 'loadBefore': load, 'observedNode': observed,
                  'members': members, 'membersReadyMs': members_ms, 'hostStartUnixMs': start_wall,
                  'hostReadyMs': None if pen_only else round((ready_mono - started) * 1000),
                  'allSyncedMs': synced_at, 'memberSyncedMs': member_synced, 'samples': samples}
        return result
    finally:
        for p in reversed(children):
            stop(p, graceful_stdin=(host is not None and p is host) if 'host' in locals() else False)
        for f in handles:
            f.close()
        for sig, handler in old_handlers.items():
            signal.signal(sig, handler)
        if 'result' in locals():
            host_log = (out / 'host.log').read_text() if host else ''
            result['penServiceEnded'] = [line for line in host_log.splitlines() if 'pen service goat2 ended' in line]
            result['snapshotWatchReopens'] = [line for line in host_log.splitlines() if 'pen snapshot watch ended; opening it again' in line]
            relay_events = events(out / 'relay.jsonl')
            remote_events = events(out / 'remote.jsonl')
            if not relay_events or relay_events[-1].get('ev') != 'summary':
                raise RuntimeError('relay did not write its final summary')
            errors = [e for e in remote_events if e['kind'] == 'stream_error']
            if errors:
                raise RuntimeError(f'remote stream errors: {errors[:5]}')
            for sample in result['samples'].values():
                cutoff = sample['cutoffWallMs']
                sample['remote'] = count(remote_events, cutoff)
                sample['relay'] = relay_counts(relay_events, remote_events, members, observed, cutoff, start_wall)
                sample['remote'].pop('dialStarts')
                sample['remote'].pop('startsWithoutOpen')
            result['gatesThrough60s'] = gates(result['samples']['plus60s']['remote'])
            result['memberExchanges'] = {}
            for index in members:
                records = [e for e in remote_events if e.get('member') == str(index)]
                links = [e for e in records if e['kind'] == 'cards_caught_up']
                if links:
                    caught = links[0]
                    stream = caught['streamId']
                    hello = next(e for e in records if e['kind'] == 'hello_sent' and e['streamId'] == stream)
                    subscribe = next(e for e in records if e['kind'] == 'subscribe_cards' and e['streamId'] == stream)
                    result['memberExchanges'][str(index)] = {'helloUnixMs': hello['at'], 'subscribeUnixMs': subscribe['at'],
                        'caughtUpUnixMs': caught['at'], 'caughtUpFromHostStartMs': caught['at'] - start_wall}

            result['roundTrips'] = {'perRelaySession': 'client-to-node transitions between data/open events grouped by node and sid; not protocol-decoded semantic pairs',
                'remoteExchange': 'mesh_hello then subscribe_cards and cards_caught_up; one observed application request/response',
                'transportHandshake': 'NOT MEASURED: encrypted session and transport handshakes lack attributable message events'}
            (out / 'RESULT.json').write_text(json.dumps(result, indent=2) + '\n')
            if enforce_zero and not all(result['gatesThrough60s'].values()):
                raise RuntimeError('zero-link gates failed through +60 s')

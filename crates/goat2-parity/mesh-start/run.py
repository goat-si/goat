#!/usr/bin/env python3
"""Measure a real host against the local fake Pen (no relay)."""
import argparse
import json
import os
from pathlib import Path
import secrets
import select
import signal
import subprocess
import sys
import time
import urllib.request

from counts import count, gates

ROOT = Path(__file__).resolve().parents[3]
FIXTURE = Path(__file__).with_name('fake_pen.py').resolve()


def ready(process, label):
    readable, _, _ = select.select([process.stdout], [], [], 60)
    if not readable:
        raise RuntimeError(f'{label}: no ready line within 60 seconds')
    line = process.stdout.readline()
    if not line:
        raise RuntimeError(f'{label}: exited before ready: {process.poll()}')
    return json.loads(line)


def debug(base, token):
    req = urllib.request.Request(base + '/debug/mesh', headers={'Authorization': 'Bearer ' + token})
    with urllib.request.urlopen(req, timeout=3) as response:
        return json.load(response)


def events(path):
    data = path.read_bytes()
    complete = data.rsplit(b'\n', 1)[0] if not data.endswith(b'\n') else data
    return [json.loads(line) for line in complete.splitlines()]


def stop(process, graceful_stdin=False):
    if process is None:
        return
    if process.poll() is None:
        if graceful_stdin and process.stdin is not None:
            process.stdin.close()
            try:
                process.wait(timeout=10)
                return
            except subprocess.TimeoutExpired:
                pass
        os.killpg(process.pid, signal.SIGTERM)
        try:
            process.wait(timeout=10)
        except subprocess.TimeoutExpired:
            os.killpg(process.pid, signal.SIGKILL)
            process.wait(timeout=10)
    else:
        process.wait()


def run(work, out, peers, enforce_zero):
    load_before = subprocess.check_output(['uptime'], text=True).strip()
    work.mkdir(parents=True, exist_ok=False)
    out.mkdir(parents=True, exist_ok=False)
    data = work / 'data'
    data.mkdir()
    hc = work / 'hc'
    hc.mkdir()
    sentinel = hc / 'sentinel-hc'
    sentinel.write_text('#!/bin/sh\nprintf "%s\\n" "$*" >> "$(dirname "$0")/core-contacted"\nexit 1\n')
    sentinel.chmod(0o755)
    path = work / 'bin'
    path.mkdir()
    (path / 'goat2-pen').symlink_to(FIXTURE)
    log = work / 'events.jsonl'
    token = secrets.token_urlsafe(24)
    env = os.environ.copy()
    env.update(HOME=str(work), GOAT2_DATA_DIR=str(data), GOAT2_HOST_PORT='0',
               GOAT2_HOST_TOKEN=token, GOAT2_MESH_TEST='1',
               PATH=str(path) + os.pathsep + os.environ.get('PATH', ''),
               HC_SOCKET=str(hc / 'core.sock'), HC_SESSION='goat2-parity',
               XDG_STATE_HOME=str(hc / 'state'), GOAT2_HC_BIN=str(sentinel))
    env.pop('GOAT2_MESH_REMOTES', None)
    fixture = host = None
    with (work / 'fixture.err').open('w') as ferr, (work / 'host.err').open('w') as herr:
        try:
            fixture = subprocess.Popen([sys.executable, str(FIXTURE), '--data', str(data), '--peers', str(peers), '--log', str(log)],
                                       stdout=subprocess.PIPE, stderr=ferr, text=True, start_new_session=True)
            ready(fixture, 'fake Pen')
            started = time.monotonic()
            start_wall = time.time_ns() // 1_000_000
            host = subprocess.Popen([str(ROOT / 'target/debug/goat2-host')], env=env, stdin=subprocess.PIPE,
                                    stdout=subprocess.PIPE, stderr=herr, text=True, start_new_session=True)
            host_ready = ready(host, 'host')
            ready_mono = time.monotonic()
            ready_wall = time.time_ns() // 1_000_000
            url = host_ready['wsUrl']
            base = 'http://' + url.removeprefix('ws://').split('/')[0]
            samples = {}
            all_synced_ms = None
            deadline = ready_mono + 180
            checkpoints = [('ready', ready_mono), ('plus10s', ready_mono + 10), ('plus60s', ready_mono + 60)]
            while time.monotonic() < deadline:
                if host.poll() is not None or fixture.poll() is not None:
                    raise RuntimeError('host or fake Pen exited during measurement')
                current = time.monotonic()
                state = debug(base, token)
                if all_synced_ms is None and len(state['machines']) == peers and all(m.get('synced') is True for m in state['machines']):
                    all_synced_ms = round((time.monotonic() - started) * 1000)
                for name, when in checkpoints:
                    if name not in samples and current >= when:
                        cutoff = ready_wall + round((when - ready_mono) * 1000)
                        samples[name] = dict(count(events(log), cutoff), maxDialsInFlight=state['maxDialsInFlight'],
                                             dialsInFlight=state['dialsInFlight'], observedDelayMs=round((time.monotonic() - when) * 1000))
                if len(samples) == 3:
                    if all_synced_ms is not None:
                        break
                    # A future wanted set may intentionally leave every peer undialed. Only accept
                    # that outcome if the host consumed the snapshot and registered with Pen.
                    ops = {e.get('op') for e in events(log) if e['kind'] == 'control'}
                    if samples['plus60s']['dialStarts'] == 0 and {'watch.snapshot', 'service.register', 'service.clients'} <= ops:
                        break
                time.sleep(0.1)
            if len(samples) != 3 or (all_synced_ms is None and samples['plus60s']['dialStarts'] != 0):
                raise RuntimeError(f'not all {peers} peers synced within 180 seconds; samples={list(samples)}')
            evidence = events(log)
            errors = [e for e in evidence if e['kind'] in ('stream_error', 'control_error')]
            if errors:
                raise RuntimeError(f'fixture reported errors: {errors[:5]}')
            ops = {e.get('op') for e in evidence if e['kind'] == 'control'}
            if not {'watch.snapshot', 'service.register', 'service.clients'} <= ops:
                raise RuntimeError(f'Pen control session was incomplete: {ops}')
            if (hc / 'core-contacted').exists():
                raise RuntimeError('host contacted terminal core')
            result = {'label': 'no-interest zero-link gate' if enforce_zero else 'baseline: eager linking (R-D wanted set not landed)', 'peers': peers,
                      'loadBefore': load_before,
                      'totalMachinesIncludingHost': peers + 1, 'hostStartUnixMs': start_wall,
                      'hostReadyMs': round((ready_mono - started) * 1000), 'allSyncedMs': all_synced_ms,
                      'readySampleNote': 'Informational: host ready can precede Pen linking.',
                      'samples': samples, 'gatesThrough60s': gates(samples['plus60s'])}
            (out / 'RESULT.json').write_text(json.dumps(result, indent=2) + '\n')
            (out / 'events.jsonl').write_text(log.read_text())
            synced = f'{all_synced_ms} ms' if all_synced_ms is not None else 'not applicable (no dials)'
            lines = ['# Mesh startup baseline', '', result['label'], '', f'Peers: {peers}; all synced: {synced}', '',
                     '| Time | Peer lines | Subscriptions | Probes | Dial starts | Max slots so far (sampled) |',
                     '|---|---:|---:|---:|---:|---:|']
            for name, s in samples.items():
                label = 'ready (informational; may precede linking)' if name == 'ready' else name
                lines.append(f"| {label} | {s['peerLines']} | {s['cardSubscriptions']} | {s['bindingProbes']} | {s['dialStarts']} | {s['maxDialsInFlight']} |")
            lines += ['', 'R1 gates through +60 s (cumulative):']
            for name, passed in result['gatesThrough60s'].items():
                lines.append(f"- {name}: {'PASS' if passed else ('FAIL' if enforce_zero else 'EXPECTED-FAIL')}")
            (out / 'RESULT.md').write_text('\n'.join(lines) + '\n')
            if enforce_zero and not all(result['gatesThrough60s'].values()):
                raise RuntimeError('zero-link gates failed within the 60-second observation')
            return result
        finally:
            stop(host, graceful_stdin=True)
            stop(fixture)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--work', required=True, type=Path)
    parser.add_argument('--out', required=True, type=Path)
    parser.add_argument('--peers', required=True, type=int, choices=[20, 200])
    parser.add_argument('--enforce-zero', action='store_true')
    parser.add_argument('--real-pen', action='store_true')
    parser.add_argument('--pen-only', action='store_true')
    parser.add_argument('--seed-bindings', action='store_true')
    parser.add_argument('--binaries', type=Path)
    args = parser.parse_args()
    if args.pen_only and args.seed_bindings:
        parser.error('--seed-bindings requires a running host')
    if args.real_pen:
        if not args.binaries:
            parser.error('--real-pen requires --binaries')
        from real_run import run_real
        result = run_real(args.work.resolve(), args.out.resolve(), args.peers, args.binaries.resolve(), args.pen_only, args.enforce_zero, args.seed_bindings)
    else:
        if args.pen_only or args.binaries or args.seed_bindings:
            parser.error('--pen-only and --binaries require --real-pen')
        result = run(args.work.resolve(), args.out.resolve(), args.peers, args.enforce_zero)
    print(json.dumps(result, indent=2))


if __name__ == '__main__':
    main()

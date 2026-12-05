#!/usr/bin/env python3
"""Remote thread open latency probe (lane goat2_remote_open_latency).

Times each stage of opening a thread that lives on another machine, on this Mac, against the
running host and Pen node. Prints a JSON line per run; never prints the host credential.

  remote-open-probe.py pen <member-name> [<thread-id>]   # Pen pipe -> /mesh/cards hello -> /mesh/thread subscribe
  remote-open-probe.py pen-one <member-name> <thread-id> # one dial: /mesh/thread hello -> subscribe (the S1 path)
  remote-open-probe.py pen-warm <member-name> <thread-id> # stream opened before the click: subscribe only (S2 path)
  remote-open-probe.py host <member-name> <thread-id>    # the UI path: local /ws subscribe_thread with machine

Stages (milliseconds from the start of the run):
  pipe_ready    goat2-pen pipe printed its ready line (stream to the member's goat2 service is open)
  ws_upgraded   the WebSocket upgrade over that stream answered 101
  hello         the member's mesh_hello arrived
  first_frame   first thread frame for the subscription
  caught_up     thread_caught_up
"""
import base64, json, os, select, socket, struct, subprocess, sys, time, uuid

DATA = os.path.expanduser(os.environ.get("GOAT2_PROBE_DATA_DIR", "~/.goat2"))
PEN = os.path.expanduser(os.environ.get("GOAT2_PROBE_PEN", "~/.local/bin/goat2-pen"))
T0 = None


def ms():
    return round((time.monotonic() - T0) * 1000, 1)


class Stream:
    """Byte stream over a socket or a child's stdin/stdout, with a deadline per read."""

    def __init__(self, rfd, write):
        self.rfd, self._write, self.buf = rfd, write, b""

    def write(self, data):
        self._write(data)

    def read_exact(self, n, timeout=30):
        end = time.monotonic() + timeout
        while len(self.buf) < n:
            left = end - time.monotonic()
            if left <= 0 or not select.select([self.rfd], [], [], left)[0]:
                raise TimeoutError("read timed out")
            chunk = os.read(self.rfd, 1 << 16)
            if not chunk:
                raise EOFError("stream closed")
            self.buf += chunk
        out, self.buf = self.buf[:n], self.buf[n:]
        return out

    def read_until(self, marker, timeout=30):
        end = time.monotonic() + timeout
        while marker not in self.buf:
            left = end - time.monotonic()
            if left <= 0 or not select.select([self.rfd], [], [], left)[0]:
                raise TimeoutError("read timed out")
            chunk = os.read(self.rfd, 1 << 16)
            if not chunk:
                raise EOFError("stream closed")
            self.buf += chunk
        i = self.buf.index(marker) + len(marker)
        out, self.buf = self.buf[:i], self.buf[i:]
        return out


def ws_upgrade(s, path, headers=(), host="goat2"):
    key = base64.b64encode(os.urandom(16)).decode()
    req = [f"GET {path} HTTP/1.1", f"Host: {host}", "Upgrade: websocket", "Connection: Upgrade",
           f"Sec-WebSocket-Key: {key}", "Sec-WebSocket-Version: 13", *headers, "", ""]
    s.write("\r\n".join(req).encode())
    head = s.read_until(b"\r\n\r\n")
    if b" 101 " not in head.split(b"\r\n", 1)[0]:
        raise RuntimeError("upgrade refused: " + head.split(b"\r\n", 1)[0].decode(errors="replace"))


def ws_send(s, text, opcode=1):
    data = text.encode() if isinstance(text, str) else text
    mask = os.urandom(4)
    n = len(data)
    head = bytes([0x80 | opcode])
    if n < 126:
        head += bytes([0x80 | n])
    elif n < 65536:
        head += bytes([0x80 | 126]) + struct.pack(">H", n)
    else:
        head += bytes([0x80 | 127]) + struct.pack(">Q", n)
    s.write(head + mask + bytes(b ^ mask[i % 4] for i, b in enumerate(data)))


def ws_recv(s, timeout=30):
    """Next text message (pings answered, fragments joined). Returns (text, wire_bytes)."""
    parts, wire = [], 0
    while True:
        b0, b1 = s.read_exact(2, timeout)
        n, wire = b1 & 0x7F, wire + 2
        if n == 126:
            n = struct.unpack(">H", s.read_exact(2, timeout))[0]; wire += 2
        elif n == 127:
            n = struct.unpack(">Q", s.read_exact(8, timeout))[0]; wire += 8
        payload = s.read_exact(n, timeout) if n else b""
        wire += n
        op = b0 & 0x0F
        if op == 9:
            ws_send(s, payload, 10); continue
        if op == 10:
            continue
        if op == 8:
            raise EOFError("websocket closed")
        parts.append(payload)
        if b0 & 0x80:
            return b"".join(parts).decode(), wire


def member(name):
    out = subprocess.run([PEN, "ls", "--json"], capture_output=True, text=True, check=True).stdout
    for m in json.loads(out)["members"]:
        if m.get("name") == name:
            return m
    raise SystemExit(f"no Pen member named {name}")


def pen_pipe(m, rec, label):
    child = subprocess.Popen([PEN, "pipe", "--node", m["nodeId"], "--noise", m["noisePub"], "--home",
                              os.path.join(DATA, "pen"), "@goat2"],
                             stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
    err = Stream(child.stderr.fileno(), None)
    line = err.read_until(b"\n", 30)
    if not line.startswith(b"pen-ready v1 "):
        raise RuntimeError("pipe not ready")
    rec[f"{label}.pipe_ready"] = ms()

    def write(data):
        child.stdin.write(data); child.stdin.flush()

    return child, Stream(child.stdout.fileno(), write)


def subscribe_and_time(s, rec, label, thread_id, machine=None, after=None):
    sub = "probe-" + uuid.uuid4().hex[:8]
    frame = {"type": "subscribe_thread", "subId": sub, "threadId": thread_id, "after": after, "includeInherited": True}
    if machine:
        frame["machine"] = machine
    ws_send(s, json.dumps(frame))
    rec[f"{label}.sent"] = ms()
    frames = wire = 0
    while True:
        text, n = ws_recv(s, 30)
        v = json.loads(text)
        if v.get("subId") != sub:
            continue
        frames += 1; wire += n
        if frames == 1:
            rec[f"{label}.first_frame"] = ms()
            rec[f"{label}.first_type"] = v.get("type")
        if v.get("type") == "error":
            rec[f"{label}.error"] = v.get("code")
            break
        if v.get("type") == "thread_caught_up":
            rec[f"{label}.caught_up"] = ms()
            break
    rec[f"{label}.frames"], rec[f"{label}.bytes"] = frames, wire
    return v


def run_pen(name, thread_id):
    global T0
    m = member(name)
    rec = {"mode": "pen", "member": name}
    T0 = time.monotonic()
    child, s = pen_pipe(m, rec, "cards")
    ws_upgrade(s, "/mesh/cards"); rec["cards.ws_upgraded"] = ms()
    hello = json.loads(ws_recv(s)[0]); rec["cards.hello"] = ms()
    rec["deviceId"] = hello.get("machine", {}).get("nodeId")
    rec["capabilities_ui_thread_view"] = "ui_thread_view/1" in hello.get("hello", {}).get("capabilities", [])
    if not thread_id:
        ws_send(s, json.dumps({"type": "subscribe_cards", "subId": "probe-cards", "after": None}))
        cards = []
        try:
            while True:
                v = json.loads(ws_recv(s, 5)[0])
                if v.get("type") in ("card_batch", "cards_snapshot", "card"):
                    cards.extend(v.get("cards") or ([v.get("card")] if v.get("card") else []))
                if v.get("type") in ("cards_caught_up", "caught_up"):
                    break
        except TimeoutError:
            pass
        rec["cards"] = [{k: c.get(k) for k in ("threadId", "title", "updatedAt")} for c in cards[:15]]
    child.stdin.close(); child.kill(); child.wait()
    if thread_id:
        child, s = pen_pipe(m, rec, "thread")
        ws_upgrade(s, "/mesh/thread"); rec["thread.ws_upgraded"] = ms()
        ws_recv(s); rec["thread.hello"] = ms()
        subscribe_and_time(s, rec, "thread", thread_id)
        child.stdin.close(); child.kill(); child.wait()
    print(json.dumps(rec))


def run_pen_one(name, thread_id):
    """The sequence a host makes after S1: one dial, the thread stream's own hello, subscribe."""
    global T0
    m = member(name)
    rec = {"mode": "pen-one", "member": name}
    T0 = time.monotonic()
    child, s = pen_pipe(m, rec, "thread")
    ws_upgrade(s, "/mesh/thread"); rec["thread.ws_upgraded"] = ms()
    ws_recv(s); rec["thread.hello"] = ms()
    subscribe_and_time(s, rec, "thread", thread_id)
    child.stdin.close(); child.kill(); child.wait()
    print(json.dumps(rec))


def run_pen_warm(name, thread_id):
    """The S2 path: the thread stream was dialed and hello-checked before the click; only the subscribe is timed."""
    global T0
    m = member(name)
    rec = {"mode": "pen-warm", "member": name}
    T0 = time.monotonic()
    child, s = pen_pipe(m, rec, "spare")
    ws_upgrade(s, "/mesh/thread")
    ws_recv(s)
    time.sleep(2)
    T0 = time.monotonic()
    subscribe_and_time(s, rec, "thread", thread_id)
    child.stdin.close(); child.kill(); child.wait()
    print(json.dumps(rec))


def run_host(name, thread_id, repeat):
    global T0
    record = json.load(open(os.path.join(DATA, "host.json")))
    m = member(name)
    sock = socket.create_connection(("127.0.0.1", record["port"]))
    s = Stream(sock.fileno(), sock.sendall)
    ws_upgrade(s, "/ws", [f"Authorization: Bearer {record['token']}"], host=f"127.0.0.1:{record['port']}")
    del record
    machine = None
    for i in range(repeat):
        rec = {"mode": "host", "member": name, "run": i}
        T0 = time.monotonic()
        if machine is None:
            # the device id bound to this Pen node: ask the peer's hello directly
            child, ps = pen_pipe(m, {}, "x")
            ws_upgrade(ps, "/mesh/cards")
            hello = json.loads(ws_recv(ps)[0])
            child.stdin.close(); child.kill(); child.wait()
            machine = hello["machine"]
            T0 = time.monotonic()
        last = subscribe_and_time(s, rec, "ui", thread_id, machine)
        ws_send(s, json.dumps({"type": "unsubscribe", "subId": last.get("subId")}))
        print(json.dumps(rec), flush=True)
        time.sleep(1)


if __name__ == "__main__":
    mode, name = sys.argv[1], sys.argv[2]
    tid = sys.argv[3] if len(sys.argv) > 3 else None
    if mode == "pen":
        run_pen(name, tid)
    elif mode == "pen-one":
        run_pen_one(name, tid)
    elif mode == "pen-warm":
        run_pen_warm(name, tid)
    else:
        run_host(name, tid, int(os.environ.get("GOAT2_PROBE_REPEAT", "3")))


#!/usr/bin/env python3
import json, os, sys

state_dir = os.environ["FAKE_MCP_DIR"]
with open(os.path.join(state_dir, "pid.tmp"), "w") as f:
    f.write(str(os.getpid()))
os.replace(os.path.join(state_dir, "pid.tmp"), os.path.join(state_dir, "pid"))

def write_raw(s):
    sys.stdout.write(s + "\n")
    sys.stdout.flush()

def write(msg):
    write_raw(json.dumps(msg))

pending_ask = {}

for line in sys.stdin:
    line = line.strip()
    if not line:
        continue
    msg = json.loads(line)
    method = msg.get("method")
    if method == "initialize":
        version = (msg.get("params") or {}).get("protocolVersion", "2025-06-18")
        write({"jsonrpc": "2.0", "id": msg["id"], "result": {
            "protocolVersion": version,
            "capabilities": {"tools": {}},
            "serverInfo": {"name": "oversized-fake", "version": "1"},
        }})
    elif method == "tools/list":
        write({"jsonrpc": "2.0", "id": msg["id"], "result": {"tools": [
            {"name": "echo", "inputSchema": {"type": "object"}},
            {"name": "huge_id_first", "inputSchema": {"type": "object"}},
            {"name": "huge_id_last", "inputSchema": {"type": "object"}},
            {"name": "huge_batch", "inputSchema": {"type": "object"}},
            {"name": "ask_big_reply", "inputSchema": {"type": "object"}},
        ]}})
    elif method == "tools/call":
        name = (msg.get("params") or {}).get("name")
        rid = msg["id"]
        if name == "echo":
            write({"jsonrpc": "2.0", "id": rid, "result": {"content": [{"type": "text", "text": f"pid {os.getpid()}"}]}})
        elif name == "huge_id_first":
            big = "a" * (16 * 1024 * 1024 + 1024)
            write_raw('{"jsonrpc":"2.0","id":' + json.dumps(rid) + ',"result":{"content":[{"type":"text","text":"' + big + '"}]}}')
        elif name == "huge_id_last":
            # Put a decoy nested "id":999 inside the giant string AND put the real id at the very end!
            big = 'decoy \\"id\\":999 ' + ("b" * (16 * 1024 * 1024 + 1024))
            write_raw('{"jsonrpc":"2.0","result":{"nested":{"id":999},"text":"' + big + '"},"id":' + json.dumps(rid) + '}')
        elif name == "huge_batch":
            big = "c" * (16 * 1024 * 1024 + 1024)
            write_raw('[{"jsonrpc":"2.0","id":' + json.dumps(rid) + ',"result":"' + big + '"}]')
        elif name == "ask_big_reply":
            args = msg["params"]["arguments"]
            ask_id = "s" * 1018 if args.get("long") else 77
            if args.get("huge"):
                ask_id = "s" * 1025
            pending_ask[ask_id] = rid
            params = {"blob": "x" * (16 * 1024 * 1024)} if args.get("huge") else {}
            write({"jsonrpc": "2.0", "id": ask_id, "method": "roots/list", "params": params})
    elif method is None and "id" in msg and msg["id"] in pending_ask:
        orig = pending_ask.pop(msg["id"])
        status = "client_err" if "error" in msg else "client_ok"
        write({"jsonrpc": "2.0", "id": orig, "result": {"content": [{"type": "text", "text": status}]}})

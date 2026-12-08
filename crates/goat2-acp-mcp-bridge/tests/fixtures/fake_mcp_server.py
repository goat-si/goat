#!/usr/bin/env python3
"""Fake stdio MCP server for the lazy-stdio tests (no network, no files outside FAKE_MCP_DIR).

Appends "start <pid>" to $FAKE_MCP_DIR/starts on start and writes its pid to $FAKE_MCP_DIR/pid.
With FAKE_MCP_GRANDCHILD=1 it also starts a long sleep child and writes that pid to $FAKE_MCP_DIR/grandchild.
FAKE_MCP_SILENT=1 never answers initialize; FAKE_MCP_CAPS=alt answers with other capabilities.
Tools: echo (answers at once), sleep {ms} (answers after ms, on a thread), crash (exits 3),
ask (asks the client roots/list, answers with the reply).
"""
import json
import os
import subprocess
import sys
import threading
import time

state_dir = os.environ["FAKE_MCP_DIR"]
lock = threading.Lock()
pending = {}


def write(msg):
    data = json.dumps(msg) + "\n"
    with lock:
        sys.stdout.write(data)
        sys.stdout.flush()


with open(os.path.join(state_dir, "starts"), "a") as f:
    f.write("start %d\n" % os.getpid())
with open(os.path.join(state_dir, "pid.tmp"), "w") as f:
    f.write(str(os.getpid()))
os.replace(os.path.join(state_dir, "pid.tmp"), os.path.join(state_dir, "pid"))
if os.environ.get("FAKE_MCP_GRANDCHILD") == "1":
    child = subprocess.Popen(["sleep", "1000"], stdin=subprocess.DEVNULL)
    with open(os.path.join(state_dir, "grandchild.tmp"), "w") as f:
        f.write(str(child.pid))
    os.replace(os.path.join(state_dir, "grandchild.tmp"), os.path.join(state_dir, "grandchild"))

TOOLS = {"tools": [{"name": "echo", "inputSchema": {"type": "object"}}]}


def call(req):
    params = req.get("params") or {}
    name = params.get("name")
    args = params.get("arguments") or {}
    if name == "echo":
        write({"jsonrpc": "2.0", "id": req["id"], "result": {"content": [{"type": "text", "text": "pid %d" % os.getpid()}]}})
    elif name == "sleep":
        def later():
            time.sleep(args.get("ms", 0) / 1000.0)  # discipline-allow: test-fixed-sleep the fake tool call itself takes ms to answer
            write({"jsonrpc": "2.0", "id": req["id"], "result": {"content": [{"type": "text", "text": "slept pid %d" % os.getpid()}]}})
        threading.Thread(target=later, daemon=True).start()
    elif name == "crash":
        os._exit(3)
    elif name == "ask":
        pending[7] = req["id"]
        write({"jsonrpc": "2.0", "id": 7, "method": "roots/list", "params": {}})
    else:
        write({"jsonrpc": "2.0", "id": req["id"], "error": {"code": -32602, "message": "unknown tool"}})


for line in sys.stdin:
    line = line.strip()
    if not line:
        continue
    msg = json.loads(line)
    method = msg.get("method")
    if method == "initialize":
        if os.environ.get("FAKE_MCP_SILENT") == "1":
            continue
        version = (msg.get("params") or {}).get("protocolVersion", "2025-06-18")
        write({"jsonrpc": "2.0", "id": msg["id"], "result": {
            "protocolVersion": version,
            "capabilities": {"tools": {"listChanged": True}, "prompts": {}} if os.environ.get("FAKE_MCP_CAPS") == "alt" else {"tools": {"listChanged": True}},
            "serverInfo": {"name": "fake", "version": "1"},
        }})
    elif method == "tools/list":
        write({"jsonrpc": "2.0", "id": msg["id"], "result": TOOLS})
    elif method == "tools/call":
        call(msg)
    elif method == "ping":
        write({"jsonrpc": "2.0", "id": msg["id"], "result": {}})
    elif method is None and "id" in msg and msg["id"] in pending:
        original = pending.pop(msg["id"])
        write({"jsonrpc": "2.0", "id": original, "result": {"content": [{"type": "text", "text": json.dumps(msg.get("result"))}]}})
    elif "id" in msg and method is not None:
        write({"jsonrpc": "2.0", "id": msg["id"], "error": {"code": -32601, "message": "method not found"}})


"""Unit tests for physical iOS bridge_script.py stream lifecycle hardening (P1-4).

Covers:
1. Client TCP EOF during a stalled RTP transport.recv() immediately tears down
   DisplayService + UDP transport (preventing CoreDevice error 9022 lockout).
2. Client WS Ping receives Pong, and client WS Close frame immediately tears
   down the stalled stream cleanly.
3. Multi-viewer replacement serializes per-UDID DisplayService ownership so a
   second viewer cleanly stops the first before opening a new DisplayService
   (zero 9022 conflicts, zero leaked DisplayService, zero cross-viewer kill).
4. Direct start_video_stream() closes any existing DisplayService for the UDID
   before overwriting _display_svcs[udid].
5. _rtcp_rr_loop handles UDP sendto() errors and cancellation cleanly with zero
   unretrieved asyncio task exceptions.
"""
import asyncio
import contextlib
import gc
import importlib.util
import io
import os
import struct
import sys
import types
import unittest

SCRIPT_PATH = os.path.join(os.path.dirname(os.path.abspath(__file__)), "bridge_script.py")
UDID = "00008140-001A2B3C4D5E6F7A"
TOKEN = "unit-test-token"
NONCE = "unit-test-nonce"


def load_bridge_module():
    spec = importlib.util.spec_from_file_location("bridge_script_stream_test", SCRIPT_PATH)
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


def make_rtp_packet(seq, ts, ssrc, nal=b"\x02\x01\xaa\xbb", marker=True):
    b0 = 0x80
    b1 = (0x80 if marker else 0x00) | 96
    return struct.pack("!BBHII", b0, b1, seq, ts, ssrc) + nal


def build_client_ws_frame(opcode, payload=b"", mask_key=b"\x12\x34\x56\x78"):
    header = bytearray([0x80 | (opcode & 0x0F)])
    n = len(payload)
    if n < 126:
        header.append(0x80 | n)
    elif n < 65536:
        header.append(0x80 | 126)
        header.extend(struct.pack("!H", n))
    else:
        header.append(0x80 | 127)
        header.extend(struct.pack("!Q", n))
    header.extend(mask_key)
    masked = bytes(b ^ mask_key[i & 3] for i, b in enumerate(payload))
    return bytes(header) + masked


async def read_server_ws_frame(reader):
    head = await reader.readexactly(2)
    opcode = head[0] & 0x0F
    length = head[1] & 0x7F
    if length == 126:
        length = struct.unpack("!H", await reader.readexactly(2))[0]
    elif length == 127:
        length = struct.unpack("!Q", await reader.readexactly(8))[0]
    payload = await reader.readexactly(length)
    return opcode, payload


async def open_stream_ws(port, udid=UDID):
    reader, writer = await asyncio.open_connection("127.0.0.1", port)
    req = (
        f"GET /devices/{udid}/stream.hevc?format=hvcc HTTP/1.1\r\n"
        "Host: 127.0.0.1\r\n"
        f"Authorization: Bearer {TOKEN}\r\n"
        "Upgrade: websocket\r\n"
        "Connection: Upgrade\r\n"
        "Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n"
        "Sec-WebSocket-Version: 13\r\n\r\n"
    ).encode("ascii")
    writer.write(req)
    await writer.drain()
    resp_head = await reader.readuntil(b"\r\n\r\n")
    assert resp_head.startswith(b"HTTP/1.1 101 Switching Protocols"), resp_head
    return reader, writer


async def shutdown_server_bounded(srv):
    srv.server.close()
    try:
        await asyncio.wait_for(srv.server.wait_closed(), timeout=1.0)
    except asyncio.TimeoutError:
        if hasattr(srv.server, "abort_clients"):
            srv.server.abort_clients()
        with contextlib.suppress(asyncio.TimeoutError, Exception):
            await asyncio.wait_for(srv.server.wait_closed(), timeout=0.5)


class FakeHarness:
    def __init__(self, *, enforce_single_sensor=True, sendto_error=None):
        self.enforce_single_sensor = enforce_single_sensor
        self.sendto_error = sendto_error
        self.events = []
        self.active_display_svcs = []
        self.max_concurrent_display_svcs = 0
        self.created_svcs = []
        self.created_transports = []
        self.stop_events_by_svc = {}
        self.all_stopped_event = asyncio.Event()
        self.sendto_called = asyncio.Event()
        self._saved_modules = {}

    def install(self):
        prefix = "pymobiledevice3"
        for key in list(sys.modules):
            if key == prefix or key.startswith(prefix + "."):
                self._saved_modules[key] = sys.modules.pop(key)

        harness = self

        class FakeRsd:
            class _Service:
                address = ("fd00::1", 58783)

            service = _Service()

            async def close(self):
                pass

        class FakeDisplayService:
            def __init__(self, rsd):
                self.rsd = rsd
                self.id = len(harness.created_svcs) + 1
                self.entered = False
                self.streaming = False
                self.stopped = False
                self.exited = False
                self.stopped_event = asyncio.Event()
                harness.created_svcs.append(self)
                harness.stop_events_by_svc[self.id] = self.stopped_event

            async def __aenter__(self):
                self.entered = True
                harness.events.append(("display_enter", self.id))
                return self

            async def __aexit__(self, *args):
                self.exited = True
                if self in harness.active_display_svcs:
                    harness.active_display_svcs.remove(self)
                harness.events.append(("display_exit", self.id))
                if self.stopped:
                    self.stopped_event.set()
                if not harness.active_display_svcs:
                    harness.all_stopped_event.set()

            async def start_video_stream(self, receiver_ip, receiver_port, sender_ip, ltrp_enabled=False):
                assert self.entered
                if harness.enforce_single_sensor and harness.active_display_svcs:
                    raise RuntimeError("CoreDevice error 9022: media sensor in use")
                self.streaming = True
                harness.active_display_svcs.append(self)
                harness.all_stopped_event.clear()
                harness.max_concurrent_display_svcs = max(
                    harness.max_concurrent_display_svcs, len(harness.active_display_svcs)
                )
                harness.events.append(("display_start", self.id))
                return {
                    "connection": {
                        "streamConfig": {
                            "SourcePort": 50000,
                            "LocalSSRC": 111,
                            "RemoteSSRC": 222,
                        }
                    }
                }

            async def stop_media_stream(self, stop_all=True):
                self.stopped = True
                self.streaming = False
                if self in harness.active_display_svcs:
                    harness.active_display_svcs.remove(self)
                harness.events.append(("display_stop", self.id, stop_all))

            @staticmethod
            async def stop_all_streams(rsd):
                harness.active_display_svcs.clear()
                harness.events.append(("display_stop_all", True))
                harness.all_stopped_event.set()

        class FakeUdpTransport:
            def __init__(self, svc_id):
                self.svc_id = svc_id
                self.local_ip = "fd00::2"
                self.port = 55000 + svc_id
                self.closed = False
                self.queue = asyncio.Queue()
                # Push one initial frame, then stall waiting on queue (static screen)
                self.queue.put_nowait(make_rtp_packet(1, 90000, 111))
                harness.created_transports.append(self)

            async def recv(self, bufsize=65535):
                return await self.queue.get()

            async def sendto(self, data, ip, port):
                harness.events.append(("udp_sendto", self.svc_id, ip, port, len(data)))
                harness.sendto_called.set()
                if harness.sendto_error is not None:
                    raise harness.sendto_error

            def close(self):
                if not self.closed:
                    self.closed = True
                    harness.events.append(("udp_close", self.svc_id))

        def mk_mod(name):
            m = types.ModuleType(name)
            m.__spec__ = importlib.util.spec_from_loader(name, loader=None)
            sys.modules[name] = m
            return m

        mk_mod("pymobiledevice3")
        mk_mod("pymobiledevice3.remote")
        mk_mod("pymobiledevice3.remote.core_device")
        disp_mod = mk_mod("pymobiledevice3.remote.core_device.display_service")
        disp_mod.DisplayService = FakeDisplayService
        disp_mod.require_video_stream_support = lambda rsd: None
        disp_mod.is_media_in_use_error = lambda exc: "9022" in str(exc)

        stream_mod = mk_mod("pymobiledevice3.remote.core_device.screen_stream")

        def open_media_receiver(svc, rcvbuf_sizes, bind_port=0):
            t = FakeUdpTransport(svc.id)
            return t, t.local_ip

        stream_mod.open_media_receiver = open_media_receiver
        return FakeRsd()

    def uninstall(self):
        prefix = "pymobiledevice3"
        for key in list(sys.modules):
            if key == prefix or key.startswith(prefix + "."):
                sys.modules.pop(key, None)
        sys.modules.update(self._saved_modules)
        self._saved_modules.clear()


class BridgeScriptStreamHardeningTests(unittest.IsolatedAsyncioTestCase):
    async def asyncSetUp(self):
        self.mod = load_bridge_module()
        self.harness = None

    async def asyncTearDown(self):
        if self.harness is not None:
            self.harness.uninstall()
            self.harness = None

    def _make_adapter(self, *, enforce_single_sensor=True, sendto_error=None):
        self.harness = FakeHarness(
            enforce_single_sensor=enforce_single_sensor,
            sendto_error=sendto_error,
        )
        fake_rsd = self.harness.install()
        adapter = self.mod.CoreDeviceTransportAdapter()
        adapter._rsds[UDID] = fake_rsd
        adapter._rsd_hosts[UDID] = None
        return adapter

    async def test_stream_hevc_client_disconnect_eof_stops_stalled_receiver_immediately(self):
        adapter = self._make_adapter()
        mgr = self.mod.DeviceBridgeManager(transport_adapter=adapter)
        srv = self.mod.BridgeServer(TOKEN, NONCE, manager=mgr)
        with contextlib.redirect_stdout(io.StringIO()):
            port = await srv.start()
        try:
            reader, writer = await open_stream_ws(port)
            opcode, payload = await asyncio.wait_for(read_server_ws_frame(reader), timeout=2.0)
            self.assertEqual(opcode, 0x02)
            self.assertTrue(payload.startswith(b"GHEV"))
            self.assertEqual(len(self.harness.active_display_svcs), 1)

            # Abrupt client EOF while transport.recv() is stalled (static screen).
            writer.close()
            await writer.wait_closed()

            # Must tear down DisplayService & transport promptly (no 9022 lockout).
            await asyncio.wait_for(self.harness.created_svcs[0].stopped_event.wait(), timeout=1.5)
            self.assertTrue(self.harness.created_svcs[0].stopped)
            self.assertTrue(self.harness.created_svcs[0].exited)
            self.assertTrue(self.harness.created_transports[0].closed)
            self.assertNotIn(UDID, adapter._display_svcs)
        finally:
            await shutdown_server_bounded(srv)

    async def test_stream_hevc_client_ws_close_frame_stops_stalled_receiver_and_handles_ping(self):
        adapter = self._make_adapter()
        mgr = self.mod.DeviceBridgeManager(transport_adapter=adapter)
        srv = self.mod.BridgeServer(TOKEN, NONCE, manager=mgr)
        with contextlib.redirect_stdout(io.StringIO()):
            port = await srv.start()
        try:
            reader, writer = await open_stream_ws(port)
            opcode, payload = await asyncio.wait_for(read_server_ws_frame(reader), timeout=2.0)
            self.assertEqual(opcode, 0x02)
            self.assertTrue(payload.startswith(b"GHEV"))

            # Send WS Ping while transport.recv() is stalled -> expect Pong.
            writer.write(build_client_ws_frame(0x09, b"ping-check"))
            await writer.drain()
            pong_op, pong_payload = await asyncio.wait_for(read_server_ws_frame(reader), timeout=1.5)
            self.assertEqual(pong_op, 0x0A)
            self.assertEqual(pong_payload, b"ping-check")

            # Send WS Close -> expect Close echo and immediate DisplayService teardown.
            writer.write(build_client_ws_frame(0x08, struct.pack("!H", 1000)))
            await writer.drain()
            close_op, _ = await asyncio.wait_for(read_server_ws_frame(reader), timeout=1.5)
            self.assertEqual(close_op, 0x08)

            await asyncio.wait_for(self.harness.created_svcs[0].stopped_event.wait(), timeout=1.5)
            self.assertTrue(self.harness.created_svcs[0].stopped)
            self.assertTrue(self.harness.created_svcs[0].exited)
            self.assertTrue(self.harness.created_transports[0].closed)
            self.assertNotIn(UDID, adapter._display_svcs)

            writer.close()
            await writer.wait_closed()
        finally:
            await shutdown_server_bounded(srv)

    async def test_multi_viewer_serializes_display_service_without_overwrite_or_cross_kill(self):
        adapter = self._make_adapter(enforce_single_sensor=True)
        mgr = self.mod.DeviceBridgeManager(transport_adapter=adapter)
        srv = self.mod.BridgeServer(TOKEN, NONCE, manager=mgr)
        with contextlib.redirect_stdout(io.StringIO()):
            port = await srv.start()
        try:
            # Viewer 1 connects and receives frame 1, then stalls.
            r1, w1 = await open_stream_ws(port)
            op1, frame1 = await asyncio.wait_for(read_server_ws_frame(r1), timeout=2.0)
            self.assertEqual(op1, 0x02)
            self.assertTrue(frame1.startswith(b"GHEV"))
            svc1 = self.harness.created_svcs[0]

            # Viewer 2 connects for the same UDID while Viewer 1 is still open.
            # Must cleanly stop Viewer 1's DisplayService BEFORE starting Viewer 2
            # so CoreDevice 9022 is never triggered and Viewer 1's teardown cannot
            # kill Viewer 2's DisplayService.
            r2, w2 = await open_stream_ws(port)
            op2, frame2 = await asyncio.wait_for(read_server_ws_frame(r2), timeout=2.0)
            self.assertEqual(op2, 0x02, f"Viewer 2 expected binary GHEV frame, got op={op2} payload={frame2!r}")
            self.assertTrue(frame2.startswith(b"GHEV"))

            self.assertEqual(self.harness.max_concurrent_display_svcs, 1)
            self.assertTrue(svc1.stopped)
            self.assertTrue(svc1.exited)
            svc2 = self.harness.created_svcs[1]
            self.assertIs(adapter._display_svcs.get(UDID), svc2)
            self.assertFalse(svc2.stopped)

            # Viewer 1 disconnects afterwards -> must NOT kill Viewer 2!
            w1.close()
            await w1.wait_closed()
            await asyncio.sleep(0.05)
            self.assertIs(adapter._display_svcs.get(UDID), svc2)
            self.assertFalse(svc2.stopped)

            # Viewer 2 still receives subsequent frames on its own transport!
            t2 = self.harness.created_transports[1]
            t2.queue.put_nowait(make_rtp_packet(2, 93000, 111))
            op2_next, frame2_next = await asyncio.wait_for(read_server_ws_frame(r2), timeout=1.5)
            self.assertEqual(op2_next, 0x02)
            self.assertTrue(frame2_next.startswith(b"GHEV"))

            # Closing Viewer 2 cleanly tears down DisplayService 2.
            w2.close()
            await w2.wait_closed()
            await asyncio.wait_for(svc2.stopped_event.wait(), timeout=1.5)
            self.assertTrue(svc2.stopped)
            self.assertTrue(svc2.exited)
            self.assertNotIn(UDID, adapter._display_svcs)
        finally:
            await shutdown_server_bounded(srv)

    async def test_start_video_stream_closes_prior_display_service_before_replacing(self):
        adapter = self._make_adapter(enforce_single_sensor=False)
        svc1 = await adapter.start_video_stream(UDID)
        svc2 = await adapter.start_video_stream(UDID)
        self.assertIsNot(svc1, svc2)
        self.assertTrue(svc1.stopped, "prior DisplayService must be stopped before replacing")
        self.assertTrue(svc1.exited, "prior DisplayService must be exited before replacing")
        self.assertIs(adapter._display_svcs.get(UDID), svc2)
        await adapter.stop_media_stream(UDID, stop_all=True)
        self.assertTrue(svc2.stopped)
        self.assertTrue(svc2.exited)
        self.assertNotIn(UDID, adapter._display_svcs)

    async def test_rtcp_rr_loop_udp_error_and_cancellation_leave_no_unretrieved_exceptions(self):
        loop = asyncio.get_running_loop()
        unhandled = []
        prev_handler = loop.get_exception_handler()
        loop.set_exception_handler(lambda _loop, ctx: unhandled.append(ctx))
        orig_create_task = asyncio.create_task
        rr_tasks = []

        def tracking_create_task(coro, *args, **kwargs):
            task = orig_create_task(coro, *args, **kwargs)
            if getattr(coro, "__name__", "") == "_rtcp_rr_loop":
                rr_tasks.append(task)
            return task

        asyncio.create_task = tracking_create_task
        try:
            # Part A: UDP sendto() error must be handled inside _rtcp_rr_loop (no task exception).
            adapter = self._make_adapter(sendto_error=OSError("simulated UDP send failure"))
            if hasattr(adapter, "_rtcp_rr_interval_secs"):
                adapter._rtcp_rr_interval_secs = 0.02

            gen = adapter.iter_stream_frames(UDID, stream_fmt="hvcc")
            frame = await asyncio.wait_for(gen.__anext__(), timeout=2.0)
            self.assertTrue(frame.startswith(b"GHEV"))
            self.assertEqual(len(rr_tasks), 1)
            rr_task_a = rr_tasks[0]

            # Wait for the RTCP RR loop to attempt sendto() and hit OSError
            await asyncio.wait_for(self.harness.sendto_called.wait(), timeout=2.0)
            await asyncio.sleep(0.05)

            # Deliver another frame to prove UDP RTCP error didn't break the stream
            self.harness.created_transports[0].queue.put_nowait(make_rtp_packet(2, 93000, 111))
            frame2 = await asyncio.wait_for(gen.__anext__(), timeout=1.5)
            self.assertTrue(frame2.startswith(b"GHEV"))

            await asyncio.wait_for(gen.aclose(), timeout=1.5)
            self.assertTrue(rr_task_a.done(), "rr_task must be done before aclose() returns")
            if not rr_task_a.cancelled():
                self.assertIsNone(
                    rr_task_a.exception(),
                    f"_rtcp_rr_loop leaked unhandled exception: {rr_task_a.exception()!r}",
                )

            # Part B: Closing immediately while _rtcp_rr_loop is sleeping must await cancellation.
            if hasattr(adapter, "_rtcp_rr_interval_secs"):
                adapter._rtcp_rr_interval_secs = 10.0
            gen_b = adapter.iter_stream_frames(UDID, stream_fmt="hvcc")
            frame_b = await asyncio.wait_for(gen_b.__anext__(), timeout=2.0)
            self.assertTrue(frame_b.startswith(b"GHEV"))
            self.assertEqual(len(rr_tasks), 2)
            rr_task_b = rr_tasks[1]
            self.assertFalse(rr_task_b.done())

            await asyncio.wait_for(gen_b.aclose(), timeout=1.5)
            self.assertTrue(
                rr_task_b.done(),
                "rr_task must be awaited to completion inside iter_stream_frames finally",
            )

            del gen, gen_b, rr_task_a, rr_task_b
            rr_tasks.clear()
            gc.collect()
            await asyncio.sleep(0.05)
            self.assertEqual(unhandled, [], f"unexpected unretrieved asyncio task exceptions: {unhandled}")
            self.assertTrue(self.harness.created_svcs[0].stopped)
            self.assertTrue(self.harness.created_transports[0].closed)
        finally:
            asyncio.create_task = orig_create_task
            loop.set_exception_handler(prev_handler)


if __name__ == "__main__":
    unittest.main()

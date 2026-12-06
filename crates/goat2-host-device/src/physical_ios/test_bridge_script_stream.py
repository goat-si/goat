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


async def open_stream_ws(port, udid=UDID, query="format=hvcc"):
    reader, writer = await asyncio.open_connection("127.0.0.1", port)
    qs = f"?{query}" if query else ""
    req = (
        f"GET /devices/{udid}/stream.hevc{qs} HTTP/1.1\r\n"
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

    async def test_special_keys_and_hardware_buttons_normalization(self):
        self.assertEqual(self.mod.normalize_hid_key("ArrowUp"), "up")
        self.assertEqual(self.mod.normalize_hid_key("ArrowDown"), "down")
        self.assertEqual(self.mod.normalize_hid_key("ArrowLeft"), "left")
        self.assertEqual(self.mod.normalize_hid_key("ArrowRight"), "right")
        self.assertEqual(self.mod.normalize_hid_key("Enter"), "enter")
        self.assertEqual(self.mod.normalize_hid_key("Return"), "enter")
        self.assertEqual(self.mod.normalize_hid_key("NumpadEnter"), "enter")
        self.assertEqual(self.mod.normalize_hid_key("Backspace"), "backspace")
        self.assertEqual(self.mod.normalize_hid_key("Escape"), "escape")
        self.assertEqual(self.mod.normalize_hid_key("Esc"), "escape")
        self.assertEqual(self.mod.normalize_hid_key("Tab"), "tab")
        self.assertEqual(self.mod.normalize_hid_key(" "), "space")
        self.assertEqual(self.mod.normalize_hid_key("Spacebar"), "space")
        self.assertEqual(self.mod.normalize_hid_key("Delete"), "delete")
        self.assertEqual(self.mod.normalize_hid_key("ForwardDelete"), "delete")
        self.assertEqual(self.mod.normalize_hid_key("Home"), "home")
        self.assertEqual(self.mod.normalize_hid_key("End"), "end")
        self.assertEqual(self.mod.normalize_hid_key("PageUp"), "pageup")
        self.assertEqual(self.mod.normalize_hid_key("PageDown"), "pagedown")
        self.assertEqual(self.mod.normalize_hid_key("VolumeUp"), "volume-up")
        self.assertEqual(self.mod.normalize_hid_key("AudioVolumeDown"), "volume-down")
        self.assertEqual(self.mod.normalize_hid_key("AudioVolumeMute"), "mute")
        self.assertEqual(self.mod.normalize_hid_key("Lock"), "lock")
        self.assertEqual(self.mod.normalize_hid_key("Power"), "lock")
        self.assertEqual(self.mod.normalize_hid_key("a"), "a")
        self.assertEqual(self.mod.normalize_hid_modifier("Control"), "ctrl")
        self.assertEqual(self.mod.normalize_hid_modifier("Option"), "alt")
        self.assertEqual(self.mod.normalize_hid_modifier("Meta"), "command")
        self.assertEqual(self.mod.normalize_hardware_button("VolumeUp"), "volume-up")
        self.assertEqual(self.mod.normalize_hardware_button("AudioVolumeDown"), "volume-down")
        self.assertEqual(self.mod.normalize_hardware_button("Power"), "lock")
        self.assertEqual(self.mod.normalize_hardware_button("Home"), "home")

        # End-to-end send_input test against mock UniversalHIDServiceService + IndigoHIDService
        adapter = self._make_adapter()
        kbd_events = []
        btn_events = []

        hid_mod = types.ModuleType("pymobiledevice3.remote.core_device.hid_service")
        hid_mod.__spec__ = importlib.util.spec_from_loader(hid_mod.__name__, loader=None)
        hid_mod.KEYBOARD_ATTACH_SETTLE_SECONDS = 0.0
        hid_mod.KEY_LEFT_CTRL = 224
        hid_mod.KEY_LEFT_SHIFT = 225
        hid_mod.KEY_LEFT_ALT = 226
        hid_mod.KEY_LEFT_GUI = 227
        hid_mod.KEY_ENTER = 40
        hid_mod.KEY_ESC = 41
        hid_mod.KEY_BACKSPACE = 42
        hid_mod.KEY_TAB = 43
        hid_mod.KEY_SPACE = 44
        hid_mod.KEY_UP = 82
        hid_mod.KEY_DOWN = 81
        hid_mod.KEY_LEFT = 80
        hid_mod.KEY_RIGHT = 79
        hid_mod.ASCII_TO_HID = {"a": (4, False), "c": (6, False)}
        hid_mod.HID_BUTTON_STATE_DOWN = 1
        hid_mod.HID_BUTTON_STATE_UP = 0

        class FakeUniversalHid:
            def __init__(self, rsd):
                self.rsd = rsd

            async def __aenter__(self):
                return self

            async def __aexit__(self, *args):
                pass

            async def create_keyboard_service(self):
                return 7

            async def send_keyboard(self, service_id, usage_codes=()):
                kbd_events.append((service_id, list(usage_codes)))

        class FakeIndigoHid:
            def __init__(self, rsd):
                self.rsd = rsd

            async def __aenter__(self):
                return self

            async def __aexit__(self, *args):
                pass

            async def send_button(self, page, code, state_val):
                btn_events.append((page, code, state_val))

        hid_mod.UniversalHIDServiceService = FakeUniversalHid
        hid_mod.IndigoHIDService = FakeIndigoHid
        sys.modules["pymobiledevice3.remote.core_device.hid_service"] = hid_mod

        for key_name, expected_code in (
            ("ArrowUp", 82),
            ("ArrowDown", 81),
            ("ArrowLeft", 80),
            ("ArrowRight", 79),
            ("Return", 40),
            ("Backspace", 42),
            ("Escape", 41),
            ("Tab", 43),
            (" ", 44),
            ("Delete", 76),
            ("Home", 74),
            ("End", 77),
            ("PageUp", 75),
            ("PageDown", 78),
        ):
            kbd_events.clear()
            await adapter.send_input(UDID, {"type": "keyPress", "key": key_name, "modifiers": []})
            self.assertEqual(kbd_events, [(7, [expected_code]), (7, [])], f"key={key_name}")

        # Modified shortcut with DOM modifier names
        kbd_events.clear()
        await adapter.send_input(UDID, {"type": "keyPress", "key": "c", "modifiers": ["Meta", "Shift"]})
        self.assertEqual(kbd_events, [(7, [227, 225, 6]), (7, [])])

        # Hardware button keys via keyPress (without modifiers) and button command
        btn_events.clear()
        await adapter.send_input(UDID, {"type": "keyPress", "key": "VolumeUp", "modifiers": []})
        self.assertEqual(btn_events, [(0x0C, 0xE9, 1), (0x0C, 0xE9, 0)])

        btn_events.clear()
        await adapter.send_input(UDID, {"type": "keyPress", "key": "Lock", "modifiers": []})
        self.assertEqual(btn_events, [(0x0C, 0x30, 1), (0x0C, 0x30, 0)])

        btn_events.clear()
        await adapter.send_input(UDID, {"type": "button", "name": "AudioVolumeDown"})
        self.assertEqual(btn_events, [(0x0C, 0xEA, 1), (0x0C, 0xEA, 0)])

        with self.assertRaises(self.mod.BridgeError) as ctx:
            await adapter.send_input(UDID, {"type": "keyPress", "key": "UnsupportedKey", "modifiers": []})
        self.assertEqual(ctx.exception.status, 400)
        self.assertEqual(ctx.exception.code, "invalid_input")

    async def test_stream_hevc_supports_default_hvcc_and_annexb_and_discontinuity_and_rejects_bad_format(self):
        adapter = self._make_adapter()
        vps = bytes([32 << 1, 1, 0xAA, 0xBB])
        sps = bytes([33 << 1, 1]) + bytes(range(1, 16))
        pps = bytes([34 << 1, 1, 0xCC, 0xDD])
        idr = bytes([19 << 1, 1, 0x11, 0x22, 0x33])
        trail = bytes([1 << 1, 1, 0x44, 0x55])

        async def sample_rtp():
            yield make_rtp_packet(1, 90000, 77, vps, marker=False)
            yield make_rtp_packet(2, 90000, 77, sps, marker=False)
            yield make_rtp_packet(3, 90000, 77, pps, marker=False)
            yield make_rtp_packet(4, 90000, 77, idr, marker=True)
            # Introduce sequence gap (skip seq 5) -> next AU should carry discontinuity flag (0x04)
            yield make_rtp_packet(6, 93000, 77, trail, marker=True)
            yield make_rtp_packet(7, 96000, 77, trail, marker=True)

        # 1. Default / hvcc mode: GHEV + HVCC_LENGTH_PREFIXED (0x08) + KEYFRAME (0x01) + HAS_PARAM_SETS (0x02)
        hvcc_frames = [f async for f in adapter.iter_stream_frames(UDID, stream_fmt="hvcc", rtp_source=sample_rtp())]
        self.assertEqual(len(hvcc_frames), 2)
        self.assertEqual(hvcc_frames[0][:4], b"GHEV")
        self.assertEqual(hvcc_frames[0][4], 1)
        flags0 = hvcc_frames[0][5]
        self.assertEqual(flags0 & 0x0B, 0x0B)  # keyframe | has_param_sets | hvcc_length_prefixed
        self.assertEqual(flags0 & 0x04, 0x00)  # no discontinuity on clean first AU
        self.assertEqual(hvcc_frames[1][5] & 0x04, 0x04)  # discontinuity after seq gap

        # 2. Annex-B mode: GHEV + Annex-B 00 00 00 01 start codes (HVCC flag 0x08 NOT set)
        annexb_frames = [f async for f in adapter.iter_stream_frames(UDID, stream_fmt="annexb", rtp_source=sample_rtp())]
        self.assertEqual(len(annexb_frames), 2)
        self.assertEqual(annexb_frames[0][:4], b"GHEV")
        self.assertEqual(annexb_frames[0][4], 1)
        flags_ab = annexb_frames[0][5]
        self.assertEqual(flags_ab & 0x08, 0x00)  # Annex-B (not hvcc length-prefixed)
        self.assertEqual(flags_ab & 0x03, 0x03)  # keyframe | has_param_sets
        payload_ab = annexb_frames[0][16:]
        self.assertTrue(payload_ab.startswith(b"\x00\x00\x00\x01"))
        self.assertIn(b"\x00\x00\x00\x01" + idr, payload_ab)
        self.assertEqual(annexb_frames[1][5] & 0x04, 0x04)  # discontinuity propagated in annexb too

        # 3. WS endpoint: omitted format defaults to hvcc, ?format=annexb selects annexb, invalid rejects cleanly
        mgr = self.mod.DeviceBridgeManager(transport_adapter=adapter)
        srv = self.mod.BridgeServer(TOKEN, NONCE, manager=mgr)
        with contextlib.redirect_stdout(io.StringIO()):
            port = await srv.start()
        try:
            # Default (omitted ?format=) -> GHEV with hvcc flag
            r_def, w_def = await open_stream_ws(port, query="")
            op_def, payload_def = await asyncio.wait_for(read_server_ws_frame(r_def), timeout=2.0)
            self.assertEqual(op_def, 0x02)
            self.assertTrue(payload_def.startswith(b"GHEV"))
            self.assertEqual(payload_def[5] & 0x08, 0x08)
            w_def.close()
            await w_def.wait_closed()
            await asyncio.wait_for(self.harness.created_svcs[0].stopped_event.wait(), timeout=1.5)

            # Explicit ?format=annexb -> GHEV with Annex-B payload
            r_ab, w_ab = await open_stream_ws(port, query="format=annexb")
            op_ab, payload_ab_ws = await asyncio.wait_for(read_server_ws_frame(r_ab), timeout=2.0)
            self.assertEqual(op_ab, 0x02)
            self.assertTrue(payload_ab_ws.startswith(b"GHEV"))
            self.assertEqual(payload_ab_ws[5] & 0x08, 0x00)
            self.assertTrue(payload_ab_ws[16:].startswith(b"\x00\x00\x00\x01"))
            w_ab.close()
            await w_ab.wait_closed()
            await asyncio.wait_for(self.harness.created_svcs[1].stopped_event.wait(), timeout=1.5)

            # Unsupported format -> structured JSON WS error frame without starting a new DisplayService
            created_before = len(self.harness.created_svcs)
            r_bad, w_bad = await open_stream_ws(port, query="format=bogus")
            op_bad, err_bytes = await asyncio.wait_for(read_server_ws_frame(r_bad), timeout=2.0)
            self.assertEqual(op_bad, 0x01)
            err_obj = self.mod.json.loads(err_bytes.decode("utf-8"))
            self.assertFalse(err_obj["ok"])
            self.assertEqual(err_obj["code"], "invalid_input")
            self.assertEqual(len(self.harness.created_svcs), created_before)
            w_bad.close()
            await w_bad.wait_closed()
        finally:
            await shutdown_server_bounded(srv)
    def _install_keep_awake_fakes(self, *, heartbeat_error=None):
        """Fake PowerAssertionService + IndigoHIDService recording every assertion and press."""
        rec = types.SimpleNamespace(assertions=[], released=[], presses=[], hid_closed=0,
                                    heartbeat_error=heartbeat_error)

        class FakeAssertion:
            def __init__(self, kind, timeout):
                self.kind = kind
                self.timeout = timeout

            async def __aenter__(self):
                rec.assertions.append((self.kind, self.timeout))
                return self

            async def __aexit__(self, *args):
                rec.released.append(self.kind)

        class FakePowerAssertionService:
            def __init__(self, rsd):
                self.rsd = rsd

            async def __aenter__(self):
                return self

            async def __aexit__(self, *args):
                return None

            def create_power_assertion(self, kind, name, timeout, details):
                assert name == "goat.keep-awake"
                return FakeAssertion(kind, timeout)

        class FakeIndigo:
            def __init__(self, rsd):
                self.rsd = rsd

            async def __aenter__(self):
                return self

            async def __aexit__(self, *args):
                rec.hid_closed += 1

            async def send_button(self, page, code, state):
                if rec.heartbeat_error is not None:
                    raise rec.heartbeat_error
                rec.presses.append((page, code, state))

        def mk_mod(name):
            m = types.ModuleType(name)
            m.__spec__ = importlib.util.spec_from_loader(name, loader=None)
            sys.modules[name] = m
            return m

        mk_mod("pymobiledevice3.services")
        mk_mod("pymobiledevice3.services.power_assertion").PowerAssertionService = FakePowerAssertionService
        hid = mk_mod("pymobiledevice3.remote.core_device.hid_service")
        hid.IndigoHIDService = FakeIndigo
        hid.HID_BUTTON_STATE_DOWN = 1
        hid.HID_BUTTON_STATE_UP = 0
        return rec

    async def _wait_for(self, predicate, timeout=3.0):
        loop = asyncio.get_running_loop()
        deadline = loop.time() + timeout
        while not predicate():
            if loop.time() > deadline:
                self.fail("condition not reached in time")
            await asyncio.sleep(0.005)

    async def test_stream_hevc_forwards_sensor_conflict_9022_as_structured_json_error(self):
        adapter = self._make_adapter()

        async def always_busy(self_svc, *args, **kwargs):
            raise RuntimeError("CoreDevice error 9022: media sensor in use")

        sys.modules["pymobiledevice3.remote.core_device.display_service"].DisplayService.start_video_stream = always_busy
        mgr = self.mod.DeviceBridgeManager(transport_adapter=adapter)
        srv = self.mod.BridgeServer(TOKEN, NONCE, manager=mgr)
        with contextlib.redirect_stdout(io.StringIO()):
            port = await srv.start()
        try:
            for query in ("", "format=annexb"):
                reader, writer = await open_stream_ws(port, query=query)
                opcode, payload = await asyncio.wait_for(read_server_ws_frame(reader), timeout=2.0)
                self.assertEqual(opcode, 0x01)
                err = self.mod.json.loads(payload.decode("utf-8"))
                self.assertEqual(err, {
                    "ok": False,
                    "code": "sensor_conflict_9022",
                    "message": "Device camera/media sensor is busy (error 9022); call stop-all-streams",
                })
                writer.close()
                await writer.wait_closed()
            # 9022 is a sensor conflict, not a dead tunnel: the cached RSD survives.
            self.assertIn(UDID, adapter._rsds)
        finally:
            await shutdown_server_bounded(srv)

    async def test_keep_awake_start_holds_both_assertions_and_sends_attention_pulse(self):
        adapter = self._make_adapter()
        rec = self._install_keep_awake_fakes()
        status = await adapter.start_keep_awake(UDID)
        try:
            self.assertEqual(status, {"ok": True, "active": True, "powerAssertion": True, "heartbeat": True})
            self.assertEqual(rec.assertions, [
                ("AMDPowerAssertionTypeWirelessSync", 300.0),
                ("PreventUserIdleSystemSleep", 300.0),
            ])
            self.assertEqual(rec.presses, [(0x0C, 0x00, 1), (0x0C, 0x00, 0)])
            # The heartbeat never touches DisplayService or the input HID session.
            self.assertEqual(self.harness.created_svcs, [])
            self.assertNotIn(UDID, adapter._hid_svcs)
            again = await adapter.start_keep_awake(UDID)
            self.assertTrue(again["active"])
            self.assertEqual(len(rec.assertions), 2, "already holding: no second set")
        finally:
            await adapter.stop_keep_awake(UDID)

    async def test_keep_awake_renews_and_pulses_periodically_then_releases_on_stop(self):
        adapter = self._make_adapter()
        rec = self._install_keep_awake_fakes()
        adapter.KEEP_AWAKE_RENEW_SECS = 0.06
        adapter.KEEP_AWAKE_HEARTBEAT_SECS = 0.02
        adapter.KEEP_AWAKE_PULSE_SECS = 0.0
        await adapter.start_keep_awake(UDID)
        state = adapter._keep_awake[UDID]
        await self._wait_for(lambda: state["renewals"] >= 3 and state["heartbeats"] >= 6)
        # Each renewal takes a fresh pair before releasing the previous pair (never a gap).
        self.assertGreaterEqual(len(rec.assertions), 6)
        self.assertEqual(len(rec.released), len(rec.assertions) - 2)
        status = await adapter.stop_keep_awake(UDID)
        self.assertFalse(status["active"])
        self.assertEqual(len(rec.released), len(rec.assertions))
        self.assertEqual(rec.hid_closed, 1)
        self.assertTrue(state["task"].done())
        presses = len(rec.presses)
        await asyncio.sleep(0.08)
        self.assertEqual(len(rec.presses), presses, "no heartbeat after stop")

    async def test_close_tunnel_and_manager_shutdown_stop_keep_awake(self):
        adapter = self._make_adapter()
        rec = self._install_keep_awake_fakes()
        mgr = self.mod.DeviceBridgeManager(transport_adapter=adapter)
        status = await mgr.set_keep_awake(UDID, True)
        self.assertTrue(status["active"])
        await mgr.shutdown()
        self.assertNotIn(UDID, adapter._keep_awake)
        self.assertEqual(sorted(rec.released), sorted(k for k, _ in rec.assertions))
        self.assertNotIn(UDID, adapter._rsds)

    async def test_keep_awake_transport_drop_invalidates_cached_rsd(self):
        adapter = self._make_adapter()
        rec = self._install_keep_awake_fakes()
        adapter.KEEP_AWAKE_HEARTBEAT_SECS = 0.02
        adapter.KEEP_AWAKE_PULSE_SECS = 0.0
        await adapter.start_keep_awake(UDID)
        rec.heartbeat_error = ConnectionResetError(54, "Connection reset by peer")
        await self._wait_for(lambda: UDID not in adapter._rsds and UDID not in adapter._keep_awake)
        self.assertEqual(sorted(rec.released), sorted(k for k, _ in rec.assertions))

    async def test_keep_awake_route_and_transport_failures_invalidate_rsd_but_other_errors_do_not(self):
        adapter = self._make_adapter()
        self._install_keep_awake_fakes()
        cap = types.ModuleType("pymobiledevice3.remote.core_device.screen_capture_service")
        cap.__spec__ = importlib.util.spec_from_loader(cap.__name__, loader=None)
        failure = {"exc": RuntimeError("decoder hiccup")}

        class FakeCapture:
            def __init__(self, rsd):
                pass

            async def capture_screenshot(self, requested_format="png"):
                raise failure["exc"]

        cap.ScreenCaptureService = FakeCapture
        sys.modules[cap.__name__] = cap
        mgr = self.mod.DeviceBridgeManager(transport_adapter=adapter)
        srv = self.mod.BridgeServer(TOKEN, NONCE, manager=mgr)
        with contextlib.redirect_stdout(io.StringIO()):
            port = await srv.start()

        async def call(method, path, body=b""):
            reader, writer = await asyncio.open_connection("127.0.0.1", port)
            writer.write(
                f"{method} {path} HTTP/1.1\r\nHost: x\r\nAuthorization: Bearer {TOKEN}\r\n"
                f"Content-Length: {len(body)}\r\n\r\n".encode() + body
            )
            await writer.drain()
            raw = await asyncio.wait_for(reader.read(), timeout=3.0)
            writer.close()
            head, _, payload = raw.partition(b"\r\n\r\n")
            return int(head.split(b" ")[1]), payload

        try:
            status, payload = await call("POST", f"/devices/{UDID}/keep-awake", b'{"enabled": true}')
            self.assertEqual(status, 200)
            self.assertTrue(self.mod.json.loads(payload)["active"])
            status, _ = await call("POST", f"/devices/{UDID}/keep-awake", b'{"enabled": "yes"}')
            self.assertEqual(status, 400)
            status, payload = await call("POST", f"/devices/{UDID}/keep-awake", b'{"enabled": false}')
            self.assertEqual(status, 200)
            self.assertFalse(self.mod.json.loads(payload)["active"])

            status, _ = await call("GET", f"/devices/{UDID}/screenshot")
            self.assertEqual(status, 502)
            self.assertIn(UDID, adapter._rsds, "a non-transport failure keeps the cached RSD")

            failure["exc"] = BrokenPipeError(32, "Broken pipe")
            status, _ = await call("GET", f"/devices/{UDID}/screenshot")
            self.assertEqual(status, 502)
            await self._wait_for(lambda: UDID not in adapter._rsds)
        finally:
            await shutdown_server_bounded(srv)

    async def test_list_devices_reports_lock_only_from_authoritative_lockstate(self):
        adapter = self._make_adapter()

        class Mux:
            serial = UDID
            is_network = False

        class FakeLockdown:
            all_values = {"PasswordProtected": True, "ProductType": "iPhone17,3",
                          "DeviceName": "Phone", "ProductVersion": "27.1"}

            async def close(self):
                pass

        def mk_mod(name):
            m = types.ModuleType(name)
            m.__spec__ = importlib.util.spec_from_loader(name, loader=None)
            sys.modules[name] = m
            return m

        async def usbmux_list_devices():
            return [Mux()]

        mk_mod("pymobiledevice3.usbmux").list_devices = usbmux_list_devices
        mk_mod("pymobiledevice3.lockdown").create_using_usbmux = lambda serial, autopair=None: FakeLockdown()
        lock = {"value": {"deviceLocked": False}}

        class FakeInfo:
            def __init__(self, rsd):
                pass

            async def get_lockstate(self):
                return lock["value"]

        mk_mod("pymobiledevice3.remote.core_device.device_info").DeviceInfoService = FakeInfo

        # Passcode set + open tunnel reporting unlocked -> unlocked (never PasswordProtected).
        self.assertIs((await adapter.list_devices())[0]["locked"], False)
        lock["value"] = "Locked"
        self.assertIs((await adapter.list_devices())[0]["locked"], True)
        lock["value"] = {"unexpected": 1}
        self.assertIsNone((await adapter.list_devices())[0]["locked"])
        # No open tunnel: unknown, and discovery does not open one to find out.
        adapter._rsds.pop(UDID)
        self.assertIsNone((await adapter.list_devices())[0]["locked"])
        self.assertNotIn(UDID, adapter._rsds)

    async def test_viewer_socket_write_failure_does_not_invalidate_device_rsd(self):
        adapter = self._make_adapter()
        real_write = self.mod._ws_write_frame

        async def failing_media_write(writer, opcode, payload=b""):
            if opcode == 0x02:
                raise BrokenPipeError(32, "viewer went away")
            return await real_write(writer, opcode, payload)

        self.mod._ws_write_frame = failing_media_write
        mgr = self.mod.DeviceBridgeManager(transport_adapter=adapter)
        srv = self.mod.BridgeServer(TOKEN, NONCE, manager=mgr)
        with contextlib.redirect_stdout(io.StringIO()):
            port = await srv.start()
        try:
            reader, writer = await open_stream_ws(port, query="")
            await asyncio.wait_for(self.harness.created_svcs[0].stopped_event.wait(), timeout=2.0)
            writer.close()
            with contextlib.suppress(Exception):
                await writer.wait_closed()
            for _ in range(20):
                await asyncio.sleep(0)
            self.assertIn(UDID, adapter._rsds, "a viewer-side write failure is not a device failure")
        finally:
            self.mod._ws_write_frame = real_write
            await shutdown_server_bounded(srv)



if __name__ == "__main__":
    unittest.main()

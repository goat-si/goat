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

    async def test_lockdown_probes_never_request_trust(self):
        calls = []

        def factory(serial, autopair=True):
            calls.append((serial, autopair))
            return types.SimpleNamespace(paired=True)

        await self.mod._create_usbmux_lockdown(factory, UDID)
        self.assertEqual(calls, [(UDID, False)])

        def unsupported(serial):
            calls.append(serial)

        def opaque(serial, **kwargs):
            calls.append(serial)

        for unsafe in (unsupported, opaque):
            with self.assertRaises(self.mod.BridgeError) as failed:
                await self.mod._create_usbmux_lockdown(unsafe, UDID, autopair=False)
            self.assertEqual(failed.exception.code, "sidecar_unavailable")
        self.assertEqual(len(calls), 1)

    async def test_lockdown_untrusted_session_is_closed(self):
        closed = []

        def factory(serial, autopair=True):
            return types.SimpleNamespace(paired=False, close=lambda: closed.append(True))

        with self.assertRaises(self.mod.BridgeError) as failed:
            await self.mod._create_usbmux_lockdown(factory, UDID)
        self.assertEqual(failed.exception.code, "pairing_required")
        self.assertEqual(closed, [True])

    async def test_lockdown_pair_requires_usb_and_bounds_consent(self):
        calls = []

        def factory(serial, autopair=False, connection_type=None, pair_timeout=None):
            calls.append((serial, autopair, connection_type, pair_timeout))
            return types.SimpleNamespace(paired=True, udid=serial)

        await self.mod._create_usbmux_lockdown(factory, UDID, autopair=True)
        self.assertEqual(calls, [(UDID, True, "USB", 20)])

    async def test_lockdown_rejects_wrong_device_before_enabling_wifi(self):
        closed = []

        def factory(serial, autopair=False, connection_type=None, pair_timeout=None):
            return types.SimpleNamespace(paired=True, udid="ABCD", close=lambda: closed.append(True))

        with self.assertRaises(self.mod.BridgeError) as failed:
            await self.mod._create_usbmux_lockdown(factory, UDID, autopair=True)
        self.assertEqual(failed.exception.code, "pairing_required")
        self.assertEqual(closed, [True])

    async def test_lockdown_rejects_nonlocal_pair_before_connect(self):
        adapter = self._make_adapter()
        for host in ("100.64.0.1", "127.0.0.1", "::1", "fe80::1%en0", "example.invalid"):
            with self.assertRaises(self.mod.BridgeError) as failed:
                await adapter.pair_wifi(UDID, host)
            self.assertEqual(failed.exception.code, "remote_vpn_blocked")
            self.assertIsNone(adapter.wifi_host_for(UDID))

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

        FakeLockdown.paired = False
        untrusted, = await adapter.list_devices()
        self.assertTrue(untrusted.get("pairingRequired"))
        self.assertEqual(untrusted["iosVersion"], "")
        FakeLockdown.paired = True
        trusted, = await adapter.list_devices()
        self.assertFalse(trusted.get("pairingRequired", False))
        self.assertEqual(trusted["iosVersion"], "27.1")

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

    def _install_pios273_fakes(
        self,
        *,
        lockstate_fn,
        lockdown_get_value_fn,
        ax_elements_fn,
        capture_fn=None,
    ):
        """Install fake DeviceInfoService, Lockdown, AccessibilityAudit, ScreenCaptureService, and HID."""
        rec = types.SimpleNamespace(
            screen_capture_inits=0,
            screen_capture_enters=0,
            screen_capture_exits=0,
            screen_capture_calls=0,
            lockdown_keys=[],
            show_visuals=[],
            hid_taps=[],
        )

        def mk_mod(name):
            m = types.ModuleType(name)
            m.__spec__ = importlib.util.spec_from_loader(name, loader=None)
            sys.modules[name] = m
            return m

        class FakeDeviceInfoService:
            def __init__(self, rsd):
                self.rsd = rsd

            async def __aenter__(self):
                return self

            async def __aexit__(self, *args):
                return None

            async def get_lockstate(self):
                return await lockstate_fn()

        class FakeLockdown:
            async def get_value(self, domain=None, key=None):
                rec.lockdown_keys.append(key)
                return await lockdown_get_value_fn(key)

            async def close(self):
                pass

        class FakeAccessibilityAudit:
            def __init__(self, rsd):
                self.rsd = rsd

            async def __aenter__(self):
                return self

            async def __aexit__(self, *args):
                return None

            async def set_show_visuals(self, on):
                rec.show_visuals.append(bool(on))

            def iter_elements(self):
                return ax_elements_fn()

        class FakeScreenCaptureService:
            def __init__(self, rsd):
                self.rsd = rsd
                self.entered = False
                rec.screen_capture_inits += 1

            async def __aenter__(self):
                self.entered = True
                rec.screen_capture_enters += 1
                return self

            async def __aexit__(self, *args):
                self.entered = False
                rec.screen_capture_exits += 1

            async def capture_screenshot(self, requested_format="png"):
                assert self.entered, "ScreenCaptureService must be entered"
                rec.screen_capture_calls += 1
                if capture_fn is not None:
                    return await capture_fn(rec.screen_capture_calls)
                # Minimal valid 1x1 RGB PNG so PIL.Image.open succeeds in observe() tests.
                minimal_png = (
                    b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR\x00\x00\x00\x01\x00\x00\x00\x01"
                    b"\x08\x02\x00\x00\x00\x90wS\xde\x00\x00\x00\x0cIDATx\x9cc`\x00\x00"
                    b"\x00\x02\x00\x01H\xaf\xa4q\x00\x00\x00\x00IEND\xaeB`\x82"
                )
                return {"image": minimal_png}

        class FakeTouchSession:
            async def __aenter__(self):
                return self

            async def __aexit__(self, *args):
                return None

        class FakeUniversalHid:
            def __init__(self, rsd):
                self.rsd = rsd

            async def __aenter__(self):
                return self

            async def __aexit__(self, *args):
                return None

            def touch_session(self):
                return FakeTouchSession()

            async def active_touchscreen_service_id(self):
                return 257

            async def send_touchscreen(self, state_flags, x, y, service_id=257):
                rec.hid_taps.append((state_flags, x, y, service_id))

        mk_mod("pymobiledevice3.remote.core_device.device_info").DeviceInfoService = FakeDeviceInfoService
        mk_mod("pymobiledevice3.lockdown").create_using_usbmux = lambda serial, autopair=None: FakeLockdown()
        mk_mod("pymobiledevice3.services")
        mk_mod("pymobiledevice3.services.accessibilityaudit").AccessibilityAudit = FakeAccessibilityAudit
        mk_mod("pymobiledevice3.remote.core_device.screen_capture_service").ScreenCaptureService = FakeScreenCaptureService
        hid_mod = mk_mod("pymobiledevice3.remote.core_device.hid_service")
        hid_mod.UniversalHIDServiceService = FakeUniversalHid
        hid_mod.TOUCHSCREEN_STATE_CONTACT = 194
        hid_mod.TOUCHSCREEN_STATE_RELEASE = 2
        return rec

    async def test_pios273_explicit_locked_still_blocks_with_409_device_locked(self):
        adapter = self._make_adapter()

        async def lockstate_fn():
            return {"deviceLocked": True}

        async def lockdown_fn(key):
            return None

        async def ax_fn():
            yield types.SimpleNamespace(caption="Safari", platform_identifier="icon.safari")

        self._install_pios273_fakes(
            lockstate_fn=lockstate_fn,
            lockdown_get_value_fn=lockdown_fn,
            ax_elements_fn=ax_fn,
        )
        mgr = self.mod.DeviceBridgeManager(transport_adapter=adapter)
        fg = await adapter.foreground_state(UDID)
        self.assertTrue(fg["locked"])
        with self.assertRaises(self.mod.BridgeError) as ctx:
            await mgr.send_input(UDID, {"type": "tap", "x": 0.5, "y": 0.5})
        self.assertEqual(ctx.exception.status, 409)
        self.assertEqual(ctx.exception.code, "device_locked")

    async def test_pios273_lockscreen_ax_bundle_and_marker_block_even_when_lockstate_unavailable(self):
        adapter = self._make_adapter()

        class CoreDeviceError(Exception):
            pass

        class MissingValueError(Exception):
            pass

        async def lockstate_fn():
            raise CoreDeviceError(
                'CoreDevice.ActionError code 2: Action "com.apple.coredevice.feature.getlockstate" is not implemented.'
            )

        async def lockdown_fn(key):
            raise MissingValueError("No such value.")

        cases = [
            [types.SimpleNamespace(bundle_id="com.apple.springboard.lockscreen", caption="Time")],
            [types.SimpleNamespace(bundle_id="com.apple.springboard.cover-sheet", caption="Camera")],
            [types.SimpleNamespace(caption="Swipe up to open", platform_identifier="cs_cover_sheet")],
            [types.SimpleNamespace(caption="Enter Passcode", platform_identifier="passcode-entry")],
        ]
        current = {"items": cases[0]}

        async def ax_fn():
            for elem in current["items"]:
                yield elem

        self._install_pios273_fakes(
            lockstate_fn=lockstate_fn,
            lockdown_get_value_fn=lockdown_fn,
            ax_elements_fn=ax_fn,
        )
        mgr = self.mod.DeviceBridgeManager(transport_adapter=adapter)

        for items in cases:
            current["items"] = items
            fg = await adapter.foreground_state(UDID)
            self.assertTrue(fg["locked"], f"expected locked=True for {items}")
            with self.assertRaises(self.mod.BridgeError) as ctx:
                await mgr.send_input(UDID, {"type": "tap", "x": 0.5, "y": 0.5})
            self.assertEqual(ctx.exception.status, 409)
            self.assertEqual(ctx.exception.code, "device_locked")

    async def test_pios273_ios27_unimplemented_lockstate_and_missing_lockdown_allows_unlocked_ax_and_act(self):
        adapter = self._make_adapter()

        class CoreDeviceError(Exception):
            pass

        class MissingValueError(Exception):
            pass

        async def lockstate_fn():
            raise CoreDeviceError(
                "CoreDevice.ActionError code 2: Action 'com.apple.coredevice.feature.getlockstate' is not implemented."
            )

        async def lockdown_fn(key):
            raise MissingValueError("No such value.")

        current = {
            "items": [
                types.SimpleNamespace(caption="Settings", platform_identifier="home.icon.settings"),
                types.SimpleNamespace(caption="Safari", platform_identifier="home.icon.safari"),
            ]
        }

        async def ax_fn():
            for elem in current["items"]:
                yield elem

        rec = self._install_pios273_fakes(
            lockstate_fn=lockstate_fn,
            lockdown_get_value_fn=lockdown_fn,
            ax_elements_fn=ax_fn,
        )
        mgr = self.mod.DeviceBridgeManager(transport_adapter=adapter)

        # 1. Unlocked iOS 27.3 Home Screen: get_lockstate unimplemented + Lockdown keys missing -> AX fallback unlocks /act.
        fg = await adapter.foreground_state(UDID)
        self.assertFalse(fg["locked"], fg)
        self.assertEqual(fg.get("lockStateSource"), "ax_fallback")
        self.assertTrue(fg.get("lockStateUnavailable"))
        # Both LockState and DeviceIsLocked must have been attempted despite MissingValueError on LockState.
        self.assertEqual(rec.lockdown_keys, ["LockState", "DeviceIsLocked"])
        await mgr.send_input(UDID, {"type": "tap", "x": 0.5, "y": 0.5})
        self.assertGreaterEqual(len(rec.hid_taps), 2)

        # 2. Empty AX list with unavailable lockstate must stay fail-closed (e.g. asleep/blank screen).
        current["items"] = []
        fg_empty = await adapter.foreground_state(UDID)
        self.assertTrue(fg_empty["locked"], fg_empty)
        with self.assertRaises(self.mod.BridgeError) as ctx_empty:
            await mgr.send_input(UDID, {"type": "tap", "x": 0.5, "y": 0.5})
        self.assertEqual(ctx_empty.exception.status, 409)
        self.assertEqual(ctx_empty.exception.code, "device_locked")

        # 3. Incoming call guard remains active even under AX fallback.
        current["items"] = [
            types.SimpleNamespace(bundle_id="com.apple.InCallService", caption="Incoming call")
        ]
        with self.assertRaises(self.mod.BridgeError) as ctx_call:
            await mgr.send_input(UDID, {"type": "tap", "x": 0.5, "y": 0.5})
        self.assertEqual(ctx_call.exception.status, 409)
        self.assertEqual(ctx_call.exception.code, "incoming_call_active")
        # The authenticated person (operator input) may answer or decline the call.
        await mgr.send_input(UDID, {"type": "tap", "x": 0.5, "y": 0.5}, operator_input=True)

        # 4. Opt-in block_sensitive_apps guard remains active under AX fallback.
        current["items"] = [
            types.SimpleNamespace(bundle_id="com.vivarepublica.cash", caption="Toss")
        ]
        with self.assertRaises(self.mod.BridgeError) as ctx_blocked:
            await mgr.send_input(UDID, {"type": "tap", "x": 0.5, "y": 0.5}, block_sensitive_apps=True)
        self.assertEqual(ctx_blocked.exception.status, 403)
        self.assertEqual(ctx_blocked.exception.code, "blocked_bundle")
        # The host never asks to block sensitive apps for the person's own input.
        await mgr.send_input(
            UDID, {"type": "tap", "x": 0.5, "y": 0.5}, block_sensitive_apps=False, operator_input=True
        )

    async def test_pios273_unexpected_lockstate_error_remains_fail_closed(self):
        adapter = self._make_adapter()

        async def lockstate_fn():
            raise RuntimeError("unexpected lockstate failure")

        async def lockdown_fn(key):
            raise RuntimeError("unexpected lockdown failure")

        async def ax_fn():
            yield types.SimpleNamespace(caption="Safari", platform_identifier="home.icon.safari")

        self._install_pios273_fakes(
            lockstate_fn=lockstate_fn,
            lockdown_get_value_fn=lockdown_fn,
            ax_elements_fn=ax_fn,
        )
        mgr = self.mod.DeviceBridgeManager(transport_adapter=adapter)
        fg = await adapter.foreground_state(UDID)
        self.assertTrue(fg["locked"], fg)
        with self.assertRaises(self.mod.BridgeError) as ctx:
            await mgr.send_input(UDID, {"type": "tap", "x": 0.5, "y": 0.5})
        self.assertEqual(ctx.exception.status, 409)
        self.assertEqual(ctx.exception.code, "device_locked")

    async def test_ax_include_frames_reuses_screen_capture_and_enforces_bounded_budget_and_item_timeout(self):
        adapter = self._make_adapter()
        adapter.AX_TOTAL_BUDGET_SECS = 0.35
        adapter.AX_VISUAL_BUDGET_SECS = 0.12
        adapter.AX_VISUAL_BUDGET_ITEMS = 4
        adapter.AX_ITEM_TIMEOUT_SECS = 0.12

        async def lockstate_fn():
            return {"deviceLocked": False}

        async def lockdown_fn(key):
            return None

        async def slow_capture(call_num):
            await asyncio.sleep(0.03)
            return {"image": b"\x89PNG\r\n\x1a\n" + bytes([call_num & 0xFF])}

        mode = {"stall": False}

        async def ax_fn():
            for i in range(18):
                if mode["stall"] and i == 3:
                    await asyncio.sleep(5.0)
                yield types.SimpleNamespace(caption=f"App {i}", platform_identifier=f"icon.{i}")

        rec = self._install_pios273_fakes(
            lockstate_fn=lockstate_fn,
            lockdown_get_value_fn=lockdown_fn,
            ax_elements_fn=ax_fn,
            capture_fn=slow_capture,
        )

        # Part A: 18 elements with native_bbox=None and ax_include_frames=True must reuse ONE
        # ScreenCaptureService, cap visual highlight captures to budget, and return all 18 fast.
        t0 = asyncio.get_running_loop().time()
        elems = await asyncio.wait_for(adapter.ax_elements(UDID, ax_include_frames=True), timeout=1.5)
        elapsed_a = asyncio.get_running_loop().time() - t0
        self.assertEqual(len(elems), 18)
        self.assertEqual(
            rec.screen_capture_inits,
            1,
            f"expected persistent ScreenCaptureService reuse (1 init), got {rec.screen_capture_inits}",
        )
        # 1 before_png + at most AX_VISUAL_BUDGET_ITEMS (4) after_pngs
        self.assertLessEqual(rec.screen_capture_calls, 1 + 4)
        self.assertLess(elapsed_a, 0.8)
        self.assertEqual(rec.show_visuals, [True, False])

        # Part B: Stalled AccessibilityAudit.iter_elements() must break on item timeout without hanging.
        mode["stall"] = True
        t1 = asyncio.get_running_loop().time()
        partial = await asyncio.wait_for(adapter.ax_elements(UDID, ax_include_frames=False), timeout=1.5)
        elapsed_b = asyncio.get_running_loop().time() - t1
        self.assertEqual(len(partial), 3)
        self.assertLess(elapsed_b, 0.8)

        # Closing tunnel cleanly exits the cached ScreenCaptureService.
        await adapter.close_tunnel(UDID)
        self.assertEqual(rec.screen_capture_exits, 1)

    async def test_pios273_settings_passcode_label_not_false_locked_and_observe_reuses_before_png(self):
        adapter = self._make_adapter()
        adapter.AX_TOTAL_BUDGET_SECS = 0.5
        adapter.AX_VISUAL_BUDGET_SECS = 0.25
        adapter.AX_VISUAL_BUDGET_ITEMS = 3
        adapter.AX_ITEM_TIMEOUT_SECS = 0.2

        class CoreDeviceError(Exception):
            pass

        class MissingValueError(Exception):
            pass

        async def lockstate_fn():
            raise CoreDeviceError(
                "CoreDevice.ActionError code 2: Action 'com.apple.coredevice.feature.getlockstate' is not implemented."
            )

        async def lockdown_fn(key):
            raise MissingValueError("No such value.")

        async def ax_fn():
            yield types.SimpleNamespace(
                bundle_id="com.apple.Preferences",
                caption="Face ID & Passcode",
                platform_identifier="settings.row.faceid_passcode",
            )
            yield types.SimpleNamespace(
                bundle_id="com.apple.Preferences",
                caption="Auto-Lock",
                platform_identifier="settings.row.autolock",
            )

        rec = self._install_pios273_fakes(
            lockstate_fn=lockstate_fn,
            lockdown_get_value_fn=lockdown_fn,
            ax_elements_fn=ax_fn,
        )
        mgr = self.mod.DeviceBridgeManager(transport_adapter=adapter)
        obs = await asyncio.wait_for(
            mgr.observe(UDID, {"includeOcr": False, "includeAx": True, "axIncludeFrames": True}),
            timeout=1.5,
        )
        self.assertFalse(obs["locked"], "Settings 'Face ID & Passcode' row must not falsely lock")
        self.assertEqual(obs["foregroundBundleId"], "com.apple.Preferences")
        self.assertEqual(len(obs["elements"]), 2)
        # observe() captured 1 baseline PNG and passed it as before_png to ax_elements(),
        # so total captures = 1 baseline + 2 highlight frames = 3 (not 4), all over 1 ScreenCaptureService.
        self.assertEqual(rec.screen_capture_inits, 1)
        self.assertEqual(rec.screen_capture_calls, 3)

    async def test_cancelled_screenshot_drops_cached_screen_capture_service_cleanly(self):
        adapter = self._make_adapter()
        adapter.AX_VISUAL_SHOT_TIMEOUT_SECS = 0.05
        adapter.AX_VISUAL_BUDGET_SECS = 0.25
        adapter.AX_TOTAL_BUDGET_SECS = 0.5
        adapter.AX_VISUAL_BUDGET_ITEMS = 2

        minimal_png = (
            b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR\x00\x00\x00\x01\x00\x00\x00\x01"
            b"\x08\x02\x00\x00\x00\x90wS\xde\x00\x00\x00\x0cIDATx\x9cc`\x00\x00"
            b"\x00\x02\x00\x01H\xaf\xa4q\x00\x00\x00\x00IEND\xaeB`\x82"
        )

        async def lockstate_fn():
            return {"deviceLocked": False}

        async def lockdown_fn(key):
            return None

        async def ax_fn():
            yield types.SimpleNamespace(caption="Button 1", platform_identifier="btn.1")

        async def stalling_second_capture(call_num):
            if call_num == 2:
                await asyncio.sleep(5.0)
            return {"image": minimal_png}

        rec = self._install_pios273_fakes(
            lockstate_fn=lockstate_fn,
            lockdown_get_value_fn=lockdown_fn,
            ax_elements_fn=ax_fn,
            capture_fn=stalling_second_capture,
        )

        # Call 1 succeeds and caches ScreenCaptureService; call 2 times out via wait_for -> CancelledError
        # must evict the cached service so call 3 opens a clean new service.
        elems = await asyncio.wait_for(adapter.ax_elements(UDID, ax_include_frames=True), timeout=1.5)
        self.assertEqual(len(elems), 1)
        self.assertEqual(rec.screen_capture_inits, 1)
        self.assertEqual(rec.screen_capture_exits, 1)
        self.assertNotIn(UDID, adapter._screen_capture_svcs)

        png = await adapter.screenshot_png(UDID)
        self.assertEqual(png, minimal_png)
        self.assertEqual(rec.screen_capture_inits, 2)

    async def test_rea_rtp_24khz_clock_and_32bit_wraparound(self):
        """CON-H2-01: Apple displayservice RTP clock is 24,000 Hz (not 90,000 Hz) with 32-bit wrap."""
        adapter = self._make_adapter()
        vps = bytes([32 << 1, 1, 0xAA, 0xBB])
        sps = bytes([33 << 1, 1]) + bytes(range(1, 16))
        pps = bytes([34 << 1, 1, 0xCC, 0xDD])
        idr = bytes([19 << 1, 1, 0x11, 0x22, 0x33])
        trail = bytes([1 << 1, 1, 0x44, 0x55])

        async def wrapped_rtp():
            # 400 ticks at 24 kHz = 16,666 us (60 fps). Wrap across u32::MAX!
            yield make_rtp_packet(1, 0xFFFF_FF00, 77, vps, marker=False)
            yield make_rtp_packet(2, 0xFFFF_FF00, 77, sps, marker=False)
            yield make_rtp_packet(3, 0xFFFF_FF00, 77, pps, marker=False)
            yield make_rtp_packet(4, 0xFFFF_FF00, 77, idr, marker=True)
            yield make_rtp_packet(5, 0x0000_0090, 77, trail, marker=True)

        frames = [f async for f in adapter.iter_stream_frames(UDID, stream_fmt="annexb", rtp_source=wrapped_rtp())]
        self.assertEqual(len(frames), 2)
        ts0 = struct.unpack("!Q", frames[0][8:16])[0]
        ts1 = struct.unpack("!Q", frames[1][8:16])[0]
        self.assertGreater(ts1, ts0, "wrapped 32-bit RTP timestamp must remain monotonic")
        self.assertEqual(ts1 - ts0, 16_666)

    async def test_rea_ap_trailer_strip_and_irap_22_23_and_hvcc_sps_fields(self):
        """CON-H2-03/05/06: Strip 14B trailer on AP(48), treat NAL 22/23 as IRAP, parse SPS chroma/bit-depth."""
        trailer = self.mod.DISPLAYSERVICE_NAL_TRAILER
        vps = bytes([32 << 1, 1, 0xAA, 0xBB])
        # Real-ish 4:2:0 10-bit HEVC SPS:
        # rbsp[0] = 0b0000_0010 -> max_sub_layers_minus1 = 1, temporal_id_nested = 0
        # ptl (12 bytes): profile_idc=2 (Main 10), compat, constraints, level=120
        # sub_layer_flags (1 sublayer => 2 bits = 00) + reserved 12 bits = 0
        # sps_seq_parameter_set_id = ue(0)='1', chroma_format_idc = ue(1)='010',
        # pic_width_in_luma_samples = ue(0)='1', pic_height_in_luma_samples = ue(0)='1',
        # conformance_window_flag = 0, bit_depth_luma_minus8 = ue(2)='011', bit_depth_chroma_minus8 = ue(2)='011'
        # Bitstream after ptl (12B):
        # 00 (2b sublayer) + 14b reserved (7*2b) = 0x00, 0x00
        # + 1 (sps_id=0) + 010 (chroma=1) + 1 (w) + 1 (h) + 0 (conf=0) + 011 (luma=2) + 011 (chroma=2)
        # = 10101100 11011000 -> 0xAC, 0xD8
        sps = bytes([33 << 1, 1, 0x02, 0x02, 0x60, 0x00, 0x00, 0x00, 0x90, 0x00, 0x00, 0x00, 0x00, 0x00, 120, 0x00, 0x00, 0xAC, 0xD8])
        pps = bytes([34 << 1, 1, 0xCC, 0xDD])
        irap22 = bytes([22 << 1, 1, 0x55, 0x66])

        # Pack [vps+trailer, pps+trailer] into AP(48)
        m1 = vps + trailer
        m2 = pps + trailer
        ap = bytes([48 << 1, 1]) + struct.pack("!H", len(m1)) + m1 + struct.pack("!H", len(m2)) + m2
        dep = self.mod.HevcRtpDepacketizer()
        au = dep.feed(make_rtp_packet(1, 24000, 7, ap, marker=True))
        self.assertIsNotNone(au)
        self.assertEqual(au[1], [vps, pps])

        # NAL 22 must be recognized as keyframe in annexb & hvcc
        out, is_key, _, _ = self.mod.annexb_nals([irap22])
        self.assertTrue(is_key)
        self.assertIn(irap22, out)

        # annexb_nals must NOT duplicate param sets already in nals
        dedup_out, is_key2, has_ps, _ = self.mod.annexb_nals(
            [vps, sps, pps, irap22],
            parameter_sets={32: vps, 33: sps, 34: pps},
            emitted_irap_ts=None,
            timestamp=24000,
        )
        self.assertTrue(is_key2)
        self.assertTrue(has_ps)
        self.assertEqual(dedup_out.count(b"\x00\x00\x00\x01"), 4)

        # build_hvcc_config must encode 4:2:0 (0xfd), 10-bit (0xfa, 0xfa), byte 21 = 0x13
        hvcc = self.mod.build_hvcc_config(vps, sps, pps)
        self.assertEqual(hvcc[16], 0xFD)
        self.assertEqual(hvcc[17], 0xFA)
        self.assertEqual(hvcc[18], 0xFA)
        self.assertEqual(hvcc[21], 0x13)

    async def test_rea_9022_does_not_kill_foreign_stream_and_send_input_propagates_9022(self):
        """P0-1/P1-2: 9022 on start_video_stream must NOT call stop_media_stream(stop_all=True); touch 9022 -> 409."""
        adapter = self._make_adapter()

        async def busy_start(self_svc, *args, **kwargs):
            raise RuntimeError("CoreDevice error 9022: media sensor in use")

        sys.modules["pymobiledevice3.remote.core_device.display_service"].DisplayService.start_video_stream = busy_start
        with self.assertRaises(self.mod.BridgeError) as ctx:
            async for _ in adapter.iter_stream_frames(UDID, stream_fmt="hvcc"):
                pass
        self.assertEqual(ctx.exception.status, 409)
        self.assertEqual(ctx.exception.code, "sensor_conflict_9022")
        stop_calls = [e for e in self.harness.events if e[0] in ("display_stop", "display_stop_all")]
        self.assertEqual(stop_calls, [], f"9022 start failure must NOT stop foreign streams: {stop_calls}")

        # Port number 59022 must NOT false-positive as 9022
        self.assertFalse(adapter._is_9022_error(OSError("Connection refused to 127.0.0.1:59022")))
        # Nested __cause__ with mediaStreamSensorInUse MUST match
        outer = RuntimeError("stream failed")
        outer.__cause__ = RuntimeError("CoreDeviceError.mediaStreamSensorInUse")
        self.assertTrue(adapter._is_9022_error(outer))

    async def test_rea_hvcc_reemits_on_param_change_and_caches_idr_for_reconnect(self):
        """P0-4: Param-set change re-emits hvcC + invalidates stale IDR; reconnect replays cached IDR immediately."""
        adapter = self._make_adapter()
        vps = bytes([32 << 1, 1, 0xAA, 0xBB])
        sps1 = bytes([33 << 1, 1]) + bytes(range(1, 16))
        sps2 = bytes([33 << 1, 1]) + bytes(range(2, 17))
        pps = bytes([34 << 1, 1, 0xCC, 0xDD])
        idr1 = bytes([19 << 1, 1, 0x11, 0x22])
        idr2 = bytes([19 << 1, 1, 0x33, 0x44])

        async def rotating_rtp():
            yield make_rtp_packet(1, 24000, 77, vps, marker=False)
            yield make_rtp_packet(2, 24000, 77, sps1, marker=False)
            yield make_rtp_packet(3, 24000, 77, pps, marker=False)
            yield make_rtp_packet(4, 24000, 77, idr1, marker=True)
            yield make_rtp_packet(5, 48000, 77, sps2, marker=False)
            yield make_rtp_packet(6, 48000, 77, idr2, marker=True)

        frames = [f async for f in adapter.iter_stream_frames(UDID, stream_fmt="hvcc", rtp_source=rotating_rtp())]
        self.assertEqual(len(frames), 2)
        self.assertEqual(frames[0][5] & 0x0B, 0x0B)
        # Second frame has updated SPS -> MUST set HAS_PARAM_SETS (0x02) and carry new hvcC!
        self.assertEqual(frames[1][5] & 0x0B, 0x0B)
        self.assertIn(sps2, frames[1][16:])

    async def test_rea_reorder_and_pli_cooldown_no_false_discontinuity(self):
        """P1-1: Out-of-order FU packets reassemble cleanly; PLI cooldown does not taint clean IDR/deltas."""
        adapter = self._make_adapter()
        vps = bytes([32 << 1, 1, 0xAA, 0xBB])
        sps = bytes([33 << 1, 1]) + bytes(range(1, 16))
        pps = bytes([34 << 1, 1, 0xCC, 0xDD])
        # 3-part FU for IDR (type 19)
        fu1 = bytes([49 << 1, 1, 0x80 | 19, 0xAA])
        fu2 = bytes([49 << 1, 1, 19, 0xBB])
        fu3 = bytes([49 << 1, 1, 0x40 | 19, 0xCC])

        async def reordered_rtp():
            yield make_rtp_packet(1, 24000, 77, vps, marker=False)
            yield make_rtp_packet(2, 24000, 77, sps, marker=False)
            yield make_rtp_packet(3, 24000, 77, pps, marker=False)
            # Out-of-order FU: seq 4, 6, 5!
            yield make_rtp_packet(4, 24000, 77, fu1, marker=False)
            yield make_rtp_packet(6, 24000, 77, fu3, marker=True)
            yield make_rtp_packet(5, 24000, 77, fu2, marker=False)

        frames = [f async for f in adapter.iter_stream_frames(UDID, stream_fmt="annexb", rtp_source=reordered_rtp())]
        self.assertEqual(len(frames), 1)
        self.assertEqual(frames[0][5] & 0x04, 0x00, "reordered packets within window must not trigger discontinuity")
        self.assertIn(bytes([19 << 1, 1, 0xAA, 0xBB, 0xCC]), frames[0][16:])

    async def test_rea_cached_idr_instant_reconnect_and_selective_stop(self):
        """P0-1/P0-4: Viewer disconnect uses stop_all=False; reconnect gets instant cached IDR before new RTP."""
        adapter = self._make_adapter()
        vps = bytes([32 << 1, 1, 0xAA, 0xBB])
        sps = bytes([33 << 1, 1]) + bytes(range(1, 16))
        pps = bytes([34 << 1, 1, 0xCC, 0xDD])
        idr = bytes([19 << 1, 1, 0x11, 0x22, 0x33])

        gen1 = adapter.iter_stream_frames(UDID, stream_fmt="annexb")
        # Drain initial non-key frame from FakeUdpTransport
        f0 = await asyncio.wait_for(gen1.__anext__(), timeout=2.0)
        self.assertTrue(f0.startswith(b"GHEV"))
        # Feed full VPS+SPS+PPS+IDR on live transport
        t1 = self.harness.created_transports[0]
        t1.queue.put_nowait(make_rtp_packet(2, 24000, 111, vps, marker=False))
        t1.queue.put_nowait(make_rtp_packet(3, 24000, 111, sps, marker=False))
        t1.queue.put_nowait(make_rtp_packet(4, 24000, 111, pps, marker=False))
        t1.queue.put_nowait(make_rtp_packet(5, 24000, 111, idr, marker=True))
        f_idr = await asyncio.wait_for(gen1.__anext__(), timeout=2.0)
        self.assertEqual(f_idr[5] & 0x03, 0x03)

        # Viewer 2 preempts Viewer 1 (handoff within 5s TTL): drive gen1 concurrently (as BridgeServer does)
        # so it observes stop_event, stops DisplayService with stop_all=False, and hands off cached IDR to gen2.
        drain_gen1 = asyncio.create_task(gen1.__anext__())
        gen2 = adapter.iter_stream_frames(UDID, stream_fmt="annexb")
        f_instant = await asyncio.wait_for(gen2.__anext__(), timeout=2.0)
        self.assertEqual(f_instant[5] & 0x03, 0x03, "handoff must immediately replay cached IDR with param sets")
        self.assertIn(idr, f_instant[16:])
        with contextlib.suppress(StopAsyncIteration):
            await asyncio.wait_for(drain_gen1, timeout=1.5)
        await asyncio.wait_for(gen1.aclose(), timeout=1.5)
        await asyncio.wait_for(gen2.aclose(), timeout=1.5)

        # Routine viewer disconnect must use stop_all=False (selective stop, not global stop_all=True).
        stop_events = [e for e in self.harness.events if e[0] == "display_stop"]
        self.assertTrue(stop_events)
        self.assertEqual(stop_events[-1][2], False)

        # send_input touch_session raising 9022 must map to HTTP 409 sensor_conflict_9022 (not 502).
        hid_mod = types.ModuleType("pymobiledevice3.remote.core_device.hid_service")
        hid_mod.__spec__ = importlib.util.spec_from_loader(hid_mod.__name__, loader=None)

        @contextlib.asynccontextmanager
        async def busy_touch_session(_rsd):
            raise RuntimeError("CoreDevice error 9022: media sensor in use")
            yield  # pragma: no cover

        class _FakeUhid:
            async def send_touchscreen(self, *args, **kwargs):
                pass

        hid_mod.UniversalHIDServiceService = _FakeUhid
        hid_mod.touch_session = busy_touch_session
        sys.modules["pymobiledevice3.remote.core_device.hid_service"] = hid_mod
        with self.assertRaises(self.mod.BridgeError) as ctx:
            await adapter.send_input(UDID, {"type": "tap", "x": 0.5, "y": 0.5})
        self.assertEqual(ctx.exception.status, 409)
        self.assertEqual(ctx.exception.code, "sensor_conflict_9022")

    async def test_p1_3_keyframe_cache_ttl_disconnect_locked_and_delta_block(self):
        """P1-3: Normal disconnect, TTL expiry, and locked state evict cache; post-replay non-IRAP deltas are blocked."""
        adapter = self._make_adapter()
        now = [100.0]
        adapter._clock = lambda: now[0]

        vps = bytes([32 << 1, 1, 0xAA, 0xBB])
        sps = bytes([33 << 1, 1]) + bytes(range(1, 16))
        pps = bytes([34 << 1, 1, 0xCC, 0xDD])
        idr = bytes([19 << 1, 1, 0x11, 0x22, 0x33])
        delta = bytes([1 << 1, 1, 0x44, 0x55])

        # 1. Normal viewer disconnect must evict _cached_keyframes (no stale frame leak to later viewer).
        gen1 = adapter.iter_stream_frames(UDID, stream_fmt="annexb")
        await asyncio.wait_for(gen1.__anext__(), timeout=2.0)
        t1 = self.harness.created_transports[0]
        t1.queue.put_nowait(make_rtp_packet(2, 24000, 111, vps, marker=False))
        t1.queue.put_nowait(make_rtp_packet(3, 24000, 111, sps, marker=False))
        t1.queue.put_nowait(make_rtp_packet(4, 24000, 111, pps, marker=False))
        t1.queue.put_nowait(make_rtp_packet(5, 24000, 111, idr, marker=True))
        await asyncio.wait_for(gen1.__anext__(), timeout=2.0)
        self.assertIn(UDID, adapter._cached_keyframes)
        await asyncio.wait_for(gen1.aclose(), timeout=1.5)
        self.assertNotIn(UDID, adapter._cached_keyframes, "normal disconnect must discard cached keyframe")

        # 2. Preemption within TTL replays cached IDR, blocks cross-session non-IRAP deltas,
        #    and marks the first live IRAP with DISCONTINUITY without polluting emitted_irap_ts.
        gen2 = adapter.iter_stream_frames(UDID, stream_fmt="annexb")
        await asyncio.wait_for(gen2.__anext__(), timeout=2.0)
        t2 = self.harness.created_transports[1]
        t2.queue.put_nowait(make_rtp_packet(2, 24000, 111, vps, marker=False))
        t2.queue.put_nowait(make_rtp_packet(3, 24000, 111, sps, marker=False))
        t2.queue.put_nowait(make_rtp_packet(4, 24000, 111, pps, marker=False))
        t2.queue.put_nowait(make_rtp_packet(5, 24000, 111, idr, marker=True))
        await asyncio.wait_for(gen2.__anext__(), timeout=2.0)

        # Viewer 3 preempts Viewer 2 while Viewer 2 is driven concurrently (as BridgeServer does):
        drain_gen2 = asyncio.create_task(gen2.__anext__())
        gen3 = adapter.iter_stream_frames(UDID, stream_fmt="annexb")
        f_replayed = await asyncio.wait_for(gen3.__anext__(), timeout=2.0)
        self.assertEqual(f_replayed[5] & 0x03, 0x03)
        with contextlib.suppress(StopAsyncIteration):
            await asyncio.wait_for(drain_gen2, timeout=1.5)
        # Transport 3 already has default non-IRAP delta (seq=1) queued — must be BLOCKED until live IRAP!
        t3 = self.harness.created_transports[2]
        t3.queue.put_nowait(make_rtp_packet(2, 24400, 111, delta, marker=True))
        idr_live = bytes([19 << 1, 1, 0x77, 0x88, 0x99])
        t3.queue.put_nowait(make_rtp_packet(3, 24800, 111, idr_live, marker=True))
        f_live = await asyncio.wait_for(gen3.__anext__(), timeout=2.0)
        self.assertIn(idr_live, f_live[16:], "non-IRAP delta after cached IDR replay must be blocked")
        self.assertEqual(f_live[5] & 0x04, 0x04, "first live frame after cached replay must carry DISCONTINUITY")
        await asyncio.wait_for(gen3.aclose(), timeout=1.5)
        await asyncio.wait_for(gen2.aclose(), timeout=1.5)

        # 3. TTL expiry (> 5s) must NOT replay cached keyframe.
        adapter._store_cached_keyframe(UDID, {32: vps, 33: sps, 34: pps}, [idr], 1000, 1)
        now[0] += 6.0
        self.assertIsNone(adapter._get_cached_keyframe(UDID))

        # 4. Locked device must NOT replay cached keyframe and must evict it.
        adapter._store_cached_keyframe(UDID, {32: vps, 33: sps, 34: pps}, [idr], 1000, 1)
        adapter._set_device_locked(UDID, True)
        self.assertIsNone(adapter._get_cached_keyframe(UDID))
        self.assertNotIn(UDID, adapter._cached_keyframes)

    async def test_p1_4_reorder_deadline_flush_ssrc_change_and_p2_9022_colon_code(self):
        """P1-4 & P2: Reorder flushes single loss within 40ms, handles SSRC change >= 0x8000, matches code:9022."""
        adapter = self._make_adapter()
        # P2: ErrorCode:9022 / code:9022 must match 9022 (not be rejected as a port), while 127.0.0.1:9022 / :59022 must NOT.
        self.assertTrue(adapter._is_9022_error(RuntimeError("XPC ErrorCode:9022")))
        self.assertTrue(adapter._is_9022_error(RuntimeError("code:9022 sensor busy")))
        self.assertFalse(adapter._is_9022_error(OSError("connect 127.0.0.1:9022 failed")))
        self.assertFalse(adapter._is_9022_error(OSError("connect 127.0.0.1:59022 failed")))

        now = [10.0]
        rb = self.mod.RtpReorderBuffer(max_delay_secs=0.035, clock=lambda: now[0])
        self.assertEqual(len(rb.push(make_rtp_packet(1, 24000, 111))), 1)
        # Drop seq 2; push seq 3 at t=10.000
        self.assertEqual(rb.push(make_rtp_packet(3, 24400, 111)), [])
        # Advance 40ms and push seq 4 -> must flush [seq 3, seq 4] immediately without waiting 129 packets!
        now[0] += 0.040
        flushed = rb.push(make_rtp_packet(4, 24800, 111))
        self.assertEqual([struct.unpack_from("!H", p, 2)[0] for p in flushed], [3, 4])

        # SSRC change with seq >= 0x8000 jump -> 0 packets dropped!
        out_ssrc = rb.push(make_rtp_packet(0x9000, 1000, 222))
        self.assertEqual(len(out_ssrc), 1)
        self.assertEqual(struct.unpack_from("!H", out_ssrc[0], 2)[0], 0x9000)
        out_next = rb.push(make_rtp_packet(0x9001, 1400, 222))
        self.assertEqual(len(out_next), 1)


if __name__ == "__main__":
    unittest.main()

"""Pairing records and tailnet addresses in bridge_script.py (P0-04).

The fakes follow the pinned library where it matters: every refusal of our key looks the same to a
caller, a record is written in place, and an early end of TLS makes lockdown forget its record.
"""
import asyncio
import importlib.util
import os
import pathlib
import plistlib
import sys
import tempfile
import types
import unittest

SCRIPT_PATH = os.path.join(os.path.dirname(os.path.abspath(__file__)), "bridge_script.py")
UDID = "00008140-001A2B3C4D5E6F7A"
OTHER = "00008140-00FFFFFFFFFFFFFF"
TAILNET = "100.70.1.2"
OLD, NEW = b"o" * 32, b"n" * 32


def load_bridge_module():
    spec = importlib.util.spec_from_file_location("bridge_script_pairing_test", SCRIPT_PATH)
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


mod = load_bridge_module()


class InvalidHostIDError(Exception):
    pass


class InvalidConnectionError(Exception):
    pass


class RemotePairingCompletedError(Exception):
    pass


class Phone:
    """What the phone knows and how it answers next."""

    def __init__(self, folder):
        self.record = pathlib.Path(folder) / f"remote_{UDID}.plist"
        self.known = {OLD}
        self.answers = []  # per key check: "error:<code>", "first:<code>", "eof", "hang"
        self.pair_end = None  # "before", "after" or "hang": how pairing breaks off
        self.lockdown = "paired"  # "none", "unknown_host", "early_end", "busy", "eof"
        self.trusted = []
        self.pairings = 0
        self.port = 49210
        self.answering = UDID
        self.open_tunnels = []

    def write(self, key):
        self.record.write_bytes(plistlib.dumps({"private_key": key}))


class PairingService:
    phone = None

    def __init__(self, udid):
        self.udid = udid
        self.ed25519_private_key = b"0" * 32

    @classmethod
    async def create(cls, lockdown):
        return cls(lockdown.udid)

    @property
    def pair_record_path(self):
        return self.phone.record

    def save_pair_record(self):
        self.pair_record_path.write_bytes(plistlib.dumps({
            "private_key": self.ed25519_private_key, "remote_unlock_host_key": self.remote_unlock_host_key}))

    async def _send_receive_pairing_data(self, data):
        if data["startNewSession"]:
            answer = self.answer = self.phone.answers.pop(0) if self.phone.answers else "check"
            if answer == "eof":
                raise ConnectionError("connection terminated")
            if answer == "hang":
                await asyncio.sleep(3600)
            if answer.startswith("first:"):
                return bytes([6, 1, 2, 7, 1, int(answer[6:])])
            return bytes([6, 1, 2, 3, 1, 9])
        if self.answer.startswith("error:"):
            return bytes([6, 1, 4, 7, 1, int(self.answer[6:])])
        if data["key"] not in self.phone.known:
            return bytes([6, 1, 4, 7, 1, 2])
        return bytes([6, 1, 4])

    async def connect(self, autopair=True):
        path = self.pair_record_path
        key = plistlib.loads(path.read_bytes())["private_key"] if path.exists() else bytes(32)
        ok = True
        for new in (True, False):
            reply = await self._send_receive_pairing_data(
                {"kind": "verifyManualPairing", "startNewSession": new, "key": key})
            if len(reply) > 3 and reply[3] == 7:
                ok = False
                break
        if ok:
            self.client_cip = object()
        elif autopair:
            await self._save_pair_record_on_peer()
            self.remote_unlock_host_key = "unlock"
            self.save_pair_record()
            raise RemotePairingCompletedError()

    async def _save_pair_record_on_peer(self):
        self.phone.pairings += 1
        if self.phone.pair_end == "before":
            raise ConnectionError("connection terminated")
        self.ed25519_private_key = NEW
        self.phone.known = {NEW}
        if self.phone.pair_end == "after":
            raise ConnectionError("connection terminated")
        if self.phone.pair_end == "hang":
            await asyncio.sleep(3600)

    async def close(self):
        pass


class Lockdown:
    host_id, system_buid = "host", "buid"

    def __init__(self, phone, paired, record):
        self.phone, self.udid, self.paired, self.pair_record = phone, UDID, paired, record

    async def fetch_pair_record(self):
        self.pair_record = None if self.phone.lockdown == "none" else {"HostID": "host"}

    async def _request(self, name, _params):
        assert name == "StartSession"
        raise InvalidHostIDError() if self.phone.lockdown == "unknown_host" else InvalidConnectionError()

    async def set_enable_wifi_connections(self, _on):
        pass

    async def close(self):
        pass


class Rsd:
    def __init__(self, udid):
        self.udid = udid


def install(phone):
    for name in [n for n in sys.modules if n.split(".")[0] == "pymobiledevice3"]:
        del sys.modules[name]

    def module(name, **values):
        made = types.ModuleType(name)
        made.__dict__.update(values)
        sys.modules[name] = made
        return made

    async def create_using_usbmux(serial=None, autopair=True, connection_type=None, pair_timeout=None):
        assert connection_type == "USB", "pairing goes over the cable"
        if autopair:
            phone.trusted.append(serial)
            phone.lockdown = "paired"
        if phone.lockdown == "eof":
            raise ConnectionError("connection terminated")
        record = {"HostID": "host"} if phone.lockdown in ("paired", "unknown_host", "busy") else None
        return Lockdown(phone, phone.lockdown == "paired", record)

    async def connect_at(remote_identifier, hostname, port, autopair=True, connect_timeout=None):
        assert remote_identifier == UDID and autopair is False
        return types.SimpleNamespace(hostname=hostname, port=port, close=lambda: None)

    async def discover(udid=None):
        if phone.port is None:
            return []
        return [types.SimpleNamespace(hostname="192.168.1.5", port=phone.port, close=lambda: None)]

    class Tunnel:
        def __init__(self, serial=None, autopair=True, provider_factory=None):
            assert autopair is False
            self.factory = provider_factory

        async def aopen(self):
            self.service = (await self.factory()).service
            phone.open_tunnels.append((self.service.hostname, self.service.port))
            return Rsd(phone.answering)

        async def aclose(self):
            phone.open_tunnels.remove((self.service.hostname, self.service.port))

    service = type("Service", (PairingService,), {"phone": phone})
    module("pymobiledevice3")
    module("pymobiledevice3.lockdown", create_using_usbmux=create_using_usbmux)
    remote = module("pymobiledevice3.remote")
    module("pymobiledevice3.remote.remote_service_discovery", RemoteServiceDiscoveryService=Rsd)
    remote.tunnel_service = module(
        "pymobiledevice3.remote.tunnel_service",
        CoreDeviceTunnelProxy=object,
        RemotePairingLockdownService=service,
        RemotePairingCompletedError=RemotePairingCompletedError,
        create_core_device_tunnel_service_using_remotepairing=connect_at,
        get_remote_pairing_tunnel_services=discover,
    )
    module("pymobiledevice3.remote.userspace_tunnel", UserspaceRsdTunnel=Tunnel,
           TunnelProvider=lambda service: types.SimpleNamespace(service=service))


class PairingCase(unittest.IsolatedAsyncioTestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.phone = Phone(folder.name)
        self.phone.write(OLD)
        self.before = self.phone.record.read_bytes()
        install(self.phone)
        self.adapter = mod.CoreDeviceTransportAdapter()
        self.manager = mod.DeviceBridgeManager(transport_adapter=self.adapter)
        self.pending = self.phone.record.with_name(f"goat-pending-{self.phone.record.name}")

    async def fails(self, code, **kwargs):
        with self.assertRaises(mod.BridgeError) as caught:
            await self.manager.pair_wifi(UDID, **kwargs)
        self.assertEqual(caught.exception.code, code)

    def assert_kept(self):
        self.assertEqual(self.phone.record.read_bytes(), self.before)
        self.assertEqual(self.phone.pairings, 0)


class PairRecord(PairingCase):
    async def test_a_working_pairing_is_left_alone(self):
        self.assertTrue((await self.manager.pair_wifi(UDID))["paired"])
        self.assert_kept()
        self.assertEqual(self.phone.trusted, [])

    async def test_nothing_but_an_explicit_refusal_of_our_key_replaces_it(self):
        # Back off, no room, too many tries and an unnamed error, a refusal before the phone saw
        # our key, and a lost connection.
        for answer in ("error:3", "error:5", "error:6", "error:1", "first:2", "first:3", "eof"):
            with self.subTest(answer):
                self.phone.answers = [answer]
                await self.fails("upstream_error")
                self.assert_kept()
                self.assertFalse(self.pending.exists())

    async def test_a_phone_that_never_answers_keeps_the_record(self):
        self.manager.PAIR_TIMEOUT_SECS = 0.05
        self.phone.answers = ["hang"]
        await self.fails("timeout")
        self.assert_kept()

    async def test_a_refused_key_is_replaced_once_and_only_after_the_new_one_works(self):
        for code in (2, 4):
            with self.subTest(code):
                self.phone.write(OLD)
                self.phone.known, self.phone.pairings = set(), 0
                self.phone.answers = [f"error:{code}"]
                self.assertTrue((await self.manager.pair_wifi(UDID))["paired"])
                self.assertEqual(plistlib.loads(self.phone.record.read_bytes())["private_key"], NEW)
                self.assertEqual(self.phone.pairings, 1)
                self.assertEqual([f.name for f in self.phone.record.parent.iterdir()], [self.phone.record.name])
                self.assertEqual(self.phone.record.stat().st_mode & 0o777, 0o600)

    async def test_a_pairing_that_breaks_off_before_the_new_key_keeps_the_record(self):
        self.phone.known, self.phone.pair_end = set(), "before"
        await self.fails("upstream_error")
        self.assertEqual(self.phone.record.read_bytes(), self.before)
        self.assertFalse(self.pending.exists())

    async def test_a_key_the_phone_took_survives_a_lost_connection_and_is_used_next(self):
        self.manager.PAIR_TIMEOUT_SECS = 0.2
        for end, code in (("after", "upstream_error"), ("hang", "timeout")):
            with self.subTest(end):
                self.phone.write(OLD)
                self.phone.known, self.phone.pair_end, self.phone.pairings = set(), end, 0
                await self.fails(code)
                self.assertEqual(self.phone.record.read_bytes(), self.before)
                self.assertTrue(self.pending.exists())
                self.phone.pair_end = None
                await self.manager.pair_wifi(UDID)
                self.assertEqual(plistlib.loads(self.phone.record.read_bytes())["private_key"], NEW)
                self.assertEqual(self.phone.pairings, 1, "no second pairing")

    async def test_an_unchecked_new_key_waits_and_a_refused_one_goes(self):
        self.phone.known = set()
        self.phone.answers = ["check", "check", "eof"]
        await self.fails("upstream_error")
        self.assertEqual(self.phone.record.read_bytes(), self.before)
        self.assertTrue(self.pending.exists())
        self.phone.known = {OLD}
        await self.manager.pair_wifi(UDID)
        self.assertFalse(self.pending.exists())
        self.assertEqual(self.phone.record.read_bytes(), self.before)
        self.assertEqual(self.phone.pairings, 1)

    async def test_a_first_pairing_and_an_unreadable_record_pair(self):
        for content in (None, b"not a record"):
            with self.subTest(content):
                self.phone.known, self.phone.pairings = set(), 0
                self.phone.record.unlink(missing_ok=True)
                if content is not None:
                    self.phone.record.write_bytes(content)
                await self.manager.pair_wifi(UDID)
                self.assertEqual(self.phone.pairings, 1)


class Trust(PairingCase):
    async def test_trust_is_asked_for_only_without_a_record_or_when_the_phone_refuses_it(self):
        for state, code in (("early_end", "pairing_required"), ("busy", "pairing_required"),
                            ("eof", "upstream_error")):
            with self.subTest(state):
                for _ in range(2):
                    self.phone.lockdown = state
                    await self.fails(code)
                self.assertEqual(self.phone.trusted, [])
                self.assert_kept()
        for state in ("none", "unknown_host"):
            with self.subTest(state):
                self.phone.lockdown, self.phone.trusted = state, []
                await self.manager.pair_wifi(UDID)
                self.assertEqual(self.phone.trusted, [UDID])

    async def test_a_person_can_renew_a_trust_that_was_not_confirmed(self):
        self.phone.lockdown = "early_end"
        await self.manager.pair_wifi(UDID, renew_trust=True)
        self.assertEqual(self.phone.trusted, [UDID])


class Tailnet(PairingCase):
    def test_only_the_host_process_can_name_a_tailnet_address(self):
        for host in (TAILNET, "100.64.0.1", "100.127.255.254", "fd7a:115c:a1e0::1", "8.8.8.8"):
            with self.subTest(host), self.assertRaises(mod.BridgeError):
                mod.validate_lan_wifi_host(host)
        self.assertEqual(mod.validate_lan_wifi_host("fd00::1"), "fd00::1")
        self.assertEqual(mod.validate_tailnet_host(TAILNET), TAILNET)
        for host in ("100.63.255.255", "100.128.0.1", "100.100.100.100", "100.115.92.7", "192.168.1.5",
                     "100.070.1.2", "fd7a:115c:a1e0::1", "phone.tail.net", "", None, 1681261826):
            with self.subTest(host), self.assertRaises(mod.BridgeError):
                mod.validate_tailnet_host(host)

    async def test_a_tailnet_address_needs_the_flag_and_the_right_phone(self):
        await self.fails("remote_vpn_blocked", wifi_host=TAILNET)
        self.phone.answering = OTHER
        await self.fails("wifi_unavailable", wifi_host=TAILNET, tailnet=True)
        self.assertEqual(self.phone.open_tunnels, [])
        self.assertIsNone(self.adapter.wifi_host_for(UDID))
        self.phone.answering = UDID
        paired = await self.manager.pair_wifi(UDID, wifi_host=TAILNET, tailnet=True)
        self.assertEqual((paired["address"], paired["tailnetPort"]), (TAILNET, 49210))
        self.assertEqual(self.phone.open_tunnels, [(TAILNET, 49210)])

    async def test_a_device_never_seen_on_the_lan_has_no_port_and_is_refused(self):
        self.phone.port = None
        await self.fails("wifi_unavailable", wifi_host=TAILNET, tailnet=True)
        self.assertEqual(self.phone.open_tunnels, [])

    async def test_a_new_bridge_reaches_the_phone_with_what_the_host_kept(self):
        # Discovery does not cross a tailnet: a stopped and restarted bridge has only the headers.
        self.phone.port = None
        headers = {"x-goat-wifi-host": TAILNET, "x-goat-tailnet-port": "49210"}
        await self.manager.follow_wifi_headers(UDID, headers)
        await self.adapter._ensure_rsd(UDID)
        self.assertEqual(self.phone.open_tunnels, [(TAILNET, 49210)])
        # A request without them ends that way in.
        await self.manager.follow_wifi_headers(UDID, {})
        self.assertEqual(self.phone.open_tunnels, [])
        self.assertIsNone(self.adapter.wifi_host_for(UDID))
        # A LAN address stays, as before.
        await self.manager.follow_wifi_headers(UDID, {"x-goat-wifi-host": "192.168.1.5"})
        await self.manager.follow_wifi_headers(UDID, {})
        self.assertEqual(self.adapter.wifi_host_for(UDID), "192.168.1.5")

    async def test_headers_never_make_a_tailnet_address_a_lan_one(self):
        for headers in ({"x-goat-wifi-host": TAILNET}, {"x-goat-wifi-host": "8.8.8.8", "x-goat-tailnet-port": "1"}):
            with self.subTest(headers), self.assertRaises(mod.BridgeError):
                await self.manager.follow_wifi_headers(UDID, headers)
        for port in ("0", "65536", "-1", "x", ""):
            with self.subTest(port), self.assertRaises(ValueError):
                await self.manager.follow_wifi_headers(
                    UDID, {"x-goat-wifi-host": TAILNET, "x-goat-tailnet-port": port})


class ProtectedApps(unittest.IsolatedAsyncioTestCase):
    async def test_every_app_on_the_screen_counts(self):
        manager = mod.DeviceBridgeManager(transport_adapter=types.SimpleNamespace())
        lists = {"added": ["com.example.diary"], "excluded": ["com.kakaobank.channel"]}

        async def check(*bundles, protected=lists, block=False, **kwargs):
            screen = mod.classify_foreground_snapshot(False, [{"bundleId": b} for b in bundles])
            manager.transport_adapter.foreground_state = lambda _udid: screen
            try:
                await manager._enforce_sidecar_foreground_guard(
                    UDID, block_sensitive_apps=block, protected_apps=protected, **kwargs)
            except mod.BridgeError as exc:
                return exc.code
            return None

        self.assertEqual(await check("com.example.diary", "com.apple.InputUI"), "blocked_bundle")
        self.assertEqual(
            await check("com.example.diary", "com.kakaobank.channel", block=True), "blocked_bundle")
        self.assertEqual(await check(), "foreground_unknown")
        self.assertEqual(await check(block=True, protected=None), "foreground_unknown")
        self.assertIsNone(await check("com.apple.springboard"))
        self.assertIsNone(await check("com.apple.mobilesafari", "com.apple.InputUI"))
        self.assertIsNone(await check(protected=None))
        self.assertIsNone(await check(protected=None, operator_input=True))

    async def test_the_elements_of_the_library_name_no_app(self):
        # The shape of the pinned library: a caption and an element, no bundle. With protected apps
        # agents are refused, and the person is not.
        element = types.SimpleNamespace(
            caption="Diary", spoken_description="Diary", platform_identifier="AB12", element=object())
        manager = mod.DeviceBridgeManager(transport_adapter=types.SimpleNamespace(
            foreground_state=lambda _udid: mod.classify_foreground_snapshot(False, [element])))
        guard = manager._enforce_sidecar_foreground_guard
        for rules in ({"block_sensitive_apps": True}, {"protected_apps": {"added": ["com.example.diary"]}}):
            with self.assertRaises(mod.BridgeError) as caught:
                await guard(UDID, **rules)
            self.assertEqual(caught.exception.code, "foreground_unknown")
        await guard(UDID)
        await guard(UDID, operator_input=True)


if __name__ == "__main__":
    unittest.main()
